//! The code index: for the folders in `[code]`, an index of the three-letter pieces of their
//! text files, so that Ferry's Find in folder reads only the files that can match.
//!
//! The index only ever narrows what's read. A question is answered by listing the folder's
//! files as they are then (names and details alone), and a file is left out only when the
//! index holds what that very file has, told by its size, times and inode, and that lacks a
//! piece looked for. Every other file is named for Ferry to read. So what the worker hasn't got
//! to, what the watcher missed, a changed `.gitignore` or a crash costs speed, never a result.

mod folders;
mod store;
#[cfg(test)]
mod tests;
mod walk;
mod worker;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, RwLock};
use std::time::{Duration, Instant};

use fs_protocol::code::{CodeFolder, CodeState};
use tantivy::Searcher;
use tokio::sync::RwLock as Shared;

pub use folders::{FolderError, add, remove};

use crate::config::Config;
use crate::indexer::crawler::{IndexEvent, is_hidden_name};
use crate::indexer::exclusions::ExclusionEngine;
use store::{Entry, Store};
use walk::Walk;

/// The index's folder in `data_dir`.
pub const DIR: &str = "code";
/// The most pieces a question names: in `all_of`, in each list of `any_of`, and altogether.
pub const MOST_ALL_OF: usize = 256;
pub const MOST_ALTERNATIVES: usize = 64;
pub const MOST_IN_ALTERNATIVE: usize = 64;
pub const MOST_PIECES: usize = 1024;
/// The most files and folders an answer names as not looked up. Past it, reading everything is
/// as good.
pub const MOST_UNREAD: usize = 20_000;
/// The most files listed for a question: as many as Find in folder reads.
const MOST_FILES: usize = 500_000;
/// How long listing them may take.
const LIST_WITHIN: Duration = Duration::from_secs(20);

#[derive(Debug, Clone, Copy)]
pub struct Timing {
    /// A file changed more recently than this is read later: a second change within the same
    /// tick of the file system's clock would leave it looking as it did.
    pub settle: Duration,
    /// How long changes are gathered before a commit, when there's nothing else to do.
    pub commit_after: Duration,
    /// How often each folder is listed again, for changes the watcher didn't tell of.
    pub rescan_every: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Self {
            settle: Duration::from_secs(3),
            commit_after: Duration::from_secs(2),
            rescan_every: Duration::from_secs(30 * 60),
        }
    }
}

/// What the index holds, as the searcher beside it sees it: an entry is here only once its
/// document can be found.
#[derive(Default)]
struct Published {
    held: HashMap<PathBuf, Entry>,
    searcher: Option<Searcher>,
    /// Folders that have been read through once.
    read: HashSet<PathBuf>,
}

#[derive(Default)]
struct Queue {
    /// The code folders the worker is following.
    folders: Vec<PathBuf>,
    /// What the watcher told of: each path, and whether it's new there.
    events: Vec<(PathBuf, bool)>,
    /// Files a question found out of date.
    look: Vec<PathBuf>,
    /// Told of and not read since: not to be published as read before.
    dirty: HashSet<PathBuf>,
}

struct Inner {
    published: RwLock<Published>,
    queue: Mutex<Queue>,
    wake: Condvar,
    stop: AtomicBool,
    timing: Timing,
}

impl Inner {
    fn queue(&self) -> MutexGuard<'_, Queue> {
        self.queue.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn read_published(&self) -> std::sync::RwLockReadGuard<'_, Published> {
        self.published.read().unwrap_or_else(|e| e.into_inner())
    }

    fn write_published(&self) -> std::sync::RwLockWriteGuard<'_, Published> {
        self.published.write().unwrap_or_else(|e| e.into_inner())
    }
}

/// What's asked of the index: the files under `folder` that have every piece of `all_of` and,
/// when `any_of` has lists, every piece of one of them.
#[derive(Debug, Clone, Default)]
pub struct Question {
    pub folder: PathBuf,
    pub all_of: Vec<String>,
    pub any_of: Vec<Vec<String>>,
    /// Hidden files and folders too.
    pub hidden: bool,
}

