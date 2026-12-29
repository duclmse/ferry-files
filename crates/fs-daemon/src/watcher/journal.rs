//! Catch-up for changes made while the daemon was stopped.
//!
//! The live watcher only sees changes from the moment it starts. Like
//! Everything's USN journal replay, a position in the OS change log is stored
//! with the index and the log is replayed from it on the next start. macOS
//! replays FSEvents history and Windows replays the NTFS USN journal
//! (`usn.rs`). Linux has no persistent log, so there (and on Windows when the
//! journal cannot be read) the tree is scanned for timestamps newer than the
//! position (`scan.rs`).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::indexer::crawler::{IndexEvent, is_hidden_name};
use crate::indexer::{PrunedWalk, Skip};
use crate::store::FileStore;

mod scan;
pub(super) mod usn;

/// Prefix of the store metadata keys holding each root's [`Position`].
const META_KEY: &str = "journal_position";

/// Store metadata key holding `root`'s own [`Position`]. Kept per root, so a
/// root that was offline, added or removed leaves the others' positions
/// alone, and only it is crawled.
pub fn root_key(root: &str) -> String {
    format!("{META_KEY}:{root}")
}

/// `root`'s stored position.
pub fn stored_for(store: &FileStore, root: &str) -> Option<Position> {
    store
        .get_meta(&root_key(root))
        .ok()
        .flatten()
        .and_then(|s| Position::from_json(&s))
}

/// Stores `root`'s position.
pub fn store_for(store: &FileStore, root: &str, position: &Position) -> crate::error::Result<()> {
    store.set_meta(&root_key(root), &position.to_json())
}

/// Distinct changed paths replayed as individual events. Each event does its
/// own stat and sibling sweep, so past this a reconcile crawl is cheaper.
const MAX_REPLAY_PATHS: usize = 200_000;

// FSEvents flag bits (CoreServices/FSEvents.h). Kept here rather than taken
// from `fsevent-sys` so `plan` and its tests build on every platform; the USN
// replay produces the same flags, and Linux uses `scan` instead, hence the
// dead-code allowances.
#[cfg_attr(not(any(target_os = "macos", windows)), allow(dead_code))]
const MUST_SCAN_SUBDIRS: u32 = 0x0000_0001;
#[cfg_attr(not(any(target_os = "macos", windows)), allow(dead_code))]
const USER_DROPPED: u32 = 0x0000_0002;
#[cfg_attr(not(any(target_os = "macos", windows)), allow(dead_code))]
const KERNEL_DROPPED: u32 = 0x0000_0004;
#[cfg_attr(not(any(target_os = "macos", windows)), allow(dead_code))]
const EVENT_IDS_WRAPPED: u32 = 0x0000_0008;
#[cfg_attr(not(any(target_os = "macos", windows)), allow(dead_code))]
const ROOT_CHANGED: u32 = 0x0000_0020;
#[cfg_attr(not(any(target_os = "macos", windows)), allow(dead_code))]
const ITEM_IS_DIR: u32 = 0x0002_0000;

/// A point in the OS change log up to which the index is known to be current.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Position {
    pub event_id: u64,
    /// `(watch root, change-log identity of its volume)`. A different list
    /// means the roots changed or the volume's history was reset; either way
    /// replay cannot be trusted.
    pub roots: Vec<(String, String)>,
    /// Windows: the USN journal position of each root's volume, in `roots`
    /// order (`None` where it cannot be read). `event_id` still holds the
    /// wall-clock time, for the timestamp scan when replay is not possible.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub usn: Vec<Option<usn::UsnPos>>,
}

impl Position {
    pub fn to_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }

    pub fn from_json(s: &str) -> Option<Self> {
        serde_json::from_str(s).ok()
    }
}

/// What the daemon should do on a warm start.
#[derive(Debug)]
pub enum CatchUp {
    UpToDate,
    Events(Vec<IndexEvent>),
    FullCrawl(String),
}

