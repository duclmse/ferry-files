//! The files of a folder as Ferry's Find in folder lists them (ferry-core's `walk::on_disk`
//! with its ignore rules on), or more of them: never fewer, or a search would lose a file. The
//! same walk is used to fill the index and to answer for it.

use std::collections::HashSet;
use std::fs::Metadata;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Instant, SystemTime};

use ignore::{WalkBuilder, WalkState};

use crate::indexer::crawler::is_hidden_name;
use crate::indexer::exclusions::ExclusionEngine;

/// What tells that a file is still the one that was read. Times are in nanoseconds since 1970.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Stamp {
    pub size: u64,
    pub modified: i64,
    /// Unix: when the file's inode last changed, which a program can't set back as it can the
    /// time of the last write. Windows: when the file was made.
    pub changed: i64,
    /// The inode on Unix.
    pub id: u64,
}

fn nanos(time: std::io::Result<SystemTime>) -> i64 {
    let Ok(time) = time else { return 0 };
    match time.duration_since(SystemTime::UNIX_EPOCH) {
        Ok(d) => i64::try_from(d.as_nanos()).unwrap_or(i64::MAX),
        Err(e) => -i64::try_from(e.duration().as_nanos()).unwrap_or(i64::MAX),
    }
}

impl Stamp {
    pub fn of(m: &Metadata) -> Self {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let at = |s: i64, n: i64| s.saturating_mul(1_000_000_000).saturating_add(n);
            Self {
                size: m.len(),
                modified: at(m.mtime(), m.mtime_nsec()),
                changed: at(m.ctime(), m.ctime_nsec()),
                id: m.ino(),
            }
        }
        #[cfg(not(unix))]
        {
            Self {
                size: m.len(),
                modified: nanos(m.modified()),
                changed: nanos(m.created()),
                id: 0,
            }
        }
    }

    /// The later of its two times.
    pub fn latest(&self) -> i64 {
        self.modified.max(self.changed)
    }
}

pub fn now_nanos() -> i64 {
    nanos(Ok(SystemTime::now()))
}

/// Whether the file is only listed here, its bytes still in the cloud: reading it would
/// download it. As ferry-core's `says_only_in_cloud`.
pub fn only_in_cloud(m: &Metadata) -> bool {
    #[cfg(target_os = "macos")]
    {
        use std::os::macos::fs::MetadataExt;
        // SF_DATALESS (sys/stat.h).
        m.st_flags() & 0x4000_0000 != 0
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // FILE_ATTRIBUTE_OFFLINE, RECALL_ON_OPEN or RECALL_ON_DATA_ACCESS.
        m.file_attributes() & (0x1000 | 0x4_0000 | 0x40_0000) != 0
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        let _ = m;
        false
    }
}

/// Hidden as ferry-core's walk has it: a dot name, or the system's hidden flag.
fn is_hidden(entry: &ignore::DirEntry) -> bool {
    if entry.file_name().as_encoded_bytes().starts_with(b".") {
        return true;
    }
    #[cfg(target_os = "macos")]
    {
        use std::os::macos::fs::MetadataExt;
        // UF_HIDDEN.
        entry.metadata().is_ok_and(|m| m.st_flags() & 0x8000 != 0)
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // FILE_ATTRIBUTE_HIDDEN.
        entry
            .metadata()
            .is_ok_and(|m| m.file_attributes() & 0x2 != 0)
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        false
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Found {
    pub stamp: Stamp,
    pub cloud: bool,
}

#[derive(Debug, Default)]
pub struct Walked {
    pub files: Vec<(PathBuf, Found)>,
    /// Folders not gone into: the exclusions', and those that couldn't be read.
    pub excluded: Vec<PathBuf>,
    pub unreadable: Vec<PathBuf>,
    /// Files listed but not to be read: the exclusions', and those whose details couldn't be.
    pub unread: Vec<PathBuf>,
    /// An error that names no path, so what's missing isn't known.
    pub lost: bool,
    /// Stopped early: too many files, out of time, or told to.
    pub cut: bool,
}

pub struct Walk<'a> {
    pub root: &'a Path,
    /// Hidden files and folders too.
    pub hidden: bool,
    pub engine: Arc<ExclusionEngine>,
    /// Only these files and folders: the files looked for and the folders they're in.
    pub only: Option<Arc<HashSet<PathBuf>>>,
    pub limit: usize,
    pub deadline: Option<Instant>,
    pub stop: &'a AtomicBool,
}

/// The path an error is about, when it's one of reading the disk. A bad line in a `.gitignore`
/// is none: Ferry's walk passes over it too.
fn io_path(e: &ignore::Error) -> Option<Option<PathBuf>> {
    fn path(e: &ignore::Error) -> Option<PathBuf> {
        match e {
            ignore::Error::WithPath { path, .. } => Some(path.clone()),
            ignore::Error::WithDepth { err, .. } | ignore::Error::WithLineNumber { err, .. } => {
                path(err)
            }
            ignore::Error::Partial(all) => all.iter().find_map(path),
            _ => None,
        }
    }
    fn io(e: &ignore::Error) -> Option<&std::io::Error> {
        match e {
            ignore::Error::Partial(all) => all.iter().find_map(io),
            _ => e.io_error(),
        }
    }
    let error = io(e)?;
    // Gone while the folder was walked.
    if error.kind() == std::io::ErrorKind::NotFound {
        return None;
    }
    Some(path(e))
}

#[derive(Default)]
struct Shared {
    out: Walked,
}

/// One thread's part, added to the whole when the thread is done.
struct Part<'a> {
    part: Walked,
    all: &'a Mutex<Shared>,
}

