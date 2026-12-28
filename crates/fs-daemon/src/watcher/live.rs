//! Live change sources of our own, and the recovery every source shares.
//!
//! Each disk is followed by its own change log where fsd can read it: the
//! NTFS USN journal on Windows (`usn`), fanotify on Linux (`fanotify`),
//! FSEvents on a Mac (`fsevents`). A log keeps up with a whole disk for the
//! cost of one reader. Where there is none (a network share, FAT, no
//! administrator rights) the watch paths, or only `watcher.live_folders`
//! inside them, are followed folder by folder: ReadDirectoryChangesW with a
//! large buffer that reports overflow (`rdcw`), inotify (`inotify`), or
//! FSEvents on the path. No source loses changes silently: when one learns
//! that it lost some, the timestamp scan (`journal::changes_since`) finds
//! them, as it does for changes made while the daemon was stopped.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::sync::{RwLock, mpsc, watch};
use tokio_util::sync::CancellationToken;

use crate::config::Config;
use crate::indexer::crawler::IndexEvent;
use crate::indexer::exclusions::{ExclusionEngine, folders_left_out};
use crate::store::FileStore;

use super::journal::{self, CatchUp};

mod device;
#[cfg(target_os = "linux")]
mod fanotify;
#[cfg(target_os = "macos")]
mod fsevents;
#[cfg(target_os = "linux")]
mod inotify;
#[cfg(target_os = "macos")]
mod parts;
mod rdcw;
mod usn;

/// What a source thread hands the async side.
pub(super) enum Msg {
    Events(Vec<IndexEvent>),
    /// Changes made since `since` (Unix seconds) may be missing.
    Lost {
        since: u64,
        reason: String,
    },
}

/// What the FSEvents source follows, shared with the task that knows the
/// settings and with the recovery. Unused elsewhere.
#[derive(Default)]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(super) struct Following {
    left_out: std::sync::Mutex<Vec<PathBuf>>,
    followed: std::sync::Mutex<Vec<PathBuf>>,
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
impl Following {
    /// The folders the settings leave out whole.
    fn left_out(&self) -> Vec<PathBuf> {
        self.left_out.lock().map(|l| l.clone()).unwrap_or_default()
    }

    fn set_left_out(&self, folders: Vec<PathBuf>) {
        if let Ok(mut l) = self.left_out.lock() {
            *l = folders;
        }
    }

    /// The folders followed, empty before that is known.
    fn followed(&self) -> Vec<PathBuf> {
        self.followed.lock().map(|f| f.clone()).unwrap_or_default()
    }

    fn set_followed(&self, folders: Vec<PathBuf>) {
        if let Ok(mut f) = self.followed.lock() {
            *f = folders;
        }
    }
}

/// Changes collected over one debounce window, in arrival order. A path
/// changed several times keeps only its last change, unless a rename
/// touching it came in between: the rename moves rows, so what came before
/// and after it are different files.
#[derive(Default)]
pub(super) struct Batch {
    events: Vec<Option<IndexEvent>>,
    latest: HashMap<PathBuf, usize>,
    opened: Option<Instant>,
}

impl Batch {
    pub(super) fn push(&mut self, event: IndexEvent) {
        self.opened.get_or_insert_with(Instant::now);
        match &event {
            IndexEvent::Renamed { from, to } => {
                self.latest.remove(from);
                self.latest.remove(to);
            }
            IndexEvent::Created(p)
            | IndexEvent::Modified(p)
            | IndexEvent::Deleted(p)
            | IndexEvent::ArchiveModified(p)
            | IndexEvent::ArchiveDeleted(p) => {
                if let Some(i) = self.latest.insert(p.clone(), self.events.len()) {
                    self.events[i] = None;
                }
            }
        }
        self.events.push(Some(event));
    }

    #[cfg_attr(not(windows), allow(dead_code))]
    fn is_empty(&self) -> bool {
        self.opened.is_none()
    }

    /// When the batch is to be applied; `None` while it is empty.
    pub(super) fn deadline(&self, window: Duration) -> Option<Instant> {
        self.opened.map(|t| t + window)
    }