/// What catch-up needs to know about the index.
pub trait IndexLookup {
    fn contains(&self, path: &str) -> bool;
    /// Direct children (real files, not archive entries).
    fn children_of(&self, dir: &str) -> Vec<String>;
    /// `children_of` for each of `dirs`, which an index may answer in one
    /// pass.
    fn children_of_many(&self, dirs: &[String]) -> HashMap<String, Vec<String>> {
        dirs.iter()
            .map(|d| (d.clone(), self.children_of(d)))
            .collect()
    }
    /// Everything below `dir`, at any depth.
    fn paths_under(&self, dir: &str) -> Vec<String>;
}

// A failed lookup reads as "not indexed" / "no children": the first makes
// catch-up re-walk a directory, the second leaves a stale row for the live
// sibling sweep; neither loses a change.
impl IndexLookup for FileStore {
    fn contains(&self, path: &str) -> bool {
        self.get_by_path(path).ok().flatten().is_some()
    }
    fn children_of(&self, dir: &str) -> Vec<String> {
        FileStore::children_of(self, dir).unwrap_or_default()
    }
    fn children_of_many(&self, dirs: &[String]) -> HashMap<String, Vec<String>> {
        FileStore::children_of_many(self, dirs).unwrap_or_default()
    }
    fn paths_under(&self, dir: &str) -> Vec<String> {
        FileStore::paths_under(self, dir).unwrap_or_default()
    }
}

/// Current change-log position for `roots`, or `None` when this platform or
/// one of the volumes has no replayable history, or a root is missing.
pub fn current_position(roots: &[PathBuf]) -> Option<Position> {
    #[cfg(target_os = "macos")]
    {
        fsevents::current_position(roots)
    }
    #[cfg(not(target_os = "macos"))]
    {
        #[cfg_attr(not(windows), allow(unused_mut))]
        let mut p = scan::current_position(roots)?;
        #[cfg(windows)]
        {
            p.usn = usn::current(roots);
        }
        Some(p)
    }
}

/// Finds what changed since `stored` and turns it into index events. `skip`
/// is the crawler's exclusion test (`path`, `is_hidden`). Blocking; run it on
/// a blocking thread.
pub fn catch_up(
    stored: &Position,
    now: &Position,
    formats: &[String],
    skip: &Skip,
    index: &dyn IndexLookup,
) -> CatchUp {
    if stored.roots != now.roots {
        return CatchUp::FullCrawl("watch roots or volume history changed".into());
    }
    let roots: Vec<PathBuf> = stored.roots.iter().map(|(r, _)| PathBuf::from(r)).collect();
    #[cfg(not(target_os = "macos"))]
    {
        // A missing root is left to `reconcile`, which crawls: replay would
        // read it as one deleted directory.
        #[cfg(windows)]
        if roots.iter().all(|r| r.symlink_metadata().is_ok()) {
            match usn::replay(&roots, &stored.usn, &now.usn) {
                Ok(changed) => {
                    return plan(changed, &roots, formats, skip, |d| index.paths_under(d));
                }
                Err(reason) => tracing::info!(
                    "USN journal replay not possible ({reason}); scanning timestamps"
                ),
            }
        }
        // Seconds, not a log offset: a restart within the same second must
        // still scan.
        let _ = now;
        scan::reconcile(&roots, stored.event_id, formats, skip, index)
    }
    #[cfg(target_os = "macos")]
    {
        if stored.event_id >= now.event_id {
            return CatchUp::UpToDate;
        }
        match fsevents::replay(&roots, stored.event_id) {
            Ok(changed) => plan(changed, &roots, formats, skip, |d| index.paths_under(d)),
            Err(reason) => CatchUp::FullCrawl(reason),
        }
    }
}

/// What changed under `roots` since `since` (Unix seconds), by the timestamp
/// scan: how a live watcher recovers after it has lost events. Blocking.
pub fn changes_since(
    roots: &[PathBuf],
    since: u64,
    formats: &[String],
    skip: &Skip,
    index: &dyn IndexLookup,
) -> CatchUp {
    scan::reconcile(roots, since, formats, skip, index)
}

