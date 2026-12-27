use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};

pub use fs_protocol::ipc_protocol::{Change, ChangeKind, Notice, RootState};

/// Notices a subscriber may fall behind by before it is told it lagged.
const NOTICE_BACKLOG: usize = 256;

/// Changes kept for `Changes` requests; the oldest go first. Kept in memory
/// only, a few MB at most.
const CHANGES_KEPT: usize = 20_000;

/// A file saved again within this many seconds is one change, not one per
/// save: editors and downloads write the same file over and over.
const SAME_CHANGE_SECS: u64 = 60;

// ---------------------------------------------------------------------------
// IndexMetrics
// ---------------------------------------------------------------------------

pub struct IndexMetrics {
    pub total_files: AtomicU64,
    pub total_dirs: AtomicU64,
    pub content_indexed: AtomicU64,
    /// Unix time the last full crawl finished; 0 before the first.
    pub last_crawl_secs: AtomicU64,
    pub events_processed: AtomicU64,
    pub archive_entries_indexed: AtomicU64,
    pub archives_crawled: AtomicU64,
    /// Each watch path's crawl state, by path as the index stores it.
    roots: RwLock<HashMap<String, Root>>,
    /// What changed, for subscribers (`subscribe`). Sending never waits: a
    /// subscriber that falls behind loses the oldest and is told so.
    notices: tokio::sync::broadcast::Sender<Notice>,
    /// The changes applied since the daemon started, oldest first.
    changes: std::sync::Mutex<VecDeque<Change>>,
}

struct Root {
    state: RootState,
    /// Entries its last or running crawl wrote; the crawl writer adds to it
    /// per batch.
    entries: Arc<AtomicU64>,
    /// Unix seconds its last crawl started and finished; 0 if none did here.
    started: u64,
    finished: u64,
}

/// A watch path's crawl, as the APIs report it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RootProgress {
    pub path: String,
    pub state: RootState,
    pub entries: u64,
    pub started: u64,
    pub finished: u64,
}

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

impl IndexMetrics {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// Sets `root`'s state. `Crawling` starts its count from zero and
    /// returns the counter the crawl adds to; `Ready` with `entries` sets
    /// the count the crawl ended with.
    pub fn set_root(&self, root: &str, state: RootState, entries: Option<u64>) -> Arc<AtomicU64> {
        let Ok(mut roots) = self.roots.write() else {
            return Arc::new(AtomicU64::new(0));
        };
        let r = roots.entry(root.to_owned()).or_insert_with(|| Root {
            state,
            entries: Arc::new(AtomicU64::new(0)),
            started: 0,
            finished: 0,
        });
        match state {
            RootState::Crawling => {
                r.entries.store(0, Ordering::Relaxed);
                r.started = unix_now();
            }
            RootState::Ready if r.state == RootState::Crawling => r.finished = unix_now(),
            _ => {}
        }
        if let Some(n) = entries {
            r.entries.store(n, Ordering::Relaxed);
        }
        r.state = state;
        self.notify(Notice::Root {
            root: root.to_owned(),
            state,
            entries: r.entries.load(Ordering::Relaxed),
        });
        Arc::clone(&r.entries)
    }

    /// Sends `notice` to the subscribers, if any. Never waits.
    pub fn notify(&self, notice: Notice) {
        let _ = self.notices.send(notice);
    }

    /// Whether anyone is subscribed: a notice that costs something to build
    /// is built only then.
    pub fn has_subscribers(&self) -> bool {
        self.notices.receiver_count() > 0
    }

    pub fn subscribe(&self) -> tokio::sync::broadcast::Receiver<Notice> {
        self.notices.subscribe()
    }