/// Paths are relative to the folder asked about, with "/".
#[derive(Debug, Clone)]
pub struct Answer {
    pub state: CodeState,
    /// The files that have the pieces.
    pub files: Vec<String>,
    /// Files to be read whatever they hold, as the index can't say.
    pub unread: Vec<String>,
    /// Folders whose files aren't listed at all.
    pub unread_folders: Vec<String>,
    /// How many files aren't text.
    pub binary: u32,
}

impl Answer {
    fn not(state: CodeState) -> Self {
        Self {
            state,
            files: Vec::new(),
            unread: Vec::new(),
            unread_folders: Vec::new(),
            binary: 0,
        }
    }
}

/// The pieces as the index has them. Refused: none at all, or one the index can't hold, as
/// either would leave out every file.
fn pieces(
    all_of: &[String],
    any_of: &[Vec<String>],
) -> Result<(Vec<String>, Vec<Vec<String>>), String> {
    if all_of.len() > MOST_ALL_OF
        || any_of.len() > MOST_ALTERNATIVES
        || any_of.iter().any(|a| a.len() > MOST_IN_ALTERNATIVE)
        || all_of.len() + any_of.iter().map(Vec::len).sum::<usize>() > MOST_PIECES
    {
        return Err("too many pieces".into());
    }
    if (all_of.is_empty() && any_of.is_empty()) || any_of.iter().any(Vec::is_empty) {
        return Err("no pieces to look for".into());
    }
    let one = |p: &String| {
        let folded = fs_protocol::code::folded(p);
        match folded.chars().count() {
            fs_protocol::code::PIECE => Ok(folded),
            _ => Err(format!(
                "a piece has {} characters",
                fs_protocol::code::PIECE
            )),
        }
    };
    let list = |l: &[String]| l.iter().map(one).collect::<Result<Vec<_>, _>>();
    Ok((
        list(all_of)?,
        any_of.iter().map(|a| list(a)).collect::<Result<_, _>>()?,
    ))
}

/// A path as `config::load` keeps the code folders.
fn resolve(path: &Path) -> std::io::Result<PathBuf> {
    let real = path.canonicalize()?;
    let real = if cfg!(windows) {
        crate::config::without_verbatim(real)
    } else {
        real
    };
    Ok(crate::indexer::exclusions::unaliased(
        &real,
        crate::indexer::exclusions::firmlinks(),
    ))
}

/// The innermost of `folders` that `path` is in, or is.
fn folder_of<'a>(folders: &'a [PathBuf], path: &Path) -> Option<&'a PathBuf> {
    folders
        .iter()
        .filter(|f| path.starts_with(f))
        .max_by_key(|f| f.as_os_str().len())
}

/// The folder is gone, or on a disk that's unplugged.
fn offline(cfg: &Config, folder: &Path) -> bool {
    !folder.is_dir() || crate::disks_kept::unplugged(cfg).holds(folder)
}

/// Whether the exclusions keep fsd out of `folder`, which is in the code folder `top`. `top`
/// itself and what's above it were chosen, so only what's below counts.
fn left_out(engine: &ExclusionEngine, top: &Path, folder: &Path) -> bool {
    engine.keeps_out(folder)
        || folder
            .ancestors()
            .take_while(|a| *a != top)
            .any(|a| engine.should_exclude(a, is_hidden_name(a)))
}

fn relative(top: &Path, path: &Path) -> String {
    let rest = path.strip_prefix(top).unwrap_or(path).to_string_lossy();
    if cfg!(windows) {
        rest.replace('\\', "/")
    } else {
        rest.into_owned()
    }
}

pub struct CodeIndex {
    cfg: Arc<Shared<Config>>,
    inner: Arc<Inner>,
    worker: Mutex<Option<std::thread::JoinHandle<()>>>,
}

