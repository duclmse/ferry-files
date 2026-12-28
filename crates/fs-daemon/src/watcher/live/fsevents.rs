//! A Mac's watch paths through FSEvents, one stream for all of them.
//!
//! FSEvents is each local disk's own change log: `fseventsd` records every
//! change on the disk, and a stream reads the part under its paths, so a
//! whole disk costs one stream. Its flags say that a path changed, not
//! reliably how (events for one path are coalesced), so each path's state
//! is read from disk when its event arrives, as the history replay does
//! (`journal::plan`). A dropped or rescan-everything event is reported as
//! lost changes; the recovery replays the history from before it.
//!
//! A watch path with a folder left out inside is followed in parts
//! (`parts`), so what happens in that folder can't make FSEvents drop events.

use std::ffi::{CStr, c_char, c_void};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::ptr::NonNull;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use objc2_core_foundation::{CFMutableArray, CFRunLoop, CFString};
use objc2_core_services as fse;
use tokio::sync::mpsc::UnboundedSender;

use super::parts::{EVERY, Parts};
use super::{Batch, Following, Msg, unix_now, wait_for};
use crate::indexer::crawler::IndexEvent;

/// How long FSEvents holds events back to coalesce them; the batch window
/// does the rest.
const LATENCY_SECS: f64 = 0.1;

/// How far before a lost event the recovery looks: FSEvents' coalescing
/// holds events back for `LATENCY_SECS`, and a batch for its window.
const LOST_MARGIN_SECS: u64 = 5;

/// Whether `path` is on a local disk, whose FSEvents see every change.
pub(super) fn is_local(path: &Path) -> bool {
    let Ok(c) = std::ffi::CString::new(path.as_os_str().as_bytes()) else {
        return false;
    };
    // SAFETY: statfs fills the struct it is given, on a valid C string.
    unsafe {
        let mut s: libc::statfs = std::mem::zeroed();
        libc::statfs(c.as_ptr(), &mut s) == 0 && s.f_flags & libc::MNT_LOCAL as u32 != 0
    }
}

struct State {
    /// FSEvents reports resolved paths (`/private/tmp/x` for `/tmp/x`);
    /// `(resolved prefix, watch path)` maps them back to the paths the
    /// index stores.
    prefixes: Vec<(PathBuf, PathBuf)>,
    batch: Batch,
    /// Why changes were lost since the last batch was sent.
    lost: Option<String>,
}

impl State {
    fn path(&self, path: &Path) -> PathBuf {
        self.prefixes
            .iter()
            .find_map(|(real, root)| {
                path.strip_prefix(real).ok().map(|rest| {
                    if rest.as_os_str().is_empty() {
                        root.clone()
                    } else {
                        root.join(rest)
                    }
                })
            })
            .unwrap_or_else(|| path.to_path_buf())
    }

    fn add(&mut self, path: &Path, flags: u32) {
        if flags & fse::kFSEventStreamEventFlagHistoryDone != 0 {
            return;
        }
        let lost = fse::kFSEventStreamEventFlagMustScanSubDirs
            | fse::kFSEventStreamEventFlagUserDropped
            | fse::kFSEventStreamEventFlagKernelDropped
            | fse::kFSEventStreamEventFlagEventIdsWrapped;
        if flags & lost != 0 {
            self.lost
                .get_or_insert_with(|| format!("FSEvents dropped events at {}", path.display()));
            return;
        }
        if flags & fse::kFSEventStreamEventFlagRootChanged != 0 {
            // A watch path moved or went: it is offline, not emptied.
            return;
        }
        let gone = path.symlink_metadata().is_err();
        let path = self.path(path);
        let event = if gone {
            IndexEvent::Deleted(path)
        } else if flags & fse::kFSEventStreamEventFlagItemCreated != 0
            || flags & fse::kFSEventStreamEventFlagItemRenamed != 0
        {
            // A folder moved in arrives as one event for the folder;
            // `Created` walks what it holds.
            IndexEvent::Created(path)
        } else {
            IndexEvent::Modified(path)
        };
        self.batch.push(event);
    }
}

