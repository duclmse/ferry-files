//! The thread that owns the index's writer: it follows `[code]`, lists the folders and reads
//! the files that changed, and publishes each commit with the entries it holds.

use std::collections::{HashMap, HashSet, VecDeque};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use fs_protocol::code::{Encoding, RGIGNORE, SKIPPED, TOO_BIG, folded};
use tokio::sync::RwLock as Shared;

use super::store::{Entry, Store};
use super::walk::{Stamp, Walk, now_nanos, only_in_cloud};
use super::{DIR, Inner, folder_of, offline};
use crate::config::Config;
use crate::indexer::exclusions::{ExclusionEngine, SkipList};

/// Commits are made this often while there's much to read.
const COMMIT_FILES: usize = 2000;
const COMMIT_BYTES: usize = 64 << 20;
const COMMIT_WITHIN: Duration = Duration::from_secs(10);
/// The most files listed of one code folder.
const MOST_IN_FOLDER: usize = 2_000_000;
/// The file beside the index that names the folders read through.
const READ: &str = "read.json";
/// Files changed or looked for are read this many at a time.
const AT_ONCE: usize = 512;

/// Whether a change at `path` is one for the index of `folders`.
pub(super) fn concerns(folders: &[PathBuf], path: &Path) -> bool {
    if ignore_rules_of(path).is_some() {
        return true;
    }
    match folder_of(folders, path) {
        // Nothing below a skipped folder is indexed: a build writes thousands of files there.
        Some(top) => !path
            .strip_prefix(top)
            .ok()
            .and_then(Path::parent)
            .is_some_and(|p| {
                p.iter()
                    .any(|c| SKIPPED.iter().any(|s| s.as_bytes() == c.as_encoded_bytes()))
            }),
        // A folder that holds one was moved or removed.
        None => folders.iter().any(|f| f.starts_with(path)),
    }
}

/// The folder whose files `path` says to leave out, when it's a file for that.
fn ignore_rules_of(path: &Path) -> Option<&Path> {
    if path
        .file_name()
        .is_some_and(|n| n == ".gitignore" || n == ".ignore" || n == RGIGNORE)
    {
        return path.parent();
    }
    if path.ends_with(".git/info/exclude") {
        return path.ancestors().nth(3);
    }
    None
}

/// What of the config the index is made by.
#[derive(PartialEq)]
struct Settings {
    folders: Vec<PathBuf>,
    max: u64,
    skips: SkipList,
    dir: PathBuf,
}

impl Settings {
    fn of(cfg: &Config) -> Self {
        Self {
            folders: cfg.code.folders.clone(),
            max: cfg.code.max_file_bytes.min(TOO_BIG),
            skips: SkipList::of(cfg),
            dir: cfg.data_dir.join(DIR),
        }
    }
}

struct Worker {
    cfg: Arc<Shared<Config>>,
    inner: Arc<Inner>,
    current: Config,
    settings: Settings,
    /// Whether `settings` have been applied.
    applied: bool,
    store: Option<Store>,
    next_id: u64,
    /// Files to read, and from when.
    due: HashMap<PathBuf, Instant>,
    /// Folders to list, and from when.
    rescans: HashMap<PathBuf, Instant>,
    /// Files a listing found new or changed.
    backlog: VecDeque<PathBuf>,
    /// Folders listed whose files are being read.
    listed: HashSet<PathBuf>,
    /// Written since the last commit.
    staged: HashMap<PathBuf, Option<Entry>>,
    staged_bytes: usize,
    staged_since: Instant,
    rescanned: Instant,
    /// Not before this, after the index couldn't be written.
    broken_until: Option<Instant>,
    /// When the index last couldn't be opened or written.
    failed: Option<Instant>,
}