/// The changes under `roots` since FSEvents event `since`, from its history:
/// how a live watcher on a Mac recovers after it has lost events. A gap in
/// the history, or a rescan of a whole root in it, says `FullCrawl`, which a
/// caller can answer with the timestamp scan instead. Blocking.
#[cfg(target_os = "macos")]
pub fn replay_since(
    roots: &[PathBuf],
    since: u64,
    formats: &[String],
    skip: &Skip,
    index: &dyn IndexLookup,
) -> CatchUp {
    match fsevents::replay(roots, since) {
        Ok(changed) => plan(changed, roots, formats, skip, |d| index.paths_under(d)),
        Err(reason) => CatchUp::FullCrawl(reason),
    }
}

/// FSEvents' latest event id, the point `replay_since` replays from.
#[cfg(target_os = "macos")]
pub fn current_event_id() -> u64 {
    fsevents::current_event_id()
}

/// Turns replayed `path -> OR of event flags` into index events. The flags
/// say *that* a path changed; its current state is read from disk, so the
/// order of the original events does not matter.
#[cfg_attr(not(any(target_os = "macos", windows)), allow(dead_code))]
fn plan(
    changed: HashMap<PathBuf, u32>,
    roots: &[PathBuf],
    formats: &[String],
    skip: &Skip,
    paths_under: impl Fn(&str) -> Vec<String>,
) -> CatchUp {
    if changed.is_empty() {
        return CatchUp::UpToDate;
    }
    let lost = USER_DROPPED | KERNEL_DROPPED | EVENT_IDS_WRAPPED | ROOT_CHANGED;
    if let Some((p, _)) = changed.iter().find(|(_, f)| *f & lost != 0) {
        return CatchUp::FullCrawl(format!("change history incomplete at {}", p.display()));
    }

    let mut events = Vec::new();
    for (path, flags) in changed {
        let Some(path_str) = path.to_str() else {
            continue;
        };
        // Left out before anything is read: macOS asks the user about some.
        // Component-wise, so it also holds for Windows separators.
        let reached = |r: &PathBuf| {
            path.starts_with(r)
                && path
                    .ancestors()
                    .take_while(|a| a != r)
                    .all(|a| !skip(a, is_hidden_name(a)))
        };
        if !roots.iter().any(reached) {
            continue;
        }
        let exists = path.symlink_metadata().is_ok();
        if flags & MUST_SCAN_SUBDIRS != 0 && (exists || roots.iter().any(|r| r.as_path() == path)) {
            if roots.iter().any(|r| r.as_path() == path) {
                return CatchUp::FullCrawl(format!("rescan of watch root {path_str}"));
            }
            rescan(&path, formats, skip, &paths_under, &mut events);
        } else if exists {
            events.push(changed_event(path, formats));
        } else {
            if flags & ITEM_IS_DIR != 0 {
                for child in paths_under(path_str) {
                    events.push(deleted_event(PathBuf::from(child), formats));
                }
            }
            events.push(deleted_event(path, formats));
        }
        if events.len() > MAX_REPLAY_PATHS {
            return CatchUp::FullCrawl(format!("more than {MAX_REPLAY_PATHS} changed paths"));
        }
    }
    if events.is_empty() {
        CatchUp::UpToDate
    } else {
        CatchUp::Events(events)
    }
}

/// Re-reads one subtree: everything on disk is re-indexed, indexed paths that
/// are gone are deleted.
#[cfg_attr(not(any(target_os = "macos", windows)), allow(dead_code))]
fn rescan(
    dir: &Path,
    formats: &[String],
    skip: &Skip,
    paths_under: &impl Fn(&str) -> Vec<String>,
    events: &mut Vec<IndexEvent>,
) {
    events.push(changed_event(dir.to_path_buf(), formats));
    for (path, _) in PrunedWalk::new(dir, Arc::clone(skip)) {
        events.push(changed_event(path, formats));
    }
    if let Some(dir_str) = dir.to_str() {
        for p in paths_under(dir_str) {
            let p = PathBuf::from(p);
            if !skip(&p, is_hidden_name(&p)) && p.symlink_metadata().is_err() {
                events.push(deleted_event(p, formats));
            }
        }
    }
}

fn is_archive(path: &Path, formats: &[String]) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| formats.iter().any(|f| f.eq_ignore_ascii_case(e)))
}