unsafe extern "C-unwind" fn callback(
    _stream: fse::ConstFSEventStreamRef,
    info: *mut c_void,
    count: usize,
    paths: NonNull<c_void>,
    flags: NonNull<fse::FSEventStreamEventFlags>,
    _ids: NonNull<fse::FSEventStreamEventId>,
) {
    // SAFETY: `info` is the `State` passed in the stream context, which
    // outlives the stream and is only touched on this thread, between
    // run-loop runs or inside them; without kFSEventStreamCreateFlagUseCFTypes
    // `paths` is an array of `count` C strings and `flags` has `count`
    // entries, valid for the duration of the callback. `add` does not
    // panic, so nothing unwinds into CoreServices.
    unsafe {
        let state = &mut *info.cast::<State>();
        let paths = paths.cast::<*const c_char>().as_ptr();
        let flags = flags.as_ptr();
        for i in 0..count {
            let p = CStr::from_ptr(*paths.add(i));
            state.add(
                Path::new(std::ffi::OsStr::from_bytes(p.to_bytes())),
                *flags.add(i),
            );
        }
    }
}

pub(super) fn start(
    paths: Vec<PathBuf>,
    window: Duration,
    tx: UnboundedSender<Msg>,
    stop: Arc<AtomicBool>,
    following: Arc<Following>,
) -> Result<std::thread::JoinHandle<()>, String> {
    std::thread::Builder::new()
        .name("fs-fsevents".into())
        .spawn(move || {
            if let Err(e) = run(&paths, window, &tx, &stop, &following) {
                tracing::warn!("FSEvents watcher: {e}");
                // Nothing reads the split folders now, so the recovery must
                // look at the watch paths whole.
                following.set_followed(Vec::new());
                let _ = tx.send(Msg::Lost {
                    since: unix_now(),
                    reason: format!("FSEvents watcher stopped: {e}"),
                });
            }
        })
        .map_err(|e| format!("watcher thread: {e}"))
}

/// A started stream on this thread's run loop.
struct Stream(fse::FSEventStreamRef);

impl Stream {
    /// Follows `paths` from event `since` on.
    ///
    /// # Safety
    /// `ctx.info` must be a `State` that outlives the stream and that nothing
    /// touches while the run loop runs.
    #[allow(deprecated)] // the dispatch queue API needs a queue; a run loop is simpler here
    unsafe fn open(
        paths: &[PathBuf],
        since: u64,
        ctx: &mut fse::FSEventStreamContext,
        run_loop: &CFRunLoop,
        mode: &CFString,
    ) -> Result<Self, String> {
        let array = CFMutableArray::<CFString>::empty();
        for p in paths {
            let p = p
                .to_str()
                .ok_or_else(|| format!("not UTF-8: {}", p.display()))?;
            array.append(&CFString::from_str(p));
        }
        // SAFETY: `ctx` and `array` are valid for the call, which keeps its
        // own copies; the caller answers for `ctx.info`.
        unsafe {
            let stream = fse::FSEventStreamCreate(
                None,
                Some(callback),
                &raw mut *ctx,
                array.as_opaque(),
                since,
                LATENCY_SECS,
                // Not WatchRoot: it opens every folder followed and each one
                // above it. That is some 6 files a folder, of the 256 launchd
                // gives a service, and opening Desktop or Documents without
                // Full Disk Access waits until the user answers macOS.
                fse::kFSEventStreamCreateFlagFileEvents | fse::kFSEventStreamCreateFlagNoDefer,
            );
            if stream.is_null() {
                return Err("FSEventStreamCreate failed".into());
            }
            fse::FSEventStreamScheduleWithRunLoop(stream, run_loop, mode);
            if !fse::FSEventStreamStart(stream) {
                fse::FSEventStreamInvalidate(stream);
                fse::FSEventStreamRelease(stream);
                return Err("FSEventStreamStart failed".into());
            }
            Ok(Self(stream))
        }
    }