    pub(super) fn take(&mut self) -> Vec<IndexEvent> {
        self.latest.clear();
        self.opened = None;
        std::mem::take(&mut self.events)
            .into_iter()
            .flatten()
            .collect()
    }
}

/// How long a source thread waits for the next change before it checks
/// for shutdown and a due batch.
const POLL: Duration = Duration::from_millis(50);

/// How long a source waits before trying again after its watch failed.
#[cfg_attr(not(windows), allow(dead_code))]
const RETRY: Duration = Duration::from_secs(5);

pub(super) fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// How long until `batch` is due, at most [`POLL`].
pub(super) fn wait_for(batch: &Batch, window: Duration) -> Duration {
    batch.deadline(window).map_or(POLL, |d| {
        d.saturating_duration_since(Instant::now()).min(POLL)
    })
}

/// Sleeps for `d` in [`POLL`] steps; false when shutdown was asked for.
#[cfg_attr(not(windows), allow(dead_code))]
pub(super) fn pause(d: Duration, stop: &std::sync::atomic::AtomicBool) -> bool {
    let end = Instant::now() + d;
    while Instant::now() < end {
        if stop.load(std::sync::atomic::Ordering::Relaxed) {
            return false;
        }
        std::thread::sleep(POLL.min(end.saturating_duration_since(Instant::now())));
    }
    !stop.load(std::sync::atomic::Ordering::Relaxed)
}

/// Finds the changes lost since each time it is sent. On a Mac that is
/// FSEvents' history replayed from the event the watcher had reached then
/// (`mark`), which takes a second or two; elsewhere, or when the history
/// has a gap, it is the timestamp scan, which reads every folder under the
/// watch paths and took minutes on a whole disk. Requests that arrive while
/// one runs are merged into one more from the earliest of them: both read
/// the tree as it is when they run, so one pass covers every loss before.
#[derive(Clone)]
pub(super) struct Recovery {
    tx: mpsc::UnboundedSender<Request>,
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    marks: Marks,
    following: Arc<Following>,
}

/// A scan asked for: of the watch paths `roots` (all of them when `None`)
/// for changes since `since` (Unix seconds). `lost` when a source lost
/// changes, rather than a scheduled scan of paths no source follows.
struct Request {
    since: u64,
    reason: String,
    roots: Option<Vec<PathBuf>>,
    lost: bool,
}

/// `(Unix seconds, FSEvents event id)` as batches arrived, oldest first: the
/// event to replay from for a loss since some time. Empty where there is no
/// history to replay.
type Marks = Arc<std::sync::Mutex<std::collections::VecDeque<(u64, u64)>>>;

/// Marks older than this are dropped: a loss is from the batch before it.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
const MARKS_KEPT_SECS: u64 = 3600;

/// How much older than a loss the mark replayed from is. A mark is
/// FSEvents' newest id when a batch arrives, but under load notify's stream
/// runs seconds behind it: replayed from a mark just before the loss, the
/// history began after the changes lost (10,000 deletes stayed listed).
/// Replaying more is safe, as `journal::plan` reads each path as it is now.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
const MARK_MARGIN_SECS: u64 = 30;

/// The event id of the last mark taken [`MARK_MARGIN_SECS`] or more before
/// `since`, else the first, taken as the watcher started.
fn mark_before(marks: &Marks, since: u64) -> Option<u64> {
    let marks = marks.lock().ok()?;
    let by = since.saturating_sub(MARK_MARGIN_SECS);
    marks
        .iter()
        .rev()
        .find(|(secs, _)| *secs <= by)
        .or(marks.front())
        .map(|(_, id)| *id)
}