pub(super) fn run(cfg: Arc<Shared<Config>>, inner: Arc<Inner>) {
    let current = cfg.blocking_read().clone();
    let mut worker = Worker {
        settings: Settings::of(&current),
        current,
        cfg,
        inner,
        applied: false,
        store: None,
        next_id: 1,
        due: HashMap::new(),
        rescans: HashMap::new(),
        backlog: VecDeque::new(),
        listed: HashSet::new(),
        staged: HashMap::new(),
        staged_bytes: 0,
        staged_since: Instant::now(),
        rescanned: Instant::now(),
        broken_until: None,
        failed: None,
    };
    let mut looked = Instant::now();
    while !worker.inner.stop.load(Ordering::Relaxed) {
        if !worker.applied || looked.elapsed() >= Duration::from_millis(250) {
            looked = Instant::now();
            worker.follow_config();
        }
        let busy = worker.work();
        worker.commit_when_due(busy);
        if !busy {
            let queue = worker.inner.queue();
            if queue.events.is_empty()
                && queue.look.is_empty()
                && !worker.inner.stop.load(Ordering::Relaxed)
            {
                let _ = worker
                    .inner
                    .wake
                    .wait_timeout(queue, Duration::from_millis(100));
            }
        }
    }
    worker.commit();
}

impl Worker {
    fn follow_config(&mut self) {
        self.current = self.cfg.blocking_read().clone();
        let next = Settings::of(&self.current);
        // Deleted under it: the index is made anew.
        if self.store.is_some() && !Store::is_there(&self.settings.dir) {
            tracing::warn!("The code index was deleted, so it's made anew");
            self.reset(Duration::ZERO);
        }
        if self.broken_until.is_some_and(|t| Instant::now() < t) {
            return;
        }
        if self.applied && next == self.settings {
            return;
        }
        let first = !self.applied;
        let old = std::mem::replace(&mut self.settings, next);
        self.applied = true;
        self.broken_until = None;
        self.inner.queue().folders = self.settings.folders.clone();
        if old.dir != self.settings.dir {
            self.store = None;
        }
        if self.settings.folders.is_empty() {
            self.clear();
            if let Err(e) = Store::delete(&self.settings.dir) {
                // It says a lot about the files, so it mustn't stay.
                tracing::warn!("The code index couldn't be deleted, so it's tried again: {e}");
                self.applied = false;
                self.broken_until = Some(Instant::now() + Duration::from_secs(5));
            }
            return;
        }
        let opened = self.store.is_none();
        if opened && !self.open() {
            return;
        }
        let removed = old
            .folders
            .iter()
            .any(|f| !self.settings.folders.contains(f));
        let changed =
            first || opened || old.max != self.settings.max || old.skips != self.settings.skips;
        let folders = self.settings.folders.clone();
        self.rescans.retain(|f, _| folders.contains(f));
        self.listed.retain(|f| folders.contains(f));
        {
            let mut published = self.inner.write_published();
            // A folder inside one that's been read has been read too, and stays so when the
            // outer one is removed.
            let inside: Vec<PathBuf> = folders
                .iter()
                .filter(|f| super::folder_of_set(&published.read, f))
                .cloned()
                .collect();
            published.read.extend(inside);
            published.read.retain(|f| folders.contains(f));
        }
        self.drop_unwanted(removed || opened);
        for folder in folders {
            if changed || !old.folders.contains(&folder) {
                self.rescans.insert(folder, Instant::now());
            }
        }
    }

    /// Removes what's under no code folder any more, or in a part the exclusions now keep fsd
    /// out of. With `compact`, it leaves the disk too.
    fn drop_unwanted(&mut self, compact: bool) {
        let Ok(engine) = ExclusionEngine::shared(&self.current) else {
            return;
        };
        let gone: Vec<PathBuf> = {
            let published = self.inner.read_published();
            published
                .held
                .keys()
                .chain(self.staged.keys())
                .filter(|p| {
                    folder_of(&self.settings.folders, p)
                        .is_none_or(|top| super::left_out(&engine, top, p))
                })
                .cloned()
                .collect()
        };
        if gone.is_empty() {
            return;
        }
        for path in &gone {
            self.forget(path);
        }
        self.commit();
        if compact && let Some(store) = self.store.as_mut() {
            match store.compact() {
                Ok(()) => self.inner.write_published().searcher = Some(store.searcher()),
                Err(e) => tracing::warn!("The code index couldn't be compacted: {e}"),
            }
        }
    }

    fn open(&mut self) -> bool {
        match Store::open(&self.settings.dir) {
            Ok((store, held)) => {
                self.next_id = held.values().map(|e| e.id).max().unwrap_or(0) + 1;
                let read = std::fs::read(self.settings.dir.join(READ))
                    .ok()
                    .and_then(|b| serde_json::from_slice::<Vec<PathBuf>>(&b).ok())
                    .unwrap_or_default();
                let mut published = self.inner.write_published();
                published.searcher = Some(store.searcher());
                published.held = held;
                published.read = read.into_iter().collect();
                self.store = Some(store);
                true
            }
            Err(e) => {
                tracing::warn!("The code index couldn't be opened: {e}");
                let wait = self.after_failure();
                self.reset(wait);
                false
            }
        }
    }