impl CodeIndex {
    /// Follows `cfg`'s `[code]` on a thread of its own. Nothing is made on the disk while
    /// there's no code folder.
    pub fn start(cfg: Arc<Shared<Config>>, timing: Timing) -> Arc<Self> {
        let inner = Arc::new(Inner {
            published: RwLock::default(),
            queue: Mutex::default(),
            wake: Condvar::new(),
            stop: AtomicBool::new(false),
            timing,
        });
        let (worker_cfg, worker_inner) = (Arc::clone(&cfg), Arc::clone(&inner));
        let worker = std::thread::Builder::new()
            .name("fsd-code".into())
            .spawn(move || worker::run(worker_cfg, worker_inner))
            .map_err(|e| tracing::error!("The code index's thread didn't start: {e}"))
            .ok();
        Arc::new(Self {
            cfg,
            inner,
            worker: Mutex::new(worker),
        })
    }

    /// Stops the worker after it has committed what it read, waiting a few seconds at most: a
    /// read from a disk that doesn't answer must not hold up shutting down.
    pub fn stop(&self) {
        self.inner.stop.store(true, Ordering::Relaxed);
        self.inner.wake.notify_all();
        let Some(worker) = self.worker.lock().unwrap_or_else(|e| e.into_inner()).take() else {
            return;
        };
        let until = Instant::now() + Duration::from_secs(5);
        while !worker.is_finished() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(20));
        }
        if worker.is_finished() {
            let _ = worker.join();
        }
    }

    /// The watcher's changes. Quick: what's told of is no longer trusted, and is read later.
    pub fn events(&self, batch: &[IndexEvent]) {
        let mut told = Vec::new();
        {
            let mut queue = self.inner.queue();
            if queue.folders.is_empty() {
                return;
            }
            for event in batch {
                let paths: &[(&PathBuf, bool)] = match event {
                    IndexEvent::Created(p) => &[(p, true)],
                    IndexEvent::Modified(p)
                    | IndexEvent::Deleted(p)
                    | IndexEvent::ArchiveModified(p)
                    | IndexEvent::ArchiveDeleted(p) => &[(p, false)],
                    IndexEvent::Renamed { from, to } => &[(from, false), (to, true)],
                };
                for &(path, new) in paths {
                    if !worker::concerns(&queue.folders, path) {
                        continue;
                    }
                    queue.dirty.insert(path.clone());
                    queue.events.push((path.clone(), new));
                    told.push(path.clone());
                }
            }
        }
        if told.is_empty() {
            return;
        }
        {
            let mut published = self.inner.write_published();
            for path in &told {
                published.held.remove(path);
            }
        }
        self.inner.wake.notify_all();
    }

    /// Answers `question`. Lists the folder, so it runs off the async threads; `stop` gives it
    /// up.
    pub fn ask(&self, question: &Question, stop: &AtomicBool) -> Result<Answer, String> {
        self.ask_shown(question, stop, &|_| true)
    }

    /// `ask`, for a client that may not see every folder: `shown` is asked about the folder as
    /// it resolves, so that no link leads to one it may not.
    pub fn ask_shown(
        &self,
        question: &Question,
        stop: &AtomicBool,
        shown: &dyn Fn(&Path) -> bool,
    ) -> Result<Answer, String> {
        let (all_of, any_of) = pieces(&question.all_of, &question.any_of)?;
        let cfg = self.cfg.blocking_read().clone();
        let folder = match resolve(&question.folder) {
            Ok(folder) => folder,
            Err(_) if folder_of(&cfg.code.folders, &question.folder).is_some() => {
                return Ok(Answer::not(CodeState::Offline));
            }
            Err(_) => return Ok(Answer::not(CodeState::NotIndexed)),
        };
        if !shown(&folder) {
            return Ok(Answer::not(CodeState::NotIndexed));
        }
        let Some(top) = folder_of(&cfg.code.folders, &folder) else {
            return Ok(Answer::not(CodeState::NotIndexed));
        };
        if offline(&cfg, &folder) {
            return Ok(Answer::not(CodeState::Offline));
        }
        let engine = ExclusionEngine::shared(&cfg).map_err(|e| e.to_string())?;
        if left_out(&engine, top, &folder) {
            return Ok(Answer::not(CodeState::NotIndexed));
        }
        let ready = |p: &Published| p.searcher.is_some() && folder_of_set(&p.read, &folder);
        if !ready(&self.inner.read_published()) {
            return Ok(Answer::not(CodeState::Reading));
        }
        let walked = Walk {
            root: &folder,
            hidden: question.hidden,
            engine,
            only: None,
            limit: MOST_FILES,
            deadline: Some(Instant::now() + LIST_WITHIN),
            stop,
        }
        .run();
        if walked.cut {
            return Ok(Answer::not(CodeState::TooLarge));
        }
        if walked.lost {
            return Ok(Answer::not(CodeState::TooChanged));
        }
        if walked.unreadable.contains(&folder) {
            return Ok(Answer::not(CodeState::NotIndexed));
        }
        let mut answer = Answer::not(CodeState::Ready);
        let mut stale = Vec::new();
        {
            let published = self.inner.read_published();
            let Some(searcher) = published.searcher.as_ref().filter(|_| ready(&published)) else {
                return Ok(Answer::not(CodeState::Reading));
            };
            let ids = match Store::matching(searcher, &all_of, &any_of) {
                Ok(ids) => ids,
                Err(e) => {
                    tracing::warn!("The code index couldn't be searched: {e}");
                    return Ok(Answer::not(CodeState::Reading));
                }
            };
            for (path, found) in &walked.files {
                match published.held.get(path) {
                    Some(e) if e.stamp == found.stamp && !found.cloud => {
                        if e.binary {
                            answer.binary = answer.binary.saturating_add(1);
                        } else if ids.contains(&e.id) {
                            answer.files.push(relative(&folder, path));
                        }
                    }
                    _ => {
                        answer.unread.push(relative(&folder, path));
                        if !found.cloud && found.stamp.size <= cfg.code.max_file_bytes {
                            stale.push(path.clone());
                        }
                    }
                }
            }
        }
        answer
            .unread
            .extend(walked.unread.iter().map(|p| relative(&folder, p)));
        answer.unread_folders.extend(
            walked
                .excluded
                .iter()
                .chain(&walked.unreadable)
                .map(|p| relative(&folder, p)),
        );
        if answer.unread.len() + answer.unread_folders.len() > MOST_UNREAD {
            answer = Answer::not(CodeState::TooChanged);
        }
        if !stale.is_empty() {
            stale.truncate(MOST_UNREAD);
            self.inner.queue().look.append(&mut stale);
            self.inner.wake.notify_all();
        }
        answer.files.sort_unstable();
        answer.unread.sort_unstable();
        answer.unread_folders.sort_unstable();
        Ok(answer)
    }

    /// The code folders, with what's known of each. Reads the index's size from the disk.
    pub fn folders(&self) -> Vec<CodeFolder> {
        let cfg = self.cfg.blocking_read().clone();
        let on_disk = dir_size(&cfg.data_dir.join(DIR));
        let published = self.inner.read_published();
        let total: u64 = published.held.values().map(|e| e.stamp.size).sum();
        cfg.code
            .folders
            .iter()
            .map(|folder| {
                let (mut files, mut bytes) = (0, 0);
                for (path, e) in &published.held {
                    if path.starts_with(folder) {
                        files += 1;
                        bytes += e.stamp.size;
                    }
                }
                let state = if offline(&cfg, folder) {
                    CodeState::Offline
                } else if folder_of_set(&published.read, folder) {
                    CodeState::Ready
                } else {
                    CodeState::Reading
                };
                let disk_bytes = (u128::from(on_disk) * u128::from(bytes))
                    .checked_div(u128::from(total))
                    .and_then(|n| u64::try_from(n).ok())
                    .unwrap_or(0);
                CodeFolder {
                    path: folder.to_string_lossy().into_owned(),
                    state,
                    files,
                    bytes,
                    disk_bytes,
                }
            })
            .collect()
    }
}

impl Drop for CodeIndex {
    fn drop(&mut self) {
        self.inner.stop.store(true, Ordering::Relaxed);
        self.inner.wake.notify_all();
    }
}

fn folder_of_set(set: &HashSet<PathBuf>, path: &Path) -> bool {
    path.ancestors().any(|a| set.contains(a))
}

fn dir_size(dir: &Path) -> u64 {
    std::fs::read_dir(dir).map_or(0, |entries| {
        entries
            .flatten()
            .filter_map(|e| e.metadata().ok())
            .filter(|m| m.is_file())
            .map(|m| m.len())
            .sum()
    })
}