impl Recovery {
    pub(super) fn spawn(
        config: Arc<RwLock<Config>>,
        roots: Vec<PathBuf>,
        index: Arc<FileStore>,
        reindex: watch::Sender<bool>,
        events: mpsc::Sender<IndexEvent>,
        shutdown: CancellationToken,
    ) -> Self {
        let (tx, mut rx) = mpsc::unbounded_channel::<Request>();
        let marks = Marks::default();
        let following = Arc::<Following>::default();
        let this = Self {
            tx,
            marks: Arc::clone(&marks),
            following: Arc::clone(&following),
        };
        this.mark();
        tokio::spawn(async move {
            loop {
                let mut first = tokio::select! {
                    _ = shutdown.cancelled() => return,
                    next = rx.recv() => match next {
                        Some(next) => next,
                        None => return,
                    },
                };
                let mut merged = 1;
                while let Ok(more) = rx.try_recv() {
                    first.since = first.since.min(more.since);
                    first.lost |= more.lost;
                    first.roots = match (first.roots, more.roots) {
                        (Some(mut a), Some(b)) => {
                            a.extend(b);
                            a.sort();
                            a.dedup();
                            Some(a)
                        }
                        _ => None,
                    };
                    merged += 1;
                }
                let Request {
                    since,
                    reason,
                    roots: scope,
                    lost,
                } = first;
                let more = if merged > 1 {
                    format!(", and {} more times", merged - 1)
                } else {
                    String::new()
                };
                if lost {
                    tracing::warn!(
                        "watcher lost changes ({reason}{more}); scanning for changes since {since}"
                    );
                } else {
                    tracing::debug!("{reason}{more}: scanning for changes since {since}");
                }
                // The folders left out are left out of the history too: a
                // burst there would leave a gap in it as well.
                let replayed: Vec<PathBuf> = match &scope {
                    None => following.followed(),
                    Some(_) => Vec::new(),
                };
                let roots = scope.unwrap_or_else(|| roots.clone());
                let (formats, exclusions) = {
                    let c = config.read().await;
                    (
                        c.archive_index.formats.clone(),
                        ExclusionEngine::for_config(&c),
                    )
                };
                let index = Arc::clone(&index);
                let start = Instant::now();
                let from_event = mark_before(&marks, since);
                let plan = tokio::task::spawn_blocking(move || {
                    // Only a Mac takes marks, so elsewhere there is no history to replay.
                    #[cfg(not(target_os = "macos"))]
                    let _ = (from_event, start, replayed);
                    #[cfg(target_os = "macos")]
                    if let Some(id) = from_event {
                        let replayed = if replayed.is_empty() {
                            &roots
                        } else {
                            &replayed
                        };
                        match journal::replay_since(replayed, id, &formats, &*index) {
                            CatchUp::FullCrawl(why) => tracing::info!(
                                "recovery: FSEvents history since event {id} won't do ({why}); scanning instead"
                            ),
                            found => {
                                tracing::info!(
                                    "recovery: replayed FSEvents history since event {id} in {:.1}s",
                                    start.elapsed().as_secs_f64()
                                );
                                return found;
                            }
                        }
                    }
                    let excl = match exclusions {
                        Ok(e) => e,
                        Err(e) => return CatchUp::FullCrawl(format!("exclusions: {e}")),
                    };
                    let skip = |p: &std::path::Path, hidden: bool| excl.should_exclude(p, hidden);
                    journal::changes_since(&roots, since, &formats, &skip, &*index)
                })
                .await;
                match plan {
                    Ok(CatchUp::UpToDate) if lost => tracing::info!(
                        "recovery scan: nothing missing ({:.1}s)",
                        start.elapsed().as_secs_f64()
                    ),
                    Ok(CatchUp::UpToDate) => tracing::debug!(
                        "scheduled scan: nothing changed ({:.1}s)",
                        start.elapsed().as_secs_f64()
                    ),
                    Ok(CatchUp::Events(found)) => {
                        tracing::info!(
                            "recovery scan: applying {} changes ({:.1}s)",
                            found.len(),
                            start.elapsed().as_secs_f64()
                        );
                        for ev in found {
                            if events.send(ev).await.is_err() {
                                return;
                            }
                        }
                    }
                    Ok(CatchUp::FullCrawl(why)) => {
                        tracing::warn!("recovery scan: {why}; reindexing");
                        let _ = reindex.send(true);
                    }
                    Err(e) => tracing::warn!("recovery scan failed: {e}"),
                }
            }
        });
        this
    }