    /// Keeps `events` as changes, before they are applied: `indexed` says
    /// whether the index has a path yet, so a file the watcher says was
    /// modified but that is new (FSEvents names a rename's new name so) is
    /// kept as added. A folder's own modification (an entry added or removed
    /// in it) is left out: that entry's change says it. Blocking: it looks
    /// at the files `Modified` names.
    pub fn record_changes(&self, events: &[IndexEvent], indexed: impl Fn(&Path) -> bool) {
        let secs = unix_now();
        let mut got: Vec<Change> = Vec::new();
        for e in events {
            let (kind, path, to) = match e {
                IndexEvent::Created(p) => (ChangeKind::Created, p, None),
                IndexEvent::Deleted(p) => (ChangeKind::Deleted, p, None),
                IndexEvent::Renamed { from, to } => (ChangeKind::Renamed, from, Some(to)),
                IndexEvent::Modified(p) => match std::fs::symlink_metadata(p) {
                    Ok(m) if m.is_dir() => continue,
                    Ok(_) if indexed(p) => (ChangeKind::Modified, p, None),
                    Ok(_) => (ChangeKind::Created, p, None),
                    // FSEvents may say a deleted file was modified.
                    Err(_) => (ChangeKind::Deleted, p, None),
                },
                IndexEvent::ArchiveModified(_) | IndexEvent::ArchiveDeleted(_) => continue,
            };
            got.push(Change {
                secs,
                kind,
                path: path.to_string_lossy().into_owned(),
                to: to.map(|t| t.to_string_lossy().into_owned()),
            });
        }
        let Ok(mut kept) = self.changes.lock() else {
            return;
        };
        for c in got {
            if c.kind == ChangeKind::Modified {
                let n = kept.len();
                let last = kept
                    .iter()
                    .rev()
                    .take(64)
                    .position(|k| k.path == c.path)
                    .map(|j| n - 1 - j);
                let again = last.filter(|&i| {
                    let k = &kept[i];
                    matches!(k.kind, ChangeKind::Modified | ChangeKind::Created)
                        && c.secs.saturating_sub(k.secs) < SAME_CHANGE_SECS
                });
                if let Some(i) = again {
                    // Moved to the end with its new time, so the list stays
                    // in order; a file just added stays added.
                    if let Some(mut k) = kept.remove(i) {
                        k.secs = c.secs;
                        kept.push_back(k);
                    }
                    continue;
                }
            }
            if kept.len() == CHANGES_KEPT {
                kept.pop_front();
            }
            kept.push_back(c);
        }
    }

    /// The changes kept in `dir` and under it (a rename counts where it
    /// started or ended), newest first, at most `limit`, those `shows`
    /// allows.
    pub fn changes_under(
        &self,
        dir: &str,
        limit: usize,
        shows: impl Fn(&str) -> bool,
    ) -> Vec<Change> {
        let Ok(kept) = self.changes.lock() else {
            return vec![];
        };
        let dir = Path::new(dir);
        let inside = |p: &str| Path::new(p).starts_with(dir) && shows(p);
        kept.iter()
            .rev()
            .filter(|c| inside(&c.path) || c.to.as_deref().is_some_and(inside))
            .take(limit)
            .map(|c| {
                let mut c = c.clone();
                // A rename into or out of a folder not shown names only the
                // side that is.
                if !shows(&c.path) {
                    c.kind = ChangeKind::Created;
                    c.path = c.to.take().unwrap_or_default();
                } else if c.to.as_deref().is_some_and(|t| !shows(t)) {
                    c.kind = ChangeKind::Deleted;
                    c.to = None;
                }
                c
            })
            .collect()
    }

    /// Forgets the state of watch paths that are no longer listed.
    pub fn keep_roots(&self, roots: &[PathBuf]) {
        let keep: Vec<String> = roots
            .iter()
            .map(|r| r.to_string_lossy().into_owned())
            .collect();
        if let Ok(mut map) = self.roots.write() {
            map.retain(|k, _| keep.contains(k));
        }
    }