fn changed_event(path: PathBuf, formats: &[String]) -> IndexEvent {
    if is_archive(&path, formats) {
        IndexEvent::ArchiveModified(path)
    } else {
        IndexEvent::Modified(path)
    }
}

fn deleted_event(path: PathBuf, formats: &[String]) -> IndexEvent {
    if is_archive(&path, formats) {
        IndexEvent::ArchiveDeleted(path)
    } else {
        IndexEvent::Deleted(path)
    }
}

#[cfg(target_os = "macos")]
mod fsevents {
    use std::collections::HashMap;
    use std::ffi::{CStr, c_char, c_void};
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::MetadataExt;
    use std::path::{Path, PathBuf};
    use std::ptr::NonNull;
    use std::time::{Duration, Instant};

    use objc2_core_foundation::{CFMutableArray, CFRunLoop, CFString, CFUUID};
    use objc2_core_services as fse;

    use super::Position;

    /// Upper bound on one history replay; FSEvents normally delivers weeks of
    /// history in seconds.
    const REPLAY_TIMEOUT: Duration = Duration::from_secs(120);

    pub(super) fn current_event_id() -> u64 {
        // SAFETY: no arguments; returns a plain integer.
        unsafe { fse::FSEventsGetCurrentEventId() }
    }

    pub(super) fn current_position(roots: &[PathBuf]) -> Option<Position> {
        // Read the event id first: an event racing with the UUID lookups is
        // then replayed again rather than missed.
        // SAFETY: no arguments; returns a plain integer.
        let event_id = unsafe { fse::FSEventsGetCurrentEventId() };
        let mut out = Vec::with_capacity(roots.len());
        for root in roots {
            let dev = std::fs::metadata(root).ok()?.dev();
            out.push((root.to_str()?.to_owned(), volume_uuid(dev as _)?));
        }
        Some(Position {
            event_id,
            roots: out,
            usn: Vec::new(),
        })
    }

    /// None for volumes without an FSEvents store (e.g. network shares),
    /// which cannot be replayed.
    fn volume_uuid(dev: i32) -> Option<String> {
        // SAFETY: takes a device number and returns a retained object or null.
        let uuid = unsafe { fse::FSEventsCopyUUIDForDevice(dev) }?;
        Some(CFUUID::new_string(None, Some(&uuid))?.to_string())
    }

    struct Collector {
        /// FSEvents reports resolved paths (`/private/tmp/x` for `/tmp/x`);
        /// `(resolved prefix, configured root)` maps them back to the paths
        /// the index stores.
        prefixes: Vec<(PathBuf, PathBuf)>,
        changed: HashMap<PathBuf, u32>,
        done: bool,
    }

    impl Collector {
        fn add(&mut self, path: &Path, flags: u32) {
            let path = self
                .prefixes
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
                .unwrap_or_else(|| path.to_path_buf());
            *self.changed.entry(path).or_insert(0) |= flags;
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
        // SAFETY: `info` is the `Collector` passed in the stream context and
        // outlives the stream; without kFSEventStreamCreateFlagUseCFTypes
        // `paths` is an array of `count` C strings and `flags` has `count`
        // entries, all valid for the duration of the callback. `add` does
        // not panic, so nothing unwinds into CoreServices.
        unsafe {
            let col = &mut *info.cast::<Collector>();
            let paths = paths.cast::<*const c_char>().as_ptr();
            let flags = flags.as_ptr();
            for i in 0..count {
                let f = *flags.add(i);
                if f & fse::kFSEventStreamEventFlagHistoryDone != 0 {
                    col.done = true;
                    continue;
                }
                let p = CStr::from_ptr(*paths.add(i));
                col.add(Path::new(std::ffi::OsStr::from_bytes(p.to_bytes())), f);
            }
        }
    }