    pub(super) fn request(&self, since: u64, reason: String) {
        let _ = self.tx.send(Request {
            since,
            reason,
            roots: None,
            lost: true,
        });
    }

    /// A scan of `roots`, which no source follows, for what changed since
    /// `since`.
    fn scan(&self, since: u64, roots: Vec<PathBuf>) {
        let _ = self.tx.send(Request {
            since,
            reason: "scheduled scan of the watch paths followed by scans".into(),
            roots: Some(roots),
            lost: false,
        });
    }

    /// Notes where FSEvents' history is now, for a loss reported later from
    /// this time on. Called as each batch arrives.
    pub(super) fn mark(&self) {
        #[cfg(target_os = "macos")]
        if let Ok(mut marks) = self.marks.lock() {
            let now = unix_now();
            marks.push_back((now, journal::current_event_id()));
            // Kept: the newest mark old enough for any loss still to come.
            while marks.len() > 1
                && marks[0].0 + MARKS_KEPT_SECS < now
                && marks[1].0 + MARKS_KEPT_SECS < now
            {
                marks.pop_front();
            }
        }
    }
}

/// Follows `roots` with the sources [`start`] picks until shutdown, and
/// scans the watch paths it leaves to scans every `watcher.scan_secs`.
pub(super) async fn run(
    config: Arc<RwLock<Config>>,
    roots: Vec<PathBuf>,
    tx: mpsc::Sender<IndexEvent>,
    recovery: Recovery,
    shutdown: CancellationToken,
) -> std::result::Result<(), String> {
    let settings = config.read().await.watcher.clone();
    let (msg_tx, mut msg_rx) = mpsc::unbounded_channel::<Msg>();
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let following = Arc::clone(&recovery.following);
    if cfg!(target_os = "macos") {
        following.set_left_out(folders_left_out(&*config.read().await));
    }
    let Sources { threads, scanned } = start(&roots, &settings, msg_tx, &stop, &following)?;
    tracing::info!(
        "filesystem watcher started ({} ms window{})",
        settings.debounce_ms,
        if scanned.is_empty() {
            String::new()
        } else {
            format!(
                "; {} watch paths scanned every {} s",
                scanned.len(),
                settings.scan_secs
            )
        }
    );
    let mut scans = (!scanned.is_empty()).then(|| {
        let every = Duration::from_secs(settings.scan_secs.max(60));
        tokio::time::interval_at(tokio::time::Instant::now() + every, every)
    });
    // A scan reads modification times, which a file written in the second
    // a scan ran in may share with what it already saw.
    let mut scanned_from = unix_now().saturating_sub(2);

    let mut settings_read = tokio::time::interval(Duration::from_secs(1));
    'run: loop {
        let tick = async {
            match scans.as_mut() {
                Some(i) => i.tick().await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            _ = shutdown.cancelled() => break,
            _ = tick => {
                let next = unix_now().saturating_sub(2);
                recovery.scan(scanned_from, scanned.clone());
                scanned_from = next;
            }
            _ = settings_read.tick(), if cfg!(target_os = "macos") => {
                following.set_left_out(folders_left_out(&*config.read().await));
            }
            msg = msg_rx.recv() => match msg {
                Some(Msg::Events(events)) => {
                    recovery.mark();
                    let formats = config.read().await.archive_index.formats.clone();
                    for ev in events {
                        if tx.send(super::with_formats(ev, &formats)).await.is_err() {
                            tracing::warn!("watcher event channel closed");
                            break 'run;
                        }
                    }
                }
                Some(Msg::Lost { since, reason }) => recovery.request(since, reason),
                None => break,
            },
        }
    }
    tracing::info!("watcher shutting down");
    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    let _ = tokio::task::spawn_blocking(move || {
        for t in threads {
            let _ = t.join();
        }
    })
    .await;
    Ok(())
}

/// The sources started for the watch paths.
#[derive(Default)]
struct Sources {
    threads: Vec<std::thread::JoinHandle<()>>,
    /// Watch paths no source follows whole, left to scheduled scans.
    scanned: Vec<PathBuf>,
}