    /// The progress of each of `roots`, in that order. A path with no state
    /// yet is pending.
    pub fn roots(&self, roots: &[PathBuf]) -> Vec<RootProgress> {
        let map = self.roots.read().ok();
        roots
            .iter()
            .map(|r| {
                let path = r.to_string_lossy().into_owned();
                match map.as_ref().and_then(|m| m.get(&path)) {
                    Some(s) => RootProgress {
                        state: s.state,
                        entries: s.entries.load(Ordering::Relaxed),
                        started: s.started,
                        finished: s.finished,
                        path,
                    },
                    None => RootProgress {
                        path,
                        state: RootState::Pending,
                        entries: 0,
                        started: 0,
                        finished: 0,
                    },
                }
            })
            .collect()
    }
}

impl IndexMetrics {
    /// Sets the file and folder counts from the store. A crawl counts up as
    /// it goes, but nothing else does: a restart, watcher events and file
    /// lists change the store without touching the counters. Blocking.
    pub fn recount(&self, store: &crate::store::FileStore) {
        use std::sync::atomic::Ordering;
        match store.entry_counts() {
            Ok((files, dirs)) => {
                self.total_files.store(files, Ordering::Relaxed);
                self.total_dirs.store(dirs, Ordering::Relaxed);
            }
            Err(e) => tracing::warn!("counting index entries: {e}"),
        }
    }
}

impl Default for IndexMetrics {
    fn default() -> Self {
        Self {
            total_files: AtomicU64::new(0),
            total_dirs: AtomicU64::new(0),
            content_indexed: AtomicU64::new(0),
            last_crawl_secs: AtomicU64::new(0),
            events_processed: AtomicU64::new(0),
            archive_entries_indexed: AtomicU64::new(0),
            archives_crawled: AtomicU64::new(0),
            roots: RwLock::new(HashMap::new()),
            notices: tokio::sync::broadcast::channel(NOTICE_BACKLOG).0,
            changes: std::sync::Mutex::new(VecDeque::new()),
        }
    }
}