    /// Collects every change under `roots` since `since`, as path -> OR of
    /// event flags.
    pub(super) fn replay(roots: &[PathBuf], since: u64) -> Result<HashMap<PathBuf, u32>, String> {
        let mut col = Collector {
            prefixes: roots
                .iter()
                .filter_map(|r| Some((r.canonicalize().ok()?, r.clone())))
                .collect(),
            changed: HashMap::new(),
            done: false,
        };
        let paths = CFMutableArray::<CFString>::empty();
        for root in roots {
            let root = root
                .to_str()
                .ok_or_else(|| format!("not UTF-8: {}", root.display()))?;
            paths.append(&CFString::from_str(root));
        }
        let mut ctx = fse::FSEventStreamContext {
            version: 0,
            info: (&raw mut col).cast(),
            retain: None,
            release: None,
            copyDescription: None,
        };
        let run_loop = CFRunLoop::current().ok_or("no run loop on this thread")?;
        let deadline = Instant::now() + REPLAY_TIMEOUT;

        // SAFETY: standard FSEvents lifecycle on this thread's run loop. The
        // stream is stopped, invalidated and released before `col` and `ctx`
        // go out of scope, so the callback never sees a dangling pointer;
        // the stream keeps its own copy of the path array.
        #[allow(deprecated)] // the dispatch queue API needs a queue; a run loop is simpler here
        unsafe {
            let mode = objc2_core_foundation::kCFRunLoopDefaultMode;
            let stream = fse::FSEventStreamCreate(
                None,
                Some(callback),
                &raw mut ctx,
                paths.as_opaque(),
                since,
                0.0,
                fse::kFSEventStreamCreateFlagFileEvents | fse::kFSEventStreamCreateFlagNoDefer,
            );
            if stream.is_null() {
                return Err("FSEventStreamCreate failed".into());
            }
            let Some(mode) = mode else {
                fse::FSEventStreamRelease(stream);
                return Err("no default run loop mode".into());
            };
            fse::FSEventStreamScheduleWithRunLoop(stream, &run_loop, mode);
            if !fse::FSEventStreamStart(stream) {
                fse::FSEventStreamInvalidate(stream);
                fse::FSEventStreamRelease(stream);
                return Err("FSEventStreamStart failed".into());
            }
            while !col.done && Instant::now() < deadline {
                CFRunLoop::run_in_mode(Some(mode), 0.25, false);
            }
            fse::FSEventStreamStop(stream);
            fse::FSEventStreamInvalidate(stream);
            fse::FSEventStreamRelease(stream);
        }
        if col.done {
            Ok(col.changed)
        } else {
            Err(format!(
                "FSEvents history replay timed out after {}s",
                REPLAY_TIMEOUT.as_secs()
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all() -> Skip {
        Arc::new(|_, _| false)
    }

    struct NoIndex;

    impl IndexLookup for NoIndex {
        fn contains(&self, _: &str) -> bool {
            false
        }
        fn children_of(&self, _: &str) -> Vec<String> {
            vec![]
        }
        fn paths_under(&self, _: &str) -> Vec<String> {
            vec![]
        }
    }

    fn kinds(c: &CatchUp) -> Vec<String> {
        let CatchUp::Events(ev) = c else {
            return vec![format!("{c:?}")];
        };
        let mut v: Vec<String> = ev.iter().map(|e| format!("{e:?}")).collect();
        v.sort();
        v
    }

    fn position(roots: &[&str], event_id: u64) -> Position {
        Position {
            event_id,
            roots: roots
                .iter()
                .map(|r| (r.to_string(), format!("vol:{r}")))
                .collect(),
            usn: Vec::new(),
        }
    }

    #[test]
    fn each_root_keeps_its_own_position() {
        let store = FileStore::empty();
        store_for(&store, "/a", &position(&["/a"], 9)).unwrap();
        store_for(&store, "/b", &position(&["/b"], 7)).unwrap();
        assert_eq!(stored_for(&store, "/a"), Some(position(&["/a"], 9)));
        assert_eq!(stored_for(&store, "/b"), Some(position(&["/b"], 7)));
        assert_eq!(stored_for(&store, "/c"), None);
    }

    #[test]
    fn existing_paths_become_modified_and_missing_ones_deleted() {
        let dir = tempfile::TempDir::new().unwrap();
        let root = dir.path().to_path_buf();
        std::fs::write(root.join("kept.txt"), b"x").unwrap();
        std::fs::write(root.join("a.zip"), b"x").unwrap();
        let changed = HashMap::from([
            (root.join("kept.txt"), 0x1000),
            (root.join("a.zip"), 0x100),
            (root.join("gone.txt"), 0x200),
            (PathBuf::from("/elsewhere/x"), 0x100),
        ]);
        let out = plan(
            changed,
            std::slice::from_ref(&root),
            &["zip".into()],
            &all(),
            |_| vec![],
        );
        let k = kinds(&out);
        assert_eq!(k.len(), 3, "{k:?}");
        assert!(k.iter().any(|e| e.starts_with("ArchiveModified")));
        assert!(
            k.iter()
                .any(|e| e.starts_with("Modified") && e.contains("kept.txt"))
        );
        assert!(
            k.iter()
                .any(|e| e.starts_with("Deleted") && e.contains("gone.txt"))
        );
    }

    #[test]
    fn removed_directory_deletes_its_indexed_children() {
        let dir = tempfile::TempDir::new().unwrap();
        let root = dir.path().to_path_buf();
        let sub = root.join("sub");
        let sub_s = sub.to_str().unwrap().to_owned();
        let children = vec![format!("{sub_s}/a"), format!("{sub_s}/b/c")];
        let out = plan(
            HashMap::from([(sub.clone(), 0x200 | ITEM_IS_DIR)]),
            &[root],
            &[],
            &all(),
            |d| {
                if d == sub_s { children.clone() } else { vec![] }
            },
        );
        assert_eq!(kinds(&out).len(), 3);
    }

    #[test]
    fn dropped_events_or_root_rescan_force_a_crawl() {
        let root = PathBuf::from("/w");
        let dropped = plan(
            HashMap::from([(root.join("x"), KERNEL_DROPPED)]),
            std::slice::from_ref(&root),
            &[],
            &all(),
            |_| vec![],
        );
        assert!(matches!(dropped, CatchUp::FullCrawl(_)));
        let rescan = plan(
            HashMap::from([(root.clone(), MUST_SCAN_SUBDIRS)]),
            &[root],
            &[],
            &all(),
            |_| vec![],
        );
        assert!(matches!(rescan, CatchUp::FullCrawl(_)));
    }

    #[test]
    fn subdir_rescan_reindexes_and_prunes() {
        let dir = tempfile::TempDir::new().unwrap();
        let root = dir.path().to_path_buf();
        let sub = root.join("sub");
        std::fs::create_dir(&sub).unwrap();
        std::fs::write(sub.join("new.txt"), b"x").unwrap();
        let stale = format!("{}/old.txt", sub.display());
        let out = plan(
            HashMap::from([(sub.clone(), MUST_SCAN_SUBDIRS)]),
            &[root],
            &[],
            &all(),
            |_| vec![stale.clone()],
        );
        let k = kinds(&out);
        assert!(
            k.iter()
                .any(|e| e.starts_with("Modified") && e.contains("new.txt")),
            "{k:?}"
        );
        assert!(
            k.iter()
                .any(|e| e.starts_with("Deleted") && e.contains("old.txt")),
            "{k:?}"
        );
    }

    #[test]
    fn what_is_left_out_is_neither_reported_nor_walked() {
        let dir = tempfile::TempDir::new().unwrap();
        let root = dir.path().to_path_buf();
        std::fs::create_dir_all(root.join("sub/private/deep")).unwrap();
        std::fs::write(root.join("sub/private/deep/a.txt"), b"x").unwrap();
        std::fs::write(root.join("sub/b.txt"), b"x").unwrap();
        let skip: Skip = Arc::new(|p, _| p.components().any(|c| c.as_os_str() == "private"));
        let indexed = root.join("sub/private/old.txt").display().to_string();
        let out = plan(
            HashMap::from([
                (root.join("sub"), MUST_SCAN_SUBDIRS),
                (root.join("sub/private/deep"), MUST_SCAN_SUBDIRS),
                (root.join("sub/private/gone.txt"), 0),
            ]),
            &[root],
            &[],
            &skip,
            |_| vec![indexed.clone()],
        );
        let k = kinds(&out);
        assert!(k.iter().any(|e| e.contains("b.txt")), "{k:?}");
        assert!(
            !k.iter()
                .any(|e| e.contains("deep") || e.contains("gone.txt")),
            "{k:?}"
        );
        assert_eq!(k.len(), 2, "{k:?}");
    }

    #[test]
    fn moved_in_directory_that_is_gone_again_is_deleted() {
        let dir = tempfile::TempDir::new().unwrap();
        let root = dir.path().to_path_buf();
        let gone = root.join("gone");
        let out = plan(
            HashMap::from([(gone, MUST_SCAN_SUBDIRS | ITEM_IS_DIR)]),
            &[root],
            &[],
            &all(),
            |_| vec![],
        );
        let k = kinds(&out);
        assert!(k.len() == 1 && k[0].starts_with("Deleted"), "{k:?}");
    }

    #[test]
    fn changed_roots_force_a_crawl() {
        let a = Position {
            event_id: 1,
            roots: vec![("/w".into(), "U1".into())],
            usn: vec![],
        };
        let b = Position {
            event_id: 9,
            roots: vec![("/w".into(), "U2".into())],
            usn: vec![],
        };
        assert!(matches!(
            catch_up(&a, &b, &[], &all(), &NoIndex),
            CatchUp::FullCrawl(_)
        ));
        #[cfg(target_os = "macos")]
        assert!(matches!(
            catch_up(&b, &b, &[], &all(), &NoIndex),
            CatchUp::UpToDate
        ));
        assert_eq!(Position::from_json(&a.to_json()), Some(a));
        // Positions stored before the USN field existed still load.
        let old = r#"{"event_id":5,"roots":[["/w","U1"]]}"#;
        assert_eq!(Position::from_json(old).map(|p| p.usn), Some(vec![]));
        let win = Position {
            usn: vec![
                Some(usn::UsnPos {
                    journal: 7,
                    next: 42,
                }),
                None,
            ],
            ..b
        };
        assert_eq!(Position::from_json(&win.to_json()), Some(win));
    }

    /// A live watcher's recovery replays the history from the event it had
    /// reached, rather than scanning: what changed since comes back.
    #[cfg(target_os = "macos")]
    #[test]
    fn recovery_replays_the_history_since_an_event() {
        let dir = tempfile::TempDir::new().unwrap();
        let root = dir.path().to_path_buf();
        std::fs::create_dir(root.join("gone")).unwrap();
        std::fs::write(root.join("gone/inside.txt"), b"x").unwrap();
        std::thread::sleep(std::time::Duration::from_secs(1));
        let since = current_event_id();
        std::fs::write(root.join("new.txt"), b"x").unwrap();
        std::fs::remove_dir_all(root.join("gone")).unwrap();
        std::thread::sleep(std::time::Duration::from_secs(2));
        let out = replay_since(std::slice::from_ref(&root), since, &[], &all(), &NoIndex);
        let k = kinds(&out);
        assert!(
            k.iter()
                .any(|e| e.starts_with("Modified") && e.contains("new.txt")),
            "{k:?}"
        );
        assert!(
            k.iter()
                .any(|e| e.starts_with("Deleted") && e.contains("gone")),
            "{k:?}"
        );
    }

    /// End to end against the real FSEvents history: changes made after a
    /// stored position come back from a replay.
    #[cfg(target_os = "macos")]
    #[test]
    fn fsevents_replay_sees_offline_changes() {
        let dir = tempfile::TempDir::new().unwrap();
        let root = dir.path().to_path_buf();
        std::fs::write(root.join("before.txt"), b"x").unwrap();
        let start = current_position(std::slice::from_ref(&root)).expect("position");
        std::fs::write(root.join("after.txt"), b"x").unwrap();
        std::fs::remove_file(root.join("before.txt")).unwrap();
        // FSEvents writes history asynchronously; give it a moment.
        std::thread::sleep(std::time::Duration::from_secs(2));
        let now = current_position(std::slice::from_ref(&root)).expect("position");
        let out = catch_up(&start, &now, &[], &all(), &NoIndex);
        let k = kinds(&out);
        assert!(
            k.iter()
                .any(|e| e.starts_with("Modified") && e.contains("after.txt")),
            "{k:?}"
        );
        assert!(
            k.iter()
                .any(|e| e.starts_with("Deleted") && e.contains("before.txt")),
            "{k:?}"
        );
    }
}