    fn clear(&mut self) {
        self.store = None;
        self.due.clear();
        self.rescans.clear();
        self.backlog.clear();
        self.listed.clear();
        self.staged.clear();
        self.staged_bytes = 0;
        *self.inner.write_published() = Default::default();
    }

    /// Deletes the index, to be made again from nothing after `wait`.
    fn reset(&mut self, wait: Duration) {
        self.clear();
        if let Err(e) = Store::delete(&self.settings.dir) {
            tracing::warn!("The code index couldn't be deleted: {e}");
        }
        self.applied = false;
        self.broken_until = Some(Instant::now() + wait);
    }

    /// How long to wait after a failure: not at all after the first, which may only be the index
    /// being deleted just then, and a minute after another soon after it, as on a full disk.
    fn after_failure(&mut self) -> Duration {
        let minute = Duration::from_secs(60);
        let before = self.failed.replace(Instant::now());
        if before.is_some_and(|t| t.elapsed() < minute * 2) {
            minute
        } else {
            Duration::ZERO
        }
    }

    /// Makes the index again after it couldn't be written: at once when it was deleted.
    fn unwritable(&mut self, e: &crate::error::AppError) {
        tracing::warn!("The code index couldn't be written: {e}");
        let deleted = !Store::is_there(&self.settings.dir);
        let wait = if deleted {
            Duration::ZERO
        } else {
            self.after_failure()
        };
        self.reset(wait);
    }

    /// Takes what the watcher and the questions told of.
    fn take_queue(&mut self) {
        let (events, look) = {
            let mut queue = self.inner.queue();
            (
                std::mem::take(&mut queue.events),
                std::mem::take(&mut queue.look),
            )
        };
        let now = Instant::now();
        let settled = now + self.inner.timing.settle + Duration::from_millis(100);
        let soon = now + self.inner.timing.commit_after.min(Duration::from_secs(1));
        let folders = self.settings.folders.clone();
        for (path, new) in events {
            if let Some(dir) = ignore_rules_of(&path) {
                for f in &folders {
                    if f.starts_with(dir) || dir.starts_with(f) {
                        self.rescans.entry(f.clone()).or_insert(soon);
                    }
                }
            }
            match folder_of(&folders, &path) {
                Some(top) => {
                    if path.is_dir() {
                        // A folder moved in brings files nothing else tells of.
                        if new {
                            self.rescans.entry(top.clone()).or_insert(soon);
                        }
                        self.inner.queue().dirty.remove(&path);
                    } else {
                        self.due.insert(path, settled);
                    }
                }
                None => {
                    for f in folders.iter().filter(|f| f.starts_with(&path)) {
                        self.rescans.entry(f.clone()).or_insert(soon);
                    }
                    self.inner.queue().dirty.remove(&path);
                }
            }
        }
        for path in look {
            self.due.entry(path).or_insert(now);
        }
    }

    /// Does a part of what's to do. False when there was nothing.
    fn work(&mut self) -> bool {
        self.take_queue();
        if self.store.is_none() {
            return false;
        }
        if self.rescanned.elapsed() >= self.inner.timing.rescan_every {
            self.rescanned = Instant::now();
            for f in &self.settings.folders {
                self.rescans.entry(f.clone()).or_insert_with(Instant::now);
            }
        }
        let now = Instant::now();
        let ready: Vec<PathBuf> = self
            .due
            .iter()
            .filter(|(_, at)| **at <= now)
            .take(AT_ONCE)
            .map(|(p, _)| p.clone())
            .collect();
        if !ready.is_empty() {
            for path in &ready {
                self.due.remove(path);
            }
            self.look_at(ready);
            return true;
        }
        let rescan = self
            .rescans
            .iter()
            .find(|(_, at)| **at <= now)
            .map(|(f, _)| f.clone());
        if let Some(folder) = rescan {
            self.rescans.remove(&folder);
            self.rescan(&folder);
            return true;
        }
        let Some(path) = self.backlog.pop_front() else {
            self.finish_listed();
            return false;
        };
        self.read(&path);
        true
    }