/// What the watch paths `rest`, which no disk's change log covers, are
/// followed by: the folders followed folder by folder, and the watch paths
/// left to scans. Without `live` folders that is every watch path, followed
/// whole; with them, only those inside, and their watch paths are scanned.
fn per_folder(rest: &[PathBuf], live: &[PathBuf]) -> (Vec<PathBuf>, Vec<PathBuf>) {
    if live.is_empty() {
        return (rest.to_vec(), Vec::new());
    }
    let mut folders: Vec<PathBuf> = Vec::new();
    let mut scanned = Vec::new();
    for root in rest {
        if live.iter().any(|l| root.starts_with(l)) {
            folders.push(root.clone());
            continue;
        }
        let mut inside: Vec<&PathBuf> = live.iter().filter(|l| l.starts_with(root)).collect();
        inside.sort();
        // Sorted, a folder comes before those inside it.
        for l in inside {
            if !folders.iter().any(|f| l.starts_with(f)) {
                folders.push(l.clone());
            }
        }
        scanned.push(root.clone());
    }
    (folders, scanned)
}

fn window(settings: &crate::config::WatcherConfig) -> Duration {
    Duration::from_millis(settings.debounce_ms)
}

#[cfg(windows)]
fn start(
    roots: &[PathBuf],
    settings: &crate::config::WatcherConfig,
    tx: mpsc::UnboundedSender<Msg>,
    stop: &Arc<std::sync::atomic::AtomicBool>,
    _following: &Arc<Following>,
) -> std::result::Result<Sources, String> {
    use crate::config::WatcherBackend;

    let window = window(settings);
    let mut threads = Vec::new();
    let mut rest: Vec<PathBuf> = roots.to_vec();
    if settings.backend == WatcherBackend::Native {
        let (journaled, threads_usn) = usn::start(roots, window, &tx, stop);
        rest.retain(|r| !journaled.contains(r));
        threads.extend(threads_usn);
    }
    let (folders, scanned) = per_folder(&rest, &settings.live_folders);
    let buffer = (settings.buffer_kib.max(4) as usize) * 1024;
    for folder in folders {
        threads.push(rdcw::start(
            folder,
            window,
            buffer,
            tx.clone(),
            Arc::clone(stop),
        )?);
    }
    Ok(Sources { threads, scanned })
}

#[cfg(target_os = "linux")]
fn start(
    roots: &[PathBuf],
    settings: &crate::config::WatcherConfig,
    tx: mpsc::UnboundedSender<Msg>,
    stop: &Arc<std::sync::atomic::AtomicBool>,
    _following: &Arc<Following>,
) -> std::result::Result<Sources, String> {
    use crate::config::WatcherBackend;

    let window = window(settings);
    let mut threads = Vec::new();
    let mut rest: Vec<PathBuf> = roots.to_vec();
    if settings.backend == WatcherBackend::Native {
        let (covered, thread) = fanotify::start(roots, window, &tx, stop);
        rest.retain(|r| !covered.contains(r));
        threads.extend(thread);
    }
    let (folders, scanned) = per_folder(&rest, &settings.live_folders);
    if !folders.is_empty() {
        threads.push(inotify::start(folders, window, tx, Arc::clone(stop))?);
    }
    Ok(Sources { threads, scanned })
}

