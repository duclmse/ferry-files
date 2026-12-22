//! A Mac's watch paths through FSEvents, one stream for all of them.
//!
//! FSEvents is each local disk's own change log: `fseventsd` records every
//! change on the disk, and a stream reads the part under its paths, so a
//! whole disk costs one stream. Its flags say that a path changed, not
//! reliably how (events for one path are coalesced), so each path's state
//! is read from disk when its event arrives, as the history replay does
//! (`journal::plan`). A dropped or rescan-everything event is reported as
//! lost changes; the recovery replays the history from before it.

use std::ffi::{c_char, c_void, CStr};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::ptr::NonNull;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use objc2_core_foundation::{CFMutableArray, CFRunLoop, CFString};
use objc2_core_services as fse;
use tokio::sync::mpsc::UnboundedSender;

use super::{unix_now, wait_for, Batch, Msg};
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
) -> Result<std::thread::JoinHandle<()>, String> {
    std::thread::Builder::new()
        .name("fs-fsevents".into())
        .spawn(move || {
            if let Err(e) = run(&paths, window, &tx, &stop) {
                tracing::warn!("FSEvents watcher: {e}");
                let _ = tx.send(Msg::Lost {
                    since: unix_now(),
                    reason: format!("FSEvents watcher stopped: {e}"),
                });
            }
        })
        .map_err(|e| format!("watcher thread: {e}"))
}

fn run(
    paths: &[PathBuf],
    window: Duration,
    tx: &UnboundedSender<Msg>,
    stop: &AtomicBool,
) -> Result<(), String> {
    let mut state = Box::new(State {
        prefixes: paths
            .iter()
            .filter_map(|r| Some((r.canonicalize().ok()?, r.clone())))
            .collect(),
        batch: Batch::default(),
        lost: None,
    });
    let array = CFMutableArray::<CFString>::empty();
    for p in paths {
        let p = p
            .to_str()
            .ok_or_else(|| format!("not UTF-8: {}", p.display()))?;
        array.append(&CFString::from_str(p));
    }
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
    tracing::info!("watcher: following {} paths with FSEvents", paths.len());

    // SAFETY: the stream lives on this thread's run loop and is stopped,
    // invalidated and released before `state` and `ctx` are dropped, so the
    // callback never sees a dangling pointer. `state` is reached through
    // `state_ptr` alone while the stream exists: the callback runs only
    // inside `run_in_mode`, never while this loop reads it.
    #[allow(deprecated)] // the dispatch queue API needs a queue; a run loop is simpler here
    unsafe {
        let stream = fse::FSEventStreamCreate(
            None,
            Some(callback),
            &raw mut ctx,
            array.as_opaque(),
            fse::kFSEventStreamEventIdSinceNow,
            LATENCY_SECS,
            fse::kFSEventStreamCreateFlagFileEvents
                | fse::kFSEventStreamCreateFlagNoDefer
                | fse::kFSEventStreamCreateFlagWatchRoot,
        );
        if stream.is_null() {
            return Err("FSEventStreamCreate failed".into());
        }
        fse::FSEventStreamScheduleWithRunLoop(stream, &run_loop, mode);
        if !fse::FSEventStreamStart(stream) {
            fse::FSEventStreamInvalidate(stream);
            fse::FSEventStreamRelease(stream);
            return Err("FSEventStreamStart failed".into());
        }
        // Changes before this are in the index; a loss is from after it.
        let mut since = unix_now();
        while !stop.load(Ordering::Relaxed) {
            let wait = wait_for(&(*state_ptr).batch, window);
            CFRunLoop::run_in_mode(Some(mode), wait.as_secs_f64(), true);
            let state = &mut *state_ptr;
            if let Some(reason) = state.lost.take() {
                if tx
                    .send(Msg::Lost {
                        since: since.saturating_sub(LOST_MARGIN_SECS),
                        reason,
                    })
                    .is_err()
                {
                    break;
                }
            }
            if state
                .batch
                .deadline(window)
                .is_some_and(|d| d <= std::time::Instant::now())
            {
                since = unix_now();
                if tx.send(Msg::Events(state.batch.take())).is_err() {
                    break;
                }
            }
        }
        fse::FSEventStreamStop(stream);
        fse::FSEventStreamInvalidate(stream);
        fse::FSEventStreamRelease(stream);
    }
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
}