/// The next notice for a subscriber; `Notice::Lagged` when it fell behind,
/// `None` once the daemon is gone.
pub async fn next_notice(rx: &mut tokio::sync::broadcast::Receiver<Notice>) -> Option<Notice> {
    use tokio::sync::broadcast::error::RecvError;
    match rx.recv().await {
        Ok(n) => Some(n),
        Err(RecvError::Lagged(missed)) => Some(Notice::Lagged(missed)),
        Err(RecvError::Closed) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_root_moves_from_pending_through_crawling_to_ready() {
        let m = IndexMetrics::default();
        let roots = [PathBuf::from("/a"), PathBuf::from("/b")];
        assert!(
            m.roots(&roots)
                .iter()
                .all(|r| r.state == RootState::Pending)
        );
        let count = m.set_root("/a", RootState::Crawling, None);
        count.fetch_add(10, Ordering::Relaxed);
        let now = m.roots(&roots);
        assert_eq!((now[0].state, now[0].entries), (RootState::Crawling, 10));
        assert!(now[0].started > 0);
        m.set_root("/a", RootState::Ready, Some(12));
        let now = m.roots(&roots);
        assert_eq!((now[0].state, now[0].entries), (RootState::Ready, 12));
        assert!(now[0].finished >= now[0].started);
        assert_eq!(now[1].state, RootState::Pending);
        m.keep_roots(&roots[1..]);
        assert_eq!(m.roots(&roots)[0].state, RootState::Pending);
    }

    #[test]
    fn changes_are_kept_newest_first_by_folder() {
        let tmp = tempfile::TempDir::new().unwrap();
        let dir = tmp.path().join("docs");
        std::fs::create_dir(&dir).unwrap();
        let file = dir.join("a.txt");
        std::fs::write(&file, b"x").unwrap();
        let elsewhere = tmp.path().join("other/b.txt");
        let m = IndexMetrics::default();
        let known = |p: &Path| p != dir.join("new.txt");
        m.record_changes(
            &[
                IndexEvent::Created(file.clone()),
                IndexEvent::Modified(dir.clone()),
                IndexEvent::Modified(file.clone()),
                IndexEvent::Created(elsewhere.clone()),
            ],
            known,
        );
        m.record_changes(
            &[
                IndexEvent::Modified(file.clone()),
                IndexEvent::Modified(dir.join("gone.txt")),
                IndexEvent::Renamed {
                    from: dir.join("old.txt"),
                    to: elsewhere.clone(),
                },
            ],
            known,
        );
        std::fs::write(dir.join("new.txt"), b"y").unwrap();
        m.record_changes(&[IndexEvent::Modified(dir.join("new.txt"))], known);
        let d = dir.to_string_lossy().into_owned();
        let got = m.changes_under(&d, 10, |_| true);
        let kinds: Vec<ChangeKind> = got.iter().map(|c| c.kind).collect();
        // The folder's own modification is left out, the file saved again is
        // its one change, and one not indexed yet that the watcher calls
        // modified is added.
        assert_eq!(
            kinds,
            [
                ChangeKind::Created,
                ChangeKind::Renamed,
                ChangeKind::Deleted,
                ChangeKind::Created
            ]
        );
        assert_eq!(got[0].path, dir.join("new.txt").to_string_lossy());
        assert_eq!(got[3].path, file.to_string_lossy());
        // Saved again, it moves up as the newest, still added; but not
        // across its deletion.
        m.record_changes(&[IndexEvent::Modified(file.clone())], known);
        let got = m.changes_under(&d, 10, |_| true);
        assert_eq!((got.len(), got[0].kind), (4, ChangeKind::Created));
        assert_eq!(got[0].path, file.to_string_lossy());
        m.record_changes(&[IndexEvent::Deleted(file.clone())], known);
        m.record_changes(&[IndexEvent::Modified(file.clone())], known);
        assert_eq!(m.changes_under(&d, 10, |_| true).len(), 6);
        assert_eq!(m.changes_under(&d, 1, |_| true).len(), 1);
        let other = tmp.path().join("other").to_string_lossy().into_owned();
        assert_eq!(m.changes_under(&other, 10, |_| true).len(), 2);
        // A rename out of a folder not shown is where it ended up.
        let hidden = d.clone();
        let got = m.changes_under(&other, 10, |p| !Path::new(p).starts_with(&hidden));
        assert_eq!(got[0].kind, ChangeKind::Created);
        assert_eq!(
            (got[0].path.as_str(), got[0].to.as_ref()),
            (elsewhere.to_str().unwrap(), None)
        );
    }

    #[tokio::test]
    async fn a_subscriber_that_falls_behind_is_told_and_never_blocks_the_sender() {
        let m = IndexMetrics::default();
        assert!(!m.has_subscribers());
        m.notify(Notice::Lagged(0));
        let mut rx = m.subscribe();
        assert!(m.has_subscribers());
        for i in 0..NOTICE_BACKLOG + 10 {
            m.notify(Notice::Applied {
                events: i as u32,
                folders: vec![],
            });
        }
        assert_eq!(next_notice(&mut rx).await, Some(Notice::Lagged(10)));
        assert_eq!(
            next_notice(&mut rx).await,
            Some(Notice::Applied {
                events: 10,
                folders: vec![]
            })
        );
        m.set_root("/a", RootState::Crawling, None);
        let mut last = None;
        while let Ok(n) = rx.try_recv() {
            last = Some(n);
        }
        assert_eq!(
            last,
            Some(Notice::Root {
                root: "/a".into(),
                state: RootState::Crawling,
                entries: 0
            })
        );
    }
}

// ---------------------------------------------------------------------------
// IndexEvent
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IndexEvent {
    Created(PathBuf),
    Modified(PathBuf),
    Deleted(PathBuf),
    Renamed { from: PathBuf, to: PathBuf },
    ArchiveModified(PathBuf),
    ArchiveDeleted(PathBuf),
}