    /// Reads those of `paths` that the folder's listing has: not ignored, skipped or left out.
    fn look_at(&mut self, paths: Vec<PathBuf>) {
        let Ok(engine) = ExclusionEngine::shared(&self.current) else {
            return;
        };
        let mut by_folder: HashMap<PathBuf, Vec<PathBuf>> = HashMap::new();
        for path in paths {
            if let Some(top) = folder_of(&self.settings.folders, &path) {
                by_folder.entry(top.clone()).or_default().push(path);
            }
        }
        for (top, paths) in by_folder {
            if offline(&self.current, &top) {
                continue;
            }
            let only: HashSet<PathBuf> = paths
                .iter()
                .flat_map(|p| p.ancestors().take_while(|a| *a != top))
                .map(Path::to_path_buf)
                .collect();
            let walked = Walk {
                root: &top,
                hidden: true,
                engine: Arc::clone(&engine),
                only: Some(Arc::new(only)),
                limit: usize::MAX,
                deadline: None,
                stop: &self.inner.stop,
            }
            .run();
            let listed: HashSet<PathBuf> = walked.files.into_iter().map(|(p, _)| p).collect();
            for path in paths {
                if listed.contains(&path) {
                    self.read(&path);
                } else {
                    self.inner.queue().dirty.remove(&path);
                    self.forget(&path);
                }
            }
        }
    }

    /// Lists a code folder, notes what's new or changed, and drops what's gone.
    fn rescan(&mut self, folder: &Path) {
        let retry = |w: &mut Self, after| {
            w.rescans
                .insert(folder.to_path_buf(), Instant::now() + after);
        };
        if offline(&self.current, folder) {
            // Its entries stay.
            return retry(self, Duration::from_secs(2));
        }
        let Ok(engine) = ExclusionEngine::shared(&self.current) else {
            return retry(self, Duration::from_secs(60));
        };
        let walked = Walk {
            root: folder,
            hidden: true,
            engine,
            only: None,
            limit: MOST_IN_FOLDER,
            deadline: None,
            stop: &self.inner.stop,
        }
        .run();
        if self.inner.stop.load(Ordering::Relaxed) {
            return;
        }
        if walked.unreadable.iter().any(|d| d == folder) {
            return retry(self, Duration::from_secs(60));
        }
        let mut gone = Vec::new();
        {
            let published = self.inner.read_published();
            let mut seen = HashSet::with_capacity(walked.files.len());
            for (path, found) in &walked.files {
                seen.insert(path.as_path());
                if found.stamp.size > self.settings.max || found.cloud {
                    if published.held.contains_key(path) {
                        gone.push(path.clone());
                    }
                } else {
                    // What's written and waits for its commit counts too.
                    let have = match self.staged.get(path) {
                        Some(staged) => staged.as_ref(),
                        None => published.held.get(path),
                    };
                    if have.map(|e| e.stamp) != Some(found.stamp) {
                        self.backlog.push_back(path.clone());
                    }
                }
            }
            if !walked.cut && !walked.lost {
                gone.extend(
                    published
                        .held
                        .keys()
                        .filter(|p| {
                            folder_of(&self.settings.folders, p).map(PathBuf::as_path)
                                == Some(folder)
                        })
                        .filter(|p| !seen.contains(p.as_path()))
                        .filter(|p| !walked.unreadable.iter().any(|d| p.starts_with(d)))
                        .cloned(),
                );
            }
        }
        for path in gone {
            self.forget(&path);
        }
        self.listed.insert(folder.to_path_buf());
    }

    /// Takes `path` out of the index.
    fn forget(&mut self, path: &Path) {
        let held = self.inner.write_published().held.remove(path).is_some();
        if !held && !self.staged.contains_key(path) {
            return;
        }
        let (Some(store), Some(name)) = (self.store.as_mut(), path.to_str()) else {
            return;
        };
        store.remove(name);
        self.stage(path, None, 0);
    }

    fn stage(&mut self, path: &Path, entry: Option<Entry>, bytes: usize) {
        if self.staged.is_empty() {
            self.staged_since = Instant::now();
        }
        self.staged.insert(path.to_path_buf(), entry);
        self.staged_bytes += bytes;
    }