impl Drop for Part<'_> {
    fn drop(&mut self) {
        let mut all = self.all.lock().unwrap_or_else(|e| e.into_inner());
        let part = std::mem::take(&mut self.part);
        all.out.files.extend(part.files);
        all.out.unreadable.extend(part.unreadable);
        all.out.unread.extend(part.unread);
        all.out.lost |= part.lost;
    }
}

impl Walk<'_> {
    pub fn run(self) -> Walked {
        let all = Mutex::new(Shared::default());
        let excluded = Arc::new(Mutex::new((Vec::new(), Vec::new())));
        let count = AtomicUsize::new(0);
        let cut = AtomicBool::new(false);
        let (hidden, engine, only) = (self.hidden, Arc::clone(&self.engine), self.only.clone());
        let left_out = Arc::clone(&excluded);
        WalkBuilder::new(self.root)
            .add_custom_ignore_filename(fs_protocol::code::RGIGNORE)
            .hidden(false)
            .ignore(true)
            .parents(true)
            .git_ignore(true)
            .git_exclude(true)
            // Not the global one: fsd's account may not be the user's, and leaving out more
            // than Ferry does would lose files.
            .git_global(false)
            .follow_links(false)
            .threads(4)
            .filter_entry(move |e| {
                if only.as_ref().is_some_and(|o| !o.contains(e.path())) {
                    return false;
                }
                let name = e.file_name().as_encoded_bytes();
                let dir = e.file_type().is_some_and(|t| t.is_dir());
                if dir
                    && fs_protocol::code::SKIPPED
                        .iter()
                        .any(|s| s.as_bytes() == name)
                {
                    return false;
                }
                if !hidden && is_hidden(e) {
                    return false;
                }
                if engine.should_exclude(e.path(), is_hidden_name(e.path())) {
                    let mut left = left_out.lock().unwrap_or_else(|e| e.into_inner());
                    if dir {
                        left.0.push(e.path().to_path_buf());
                    } else if e.file_type().is_some_and(|t| t.is_file()) {
                        left.1.push(e.path().to_path_buf());
                    }
                    return false;
                }
                true
            })
            .build_parallel()
            .run(|| {
                let mut part = Part {
                    part: Walked::default(),
                    all: &all,
                };
                let (count, cut, stop) = (&count, &cut, self.stop);
                let (limit, deadline) = (self.limit, self.deadline);
                Box::new(move |entry| {
                    if stop.load(Ordering::Relaxed)
                        || cut.load(Ordering::Relaxed)
                        || deadline.is_some_and(|d| Instant::now() >= d)
                    {
                        cut.store(true, Ordering::Relaxed);
                        return WalkState::Quit;
                    }
                    let found = &mut part.part;
                    let failed = |e: &ignore::Error, found: &mut Walked| {
                        let Some(path) = io_path(e) else { return false };
                        match path {
                            Some(p) => match std::fs::symlink_metadata(&p) {
                                Ok(m) if m.is_dir() => found.unreadable.push(p),
                                Ok(_) => found.unread.push(p),
                                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                                Err(_) => found.unreadable.push(p),
                            },
                            None => found.lost = true,
                        }
                        true
                    };
                    let entry = match entry {
                        Ok(entry) => entry,
                        Err(e) => {
                            failed(&e, found);
                            return WalkState::Continue;
                        }
                    };
                    let dir = entry.file_type().is_some_and(|t| t.is_dir());
                    // An ignore file that couldn't be read: which files it takes out, or lets
                    // back in, isn't known.
                    if let Some(e) = entry.error()
                        && failed(e, found)
                        && dir
                    {
                        found.unreadable.push(entry.path().to_path_buf());
                        return WalkState::Skip;
                    }
                    if !entry.file_type().is_some_and(|t| t.is_file()) {
                        return WalkState::Continue;
                    }
                    if count.fetch_add(1, Ordering::Relaxed) >= limit {
                        cut.store(true, Ordering::Relaxed);
                        return WalkState::Quit;
                    }
                    match entry.metadata() {
                        Ok(m) => found.files.push((
                            entry.path().to_path_buf(),
                            Found {
                                stamp: Stamp::of(&m),
                                cloud: only_in_cloud(&m),
                            },
                        )),
                        Err(_) => found.unread.push(entry.into_path()),
                    }
                    WalkState::Continue
                })
            });
        let mut out = all.into_inner().unwrap_or_else(|e| e.into_inner()).out;
        let mut left = excluded.lock().unwrap_or_else(|e| e.into_inner());
        out.excluded = std::mem::take(&mut left.0);
        out.unread.append(&mut left.1);
        out.cut = cut.into_inner();
        out
    }
}