/// FSEvents follows every local disk whole whatever the paths asked for, so
/// a Mac's local watch paths are followed whole either way; a network
/// share's FSEvents see only this Mac's own changes to it.
#[cfg(target_os = "macos")]
fn start(
    roots: &[PathBuf],
    settings: &crate::config::WatcherConfig,
    tx: mpsc::UnboundedSender<Msg>,
    stop: &Arc<std::sync::atomic::AtomicBool>,
    following: &Arc<Following>,
) -> std::result::Result<Sources, String> {
    let (mut paths, rest): (Vec<PathBuf>, Vec<PathBuf>) =
        roots.iter().cloned().partition(|r| fsevents::is_local(r));
    let (folders, scanned) = per_folder(&rest, &settings.live_folders);
    paths.extend(folders);
    let mut threads = Vec::new();
    if !paths.is_empty() {
        threads.push(fsevents::start(
            paths,
            window(settings),
            tx,
            Arc::clone(stop),
            Arc::clone(following),
        )?);
    }
    Ok(Sources { threads, scanned })
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
fn start(
    roots: &[PathBuf],
    settings: &crate::config::WatcherConfig,
    _tx: mpsc::UnboundedSender<Msg>,
    _stop: &Arc<std::sync::atomic::AtomicBool>,
    _following: &Arc<Following>,
) -> std::result::Result<Sources, String> {
    let _ = window(settings);
    tracing::warn!("no live watcher on this system: the watch paths are scanned instead");
    Ok(Sources {
        threads: Vec::new(),
        scanned: roots.to_vec(),
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_loss_replays_from_a_mark_well_before_it() {
        let marks = super::Marks::default();
        marks
            .lock()
            .unwrap()
            .extend([(100, 7), (110, 9), (120, 12)]);
        let m = super::MARK_MARGIN_SECS;
        assert_eq!(
            super::mark_before(&marks, 105),
            Some(7),
            "the first, when none is old enough"
        );
        assert_eq!(super::mark_before(&marks, 110 + m), Some(9));
        assert_eq!(super::mark_before(&marks, 119 + m), Some(9));
        assert_eq!(super::mark_before(&marks, 500), Some(12));
        assert_eq!(super::mark_before(&super::Marks::default(), 500), None);
    }

    use super::*;

    fn p(s: &str) -> PathBuf {
        PathBuf::from(s)
    }

    #[test]
    fn live_folders_narrow_the_watch_paths_without_a_change_log() {
        let rest = [p("/a"), p("/b"), p("/c/d")];
        assert_eq!(per_folder(&rest, &[]), (rest.to_vec(), Vec::new()));
        let live = [p("/a/x"), p("/a/x/y"), p("/a/z"), p("/c"), p("/elsewhere")];
        assert_eq!(
            per_folder(&rest, &live),
            (
                vec![p("/a/x"), p("/a/z"), p("/c/d")],
                vec![p("/a"), p("/b")]
            )
        );
    }

    #[test]
    fn a_batch_keeps_each_paths_last_change_around_renames() {
        let mut b = Batch::default();
        assert!(b.is_empty());
        b.push(IndexEvent::Created(p("/w/a")));
        b.push(IndexEvent::Modified(p("/w/a")));
        b.push(IndexEvent::Created(p("/w/tmp")));
        b.push(IndexEvent::Renamed {
            from: p("/w/tmp"),
            to: p("/w/b"),
        });
        b.push(IndexEvent::Modified(p("/w/b")));
        b.push(IndexEvent::Deleted(p("/w/a")));
        assert!(!b.is_empty());
        let got: Vec<String> = b.take().iter().map(|e| format!("{e:?}")).collect();
        assert_eq!(
            got,
            vec![
                format!("{:?}", IndexEvent::Created(p("/w/tmp"))),
                format!(
                    "{:?}",
                    IndexEvent::Renamed {
                        from: p("/w/tmp"),
                        to: p("/w/b")
                    }
                ),
                format!("{:?}", IndexEvent::Modified(p("/w/b"))),
                format!("{:?}", IndexEvent::Deleted(p("/w/a"))),
            ]
        );
        assert!(b.is_empty());
        assert!(b.take().is_empty());
    }

    #[test]
    fn archives_get_their_own_events() {
        let formats = vec!["zip".to_owned()];
        assert!(matches!(
            crate::watcher::with_formats(IndexEvent::Created(p("/w/a.ZIP")), &formats),
            IndexEvent::ArchiveModified(_)
        ));
        assert!(matches!(
            crate::watcher::with_formats(IndexEvent::Deleted(p("/w/a.zip")), &formats),
            IndexEvent::ArchiveDeleted(_)
        ));
        assert!(matches!(
            crate::watcher::with_formats(IndexEvent::Deleted(p("/w/a.txt")), &formats),
            IndexEvent::Deleted(_)
        ));
    }
}