    /// Whether a file of this stamp has been left alone long enough to be read. If not, and
    /// it's only just changed, it's noted for later. One dated in the future never is.
    fn settled(&mut self, path: &Path, stamp: &Stamp) -> bool {
        let now = now_nanos();
        let settle = i64::try_from(self.inner.timing.settle.as_nanos()).unwrap_or(i64::MAX);
        if stamp.latest() <= now.saturating_sub(settle) {
            return true;
        }
        if stamp.latest() <= now.saturating_add(settle) {
            let at = Instant::now() + self.inner.timing.settle + Duration::from_millis(100);
            self.due.insert(path.to_path_buf(), at);
        }
        false
    }

    /// Reads a file into the index, unless the index has it as it is.
    fn read(&mut self, path: &Path) {
        self.inner.queue().dirty.remove(path);
        // A path that isn't text has no place in the index: Ferry reads it.
        let Some(name) = path.to_str() else { return };
        let max = self.settings.max;
        let Ok(found) = std::fs::symlink_metadata(path) else {
            return self.forget(path);
        };
        if !found.is_file() || found.len() > max || only_in_cloud(&found) {
            return self.forget(path);
        }
        let stamp = Stamp::of(&found);
        if self.inner.read_published().held.get(path).map(|e| e.stamp) == Some(stamp) {
            return;
        }
        if !self.settled(path, &stamp) {
            return;
        }
        let mut how = std::fs::OpenOptions::new();
        how.read(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            // A pipe or a link put in the file's place must not be waited on or followed.
            how.custom_flags(libc_flags());
        }
        let Ok(file) = how.open(path) else {
            return self.forget(path);
        };
        let Ok(opened) = file.metadata() else {
            return self.forget(path);
        };
        let stamp = Stamp::of(&opened);
        if !opened.is_file() || !self.settled(path, &stamp) {
            return;
        }
        let mut data = Vec::new();
        if file.take(max + 1).read_to_end(&mut data).is_err() || data.len() as u64 > max {
            return self.forget(path);
        }
        let bytes = data.len();
        let text = Encoding::read(data).map(|(text, _)| folded(&text));
        let entry = Entry {
            id: self.next_id,
            stamp,
            binary: text.is_none(),
        };
        self.next_id += 1;
        let Some(store) = self.store.as_mut() else {
            return;
        };
        match store.put(name, &entry, text) {
            Ok(()) => self.stage(path, Some(entry), bytes),
            Err(e) => {
                self.unwritable(&e);
            }
        }
    }

    fn commit_when_due(&mut self, busy: bool) {
        if self.staged.is_empty() {
            return;
        }
        let waited = self.staged_since.elapsed();
        if self.staged.len() >= COMMIT_FILES
            || self.staged_bytes >= COMMIT_BYTES
            || waited >= COMMIT_WITHIN
            || (!busy && waited >= self.inner.timing.commit_after)
        {
            self.commit();
        }
    }

    fn commit(&mut self) {
        if self.staged.is_empty() {
            return;
        }
        let Some(store) = self.store.as_mut() else {
            return;
        };
        let searcher = match store.commit() {
            Ok(searcher) => searcher,
            Err(e) => {
                return self.unwritable(&e);
            }
        };
        let mut published = self.inner.write_published();
        let queue = self.inner.queue();
        for (path, entry) in self.staged.drain() {
            match entry {
                Some(entry) if !queue.dirty.contains(&path) => published.held.insert(path, entry),
                _ => published.held.remove(&path),
            };
        }
        published.searcher = Some(searcher);
        self.staged_bytes = 0;
    }

    /// Marks the folders listed as read through, once their files are.
    fn finish_listed(&mut self) {
        if self.listed.is_empty() {
            return;
        }
        self.commit();
        let folders: Vec<PathBuf> = {
            let mut published = self.inner.write_published();
            published.read.extend(self.listed.drain());
            published.read.iter().cloned().collect()
        };
        let written = serde_json::to_vec(&folders)
            .map_err(std::io::Error::other)
            .and_then(|json| std::fs::write(self.settings.dir.join(READ), json));
        if let Err(e) = written {
            tracing::warn!("The code index's list of folders couldn't be written: {e}");
        }
    }
}

#[cfg(unix)]
fn libc_flags() -> i32 {
    (nix::fcntl::OFlag::O_NONBLOCK | nix::fcntl::OFlag::O_NOFOLLOW).bits()
}