    /// The last event it delivered, or the one it was opened from.
    fn reached(&self) -> u64 {
        // SAFETY: the stream is valid until dropped.
        unsafe { fse::FSEventStreamGetLatestEventId(self.0.cast_const()) }
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        // SAFETY: a started stream, stopped once, on the thread it runs on.
        unsafe {
            fse::FSEventStreamStop(self.0);
            fse::FSEventStreamInvalidate(self.0);
            fse::FSEventStreamRelease(self.0);
        }
    }
}

fn follow_whole(e: &str) {
    tracing::warn!("watcher: can't follow the folders around those left out ({e}); following all");
}

fn run(
    paths: &[PathBuf],
    window: Duration,
    tx: &UnboundedSender<Msg>,
    stop: &AtomicBool,
    following: &Following,
) -> Result<(), String> {
    let mut state = Box::new(State {
        prefixes: paths
            .iter()
            .filter_map(|r| Some((r.canonicalize().ok()?, r.clone())))
            .collect(),
        batch: Batch::default(),
        lost: None,
    });
    let state_ptr: *mut State = &mut *state;
    let mut ctx = fse::FSEventStreamContext {
        version: 0,
        info: state_ptr.cast(),
        retain: None,
        release: None,
        copyDescription: None,
    };
    let run_loop = CFRunLoop::current().ok_or("no run loop on this thread")?;
    // SAFETY: a plain static the framework defines.
    let mode = unsafe { objc2_core_foundation::kCFRunLoopDefaultMode }
        .ok_or("no default run loop mode")?;

    let mut left_out = following.left_out();
    let mut parts = Parts::of(paths, &left_out);
    // Whether folders left out are followed around. Given up for good when
    // no stream opens on that many folders: a burst in one may then lose
    // changes, which following nothing would do always.
    let mut around = true;
    // Read before the stream starts, so a stream opened later from here
    // misses nothing.
    let mut reached = crate::watcher::journal::current_event_id();
    // SAFETY: the streams live on this thread's run loop and are dropped
    // before `state` and `ctx`, so the callback never sees a dangling
    // pointer. `state` is reached through `state_ptr` alone while one
    // exists: the callback runs only inside `run_in_mode`, never while this
    // loop reads it.
    let now = fse::kFSEventStreamEventIdSinceNow;
    let mut stream =
        match unsafe { Stream::open(&parts.followed(), now, &mut ctx, &run_loop, mode) } {
            Ok(s) => s,
            Err(e) if parts.split_count() > 0 => {
                follow_whole(&e);
                around = false;
                parts = Parts::of(paths, &[]);
                // SAFETY: as above.
                unsafe { Stream::open(&parts.followed(), now, &mut ctx, &run_loop, mode)? }
            }
            Err(e) => return Err(e),
        };
    let tell = |parts: &Parts| {
        following.set_followed(parts.followed());
        tracing::info!(
            "watcher: following {} paths with FSEvents, in {} folders ({} split around folders left out)",
            paths.len(),
            parts.followed().len(),
            parts.split_count()
        );
    };
    tell(&parts);
    let mut read = Instant::now();
    // Changes before this are in the index; a loss is from after it.
    let mut since = unix_now();
    while !stop.load(Ordering::Relaxed) {
        // SAFETY: as above.
        let wait = wait_for(unsafe { &(*state_ptr).batch }, window);
        CFRunLoop::run_in_mode(Some(mode), wait.as_secs_f64(), true);
        if read.elapsed() >= EVERY {
            let listed = following.left_out();
            let mut next = Parts::of(paths, if around { &listed } else { &[] });
            let mut changes = parts.changes(&next);
            if changes.follow {
                let last = stream.reached();
                if last != fse::kFSEventStreamEventIdSinceNow && last != 0 {
                    reached = last;
                }
                // SAFETY: as above.
                let opened =
                    unsafe { Stream::open(&next.followed(), reached, &mut ctx, &run_loop, mode) };
                stream = match opened {
                    Ok(s) => s,
                    Err(e) if next.split_count() > 0 => {
                        follow_whole(&e);
                        around = false;
                        next = Parts::of(paths, &[]);
                        changes = parts.changes(&next);
                        // SAFETY: as above.
                        unsafe {
                            Stream::open(&next.followed(), reached, &mut ctx, &run_loop, mode)?
                        }
                    }
                    Err(e) => return Err(e),
                };
                tell(&next);
            }
            // SAFETY: as above.
            let state = unsafe { &mut *state_ptr };
            // After the stream is open: a new folder is walked when its
            // event is applied, and what changes there from then on is seen.
            for event in changes.events {
                state.batch.push(event);
            }
            if changes.split || listed != left_out {
                state
                    .lost
                    .get_or_insert_with(|| "the folders left out changed".into());
            }
            (parts, left_out, read) = (next, listed, Instant::now());
        }
        // SAFETY: as above.
        let state = unsafe { &mut *state_ptr };
        if let Some(reason) = state.lost.take()
            && tx
                .send(Msg::Lost {
                    since: since.saturating_sub(LOST_MARGIN_SECS),
                    reason,
                })
                .is_err()
        {
            break;
        }
        if state
            .batch
            .deadline(window)
            .is_some_and(|d| d <= Instant::now())
        {
            since = unix_now();
            if tx.send(Msg::Events(state.batch.take())).is_err() {
                break;
            }
        }
    }
    drop(stream);
    drop(state);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(prefixes: &[(&str, &str)]) -> State {
        State {
            prefixes: prefixes
                .iter()
                .map(|(a, b)| (PathBuf::from(a), PathBuf::from(b)))
                .collect(),
            batch: Batch::default(),
            lost: None,
        }
    }

    #[test]
    fn events_are_read_from_disk_and_mapped_to_the_watch_path() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().canonicalize().unwrap();
        std::fs::write(real.join("here"), b"x").unwrap();
        let mut s = state(&[(real.to_str().unwrap(), "/w")]);
        s.add(&real.join("gone"), fse::kFSEventStreamEventFlagItemModified);
        s.add(&real.join("here"), fse::kFSEventStreamEventFlagItemCreated);
        s.add(&real, fse::kFSEventStreamEventFlagRootChanged);
        let got: Vec<String> = s.batch.take().iter().map(|e| format!("{e:?}")).collect();
        let want: Vec<String> = [
            IndexEvent::Deleted(PathBuf::from("/w/gone")),
            IndexEvent::Created(PathBuf::from("/w/here")),
        ]
        .iter()
        .map(|e| format!("{e:?}"))
        .collect();
        assert_eq!(got, want);
        assert!(s.lost.is_none());
        s.add(&real, fse::kFSEventStreamEventFlagMustScanSubDirs);
        assert!(s.lost.is_some());
    }

    #[test]
    fn follows_a_change_as_it_happens() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let stop = Arc::new(AtomicBool::new(false));
        let t = start(
            vec![root.clone()],
            Duration::from_millis(50),
            tx,
            Arc::clone(&stop),
            Arc::default(),
        )
        .unwrap();
        // The stream starts after the thread does.
        std::thread::sleep(Duration::from_millis(500));
        std::fs::write(root.join("new.txt"), b"x").unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        let mut seen = false;
        while !seen && std::time::Instant::now() < deadline {
            match rx.try_recv() {
                Ok(Msg::Events(evs)) => {
                    seen = evs.iter().any(|e| {
                        matches!(e, IndexEvent::Created(p) | IndexEvent::Modified(p)
                            if p.ends_with("new.txt"))
                    })
                }
                Ok(Msg::Lost { .. }) => {}
                Err(_) => std::thread::sleep(Duration::from_millis(20)),
            }
        }
        stop.store(true, Ordering::Relaxed);
        t.join().unwrap();
        assert!(seen, "no event for the new file");
    }

    /// Waits until each of `want` was reported, saying how many losses were.
    fn wait_for_paths(
        rx: &mut tokio::sync::mpsc::UnboundedReceiver<Msg>,
        want: &[PathBuf],
    ) -> (Vec<PathBuf>, Vec<String>) {
        let deadline = Instant::now() + Duration::from_secs(15);
        let mut missing = want.to_vec();
        let mut lost = Vec::new();
        while !missing.is_empty() && Instant::now() < deadline {
            match rx.try_recv() {
                Ok(Msg::Events(evs)) => {
                    for e in evs {
                        if let IndexEvent::Created(p) | IndexEvent::Modified(p) = e {
                            missing.retain(|m| *m != p);
                        }
                    }
                }
                Ok(Msg::Lost { reason, .. }) => lost.push(reason),
                Err(_) => std::thread::sleep(Duration::from_millis(20)),
            }
        }
        (missing, lost)
    }

    #[test]
    fn follows_the_parts_around_a_folder_left_out() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        for d in ["noise", "a", "b"] {
            std::fs::create_dir(root.join(d)).unwrap();
        }
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let stop = Arc::new(AtomicBool::new(false));
        let following = Arc::<Following>::default();
        following.set_left_out(vec![root.join("noise")]);
        let t = start(
            vec![root.clone()],
            Duration::from_millis(50),
            tx,
            Arc::clone(&stop),
            Arc::clone(&following),
        )
        .unwrap();
        std::thread::sleep(Duration::from_millis(500));
        assert_eq!(following.followed(), [root.join("a"), root.join("b")]);

        std::fs::write(root.join("noise/unseen"), b"x").unwrap();
        std::fs::write(root.join("a/in"), b"x").unwrap();
        std::fs::write(root.join("direct"), b"x").unwrap();
        std::fs::create_dir(root.join("later")).unwrap();
        let want = [root.join("a/in"), root.join("direct"), root.join("later")];
        assert_eq!(wait_for_paths(&mut rx, &want), (vec![], vec![]));

        // Followed since it was found, and the others still are.
        std::fs::write(root.join("later/in"), b"x").unwrap();
        std::fs::write(root.join("b/in"), b"x").unwrap();
        let want = [root.join("later/in"), root.join("b/in")];
        assert_eq!(wait_for_paths(&mut rx, &want), (vec![], vec![]));

        // Let in again: followed whole, and what happened there meanwhile is
        // looked for.
        following.set_left_out(Vec::new());
        std::thread::sleep(EVERY + Duration::from_millis(500));
        assert_eq!(following.followed(), std::slice::from_ref(&root));
        std::fs::write(root.join("noise/seen"), b"x").unwrap();
        let (missing, lost) = wait_for_paths(&mut rx, &[root.join("noise/seen")]);
        stop.store(true, Ordering::Relaxed);
        t.join().unwrap();
        assert!(missing.is_empty(), "{missing:?}");
        assert_eq!(lost, ["the folders left out changed"]);
    }

    #[test]
    fn a_stream_takes_as_many_folders_as_parts_may_ask_for() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        for i in 0..499 {
            std::fs::create_dir(root.join(format!("d{i}"))).unwrap();
        }
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let stop = Arc::new(AtomicBool::new(false));
        let following = Arc::<Following>::default();
        following.set_left_out(vec![root.join("noise")]);
        let t = start(
            vec![root.clone()],
            Duration::from_millis(50),
            tx,
            Arc::clone(&stop),
            Arc::clone(&following),
        )
        .unwrap();
        std::thread::sleep(Duration::from_millis(800));
        assert_eq!(following.followed().len(), 499);
        let want = [root.join("d0/x"), root.join("d498/x")];
        for w in &want {
            std::fs::write(w, b"x").unwrap();
        }
        let got = wait_for_paths(&mut rx, &want);
        stop.store(true, Ordering::Relaxed);
        t.join().unwrap();
        assert_eq!(got, (vec![], vec![]));
    }
}
