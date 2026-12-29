//! Background loops: the stored change-log position, catching up roots that
//! come back, and keeping the snapshot, counts and file lists fresh.

use super::*;

/// How often the stored change-log position advances. It lags by one to two
/// intervals (more if the daemon ran for less than that), so a restart may
/// replay changes that were already applied; replay is idempotent.
pub(super) const JOURNAL_POSITION_INTERVAL: Duration = Duration::from_secs(60);

/// How often to check whether a running crawl has finished, so the position
/// captured before it is stored soon after (a restart within the first minutes
/// would otherwise crawl again).
pub(super) const JOURNAL_CRAWL_POLL: Duration = Duration::from_secs(2);

/// Periodically stores each present root's position captured one interval
/// earlier. By then every event before it has passed the debouncer and been
/// applied, so the stored position is safe even after a crash. A root that
/// is offline keeps the position it had, so it can catch up when it returns.
///
/// Nothing is stored while a crawl runs: changes made before the crawl
/// started (while the daemon was stopped, say) are only in the index once it
/// finishes, so an interrupted crawl must leave the old position (or none)
/// for the next start. The pending positions are kept, not discarded: they
/// were captured before the crawl started, so once the crawl is done
/// everything before them has been crawled and everything after is in the
/// log.
pub(super) async fn keep_journal_position(
    store: Arc<FileStore>,
    cfg: Arc<RwLock<crate::config::Config>>,
    crawl_active: Arc<AtomicBool>,
    shutdown: CancellationToken,
) {
    let capture = |roots: Vec<PathBuf>| async move {
        tokio::task::spawn_blocking(move || {
            roots
                .into_iter()
                .filter_map(|r| {
                    let p = watcher::journal::current_position(std::slice::from_ref(&r))?;
                    Some((r.to_string_lossy().into_owned(), p))
                })
                .collect::<Vec<_>>()
        })
        .await
        .unwrap_or_default()
    };
    let mut pending = capture(cfg.read().await.watch_paths.clone()).await;
    loop {
        let wait = if crawl_active.load(Ordering::Acquire) {
            JOURNAL_CRAWL_POLL
        } else {
            JOURNAL_POSITION_INTERVAL
        };
        tokio::select! {
            _ = shutdown.cancelled() => return,
            _ = tokio::time::sleep(wait) => {}
        }
        if crawl_active.load(Ordering::Acquire) {
            continue;
        }
        for (root, p) in pending.drain(..) {
            if let Err(e) = watcher::journal::store_for(&store, &root, &p) {
                tracing::warn!("store change-log position of {root}: {e}");
            }
        }
        pending = capture(cfg.read().await.watch_paths.clone()).await;
    }
}

/// Those of `roots` to crawl because macOS now lets fsd into folders it was
/// kept out of: the change log says nothing of what was there all along.
/// Notes for the next start which ones it is still kept out of.
pub(super) async fn let_in_roots(c: &Crawler, roots: &[PathBuf]) -> Vec<PathBuf> {
    use crate::indexer::crawler::{let_in_since, note_left_out};
    let excl = match ExclusionEngine::shared(&*c.cfg.read().await) {
        Ok(e) => e,
        // `catch_up_roots` says so, and crawls.
        Err(_) => return Vec::new(),
    };
    let mut crawl = Vec::new();
    for root in roots {
        if let_in_since(&c.store, &excl, root) {
            tracing::info!(
                "{}: fsd has Full Disk Access now; crawling it for what was left out",
                root.display()
            );
            crawl.push(root.clone());
        } else {
            note_left_out(&c.store, &excl, root);
        }
    }
    crawl
}

/// Catches up `roots`, which exist, each from its own stored position:
/// replays what changed while it was not watched into `tx`, and returns
/// those that need a crawl instead (no position stored, a different volume,
/// or history that cannot be replayed).
pub(super) async fn catch_up_roots(
    c: &Crawler,
    roots: Vec<PathBuf>,
    tx: &mpsc::Sender<IndexEvent>,
) -> Vec<PathBuf> {
    use watcher::journal::CatchUp;
    if roots.is_empty() {
        return roots;
    }
    let (formats, exclusions) = {
        let cfg = c.cfg.read().await;
        (
            cfg.archive_index.formats.clone(),
            ExclusionEngine::for_config(&cfg),
        )
    };
    let excl = match exclusions {
        Ok(e) => e,
        Err(e) => {
            tracing::warn!("catch-up: exclusions: {e}; crawling instead");
            return roots;
        }
    };
    let store = Arc::clone(&c.store);
    let start = std::time::Instant::now();
    let plan = tokio::task::spawn_blocking(move || {
        let skip = crate::indexer::skip_of(Arc::new(excl));
        let (mut events, mut crawl) = (Vec::new(), Vec::new());
        for root in roots {
            let path = root.to_string_lossy().into_owned();
            let Some(now) = watcher::journal::current_position(std::slice::from_ref(&root)) else {
                tracing::info!(
                    "{path}: no change log here, so changes made while it was not \
                     watched are not picked up (use the Reindex API)"
                );
                continue;
            };
            let Some(stored) = watcher::journal::stored_for(&store, &path) else {
                tracing::info!("{path}: no change-log position stored; crawling it");
                crawl.push(root);
                continue;
            };
            match watcher::journal::catch_up(&stored, &now, &formats, &skip, &*store) {
                CatchUp::UpToDate => {}
                CatchUp::Events(found) => events.extend(found),
                CatchUp::FullCrawl(why) => {
                    tracing::info!("{path}: {why}; crawling it");
                    crawl.push(root);
                }
            }
        }
        (events, crawl)
    })
    .await;
    let (events, crawl) = match plan {
        Ok(plan) => plan,
        Err(e) => {
            tracing::warn!("catch-up failed: {e}");
            return Vec::new();
        }
    };
    if events.is_empty() {
        tracing::info!("catch-up: no changes while not watched");
    } else {
        tracing::info!(
            "catch-up: replaying {} changes made while not watched ({:.1}s)",
            events.len(),
            start.elapsed().as_secs_f64(),
        );
    }
    for ev in events {
        if tx.send(ev).await.is_err() {
            break;
        }
    }
    crawl
}

/// Changes that are saved at the next interval rather than waiting for
/// `QUIET_SAVE`.
const SAVE_AT_ONCE: u64 = 10_000;

/// The longest a few changes wait to be saved. The change-log position is
/// saved with the index, so a crash before it loses nothing: the next start
/// replays the log from there. Each save rewrites the whole index (18 MB for
/// a million entries) and copies it in memory first: a disk's settings and
/// databases change a few files all day, which saved it every 5 minutes.
const QUIET_SAVE: Duration = Duration::from_secs(3600);

/// Whether a save is due, `changes` entry changes and `since` the last one,
/// with saves every `interval`.
fn save_due(changes: u64, since: Duration, interval: Duration) -> bool {
    changes >= SAVE_AT_ONCE || (changes > 0 && since >= QUIET_SAVE.max(interval))
}

/// Saves the memory store periodically so a crash does not cost a full crawl:
/// at the interval after many changes, after `QUIET_SAVE` after a few.
///
/// Skipped during a crawl: a half-crawled index is not worth the work and
/// memory of a save, and the stored change-log position only
/// advances once the crawl is done (see [`keep_journal_position`]), so a
/// snapshot taken afterwards is the first one recovery can build on.
pub(super) async fn keep_snapshot_fresh(
    store: Arc<FileStore>,
    cfg: Arc<RwLock<crate::config::Config>>,
    crawl_active: Arc<AtomicBool>,
    shutdown: CancellationToken,
) {
    let mut last_save = std::time::Instant::now();
    loop {
        let (interval, data_dir) = {
            let c = cfg.read().await;
            (c.store.snapshot_interval_secs, c.data_dir.clone())
        };
        // At 0, keep polling so a changed interval takes effect.
        let wait = Duration::from_secs(if interval == 0 { 60 } else { interval });
        tokio::select! {
            _ = shutdown.cancelled() => return,
            _ = tokio::time::sleep(wait) => {}
        }
        if interval == 0 || crawl_active.load(Ordering::Acquire) {
            continue;
        }
        if !save_due(store.changes_since_save(), last_save.elapsed(), wait) {
            continue;
        }
        let store = Arc::clone(&store);
        // Removed entries go first, so the save has none to write either.
        let saved = tokio::task::spawn_blocking(move || {
            let start = std::time::Instant::now();
            let dropped = store.compact_if_worth();
            if dropped > 0 {
                tracing::info!(
                    "memory store: dropped {dropped} removed entries in {:.2}s",
                    start.elapsed().as_secs_f64()
                );
            }
            store.flush_if_changed(&data_dir)
        });
        match saved.await {
            Ok(Err(e)) => tracing::warn!("periodic store save: {e}"),
            Err(e) => tracing::warn!("periodic store save: {e}"),
            Ok(Ok(_)) => last_save = std::time::Instant::now(),
        }
    }
}

/// How often the tidy timer looks at `store.tidy_interval_hours` and when
/// the index was last tidied.
const TIDY_CHECK: Duration = Duration::from_secs(600);

/// Tidies the index every `store.tidy_interval_hours` (`indexer::tidy`);
/// off at 0. Read each time, so a changed setting needs no restart. The
/// first is due one check after start when none ran before.
pub(super) async fn keep_tidy(
    tidier: Arc<crate::indexer::tidy::Tidier>,
    cfg: Arc<RwLock<crate::config::Config>>,
    shutdown: CancellationToken,
) {
    loop {
        tokio::select! {
            _ = shutdown.cancelled() => return,
            _ = tokio::time::sleep(TIDY_CHECK) => {}
        }
        let hours = cfg.read().await.store.tidy_interval_hours;
        if hours == 0 || !tidier.due(hours) {
            continue;
        }
        // Busy (a crawl, or a tidy asked for): the next check tries again.
        if let Err(e) = tidier.run().await {
            tracing::debug!("timed tidy put off: {e}");
        }
    }
}

/// Logs the process's memory peak each time it has risen by `STEP`, with what
/// it holds now: the lines around it say what ran then. A peak of 1.4 GB,
/// over three times what the index needed, was seen only after the fact.
pub(super) async fn log_peak_memory(shutdown: CancellationToken) {
    const EVERY: Duration = Duration::from_secs(10);
    const STEP: u64 = 64 << 20;
    let mut logged = crate::process_memory::process_memory().1;
    loop {
        tokio::select! {
            _ = shutdown.cancelled() => return,
            _ = tokio::time::sleep(EVERY) => {}
        }
        let (now, peak) = crate::process_memory::process_memory();
        if peak >= logged + STEP {
            tracing::info!(
                "memory: peak rose to {} MB (from {} MB), {} MB now",
                peak >> 20,
                logged >> 20,
                now >> 20
            );
            logged = peak;
        }
    }
}

/// Loads `[file_lists]` and keeps them current, following config changes,
/// once the first crawl has finished.
/// Keeps the stats' file and folder counts true to the store: once at start,
/// then after watcher events. Counting is a pass over every entry, so it runs
/// at most every `EVERY` and not while a crawl keeps its own tally.
pub(super) async fn keep_counts(
    store: Arc<FileStore>,
    metrics: Arc<IndexMetrics>,
    crawl_active: Arc<AtomicBool>,
    shutdown: CancellationToken,
) {
    const EVERY: Duration = Duration::from_secs(10);
    let mut counted_at: Option<u64> = None;
    loop {
        let events = metrics.events_processed.load(Ordering::Relaxed);
        if counted_at != Some(events) && !crawl_active.load(Ordering::Acquire) {
            let (store, m) = (Arc::clone(&store), Arc::clone(&metrics));
            if tokio::task::spawn_blocking(move || m.recount(&store))
                .await
                .is_ok()
            {
                counted_at = Some(events);
            }
        }
        tokio::select! {
            _ = shutdown.cancelled() => break,
            _ = tokio::time::sleep(EVERY) => {}
        }
    }
}

pub(super) async fn keep_file_lists(
    store: Arc<FileStore>,
    metrics: Arc<IndexMetrics>,
    cfg: Arc<RwLock<crate::config::Config>>,
    crawl_active: Arc<AtomicBool>,
    shutdown: CancellationToken,
) {
    // Logged once per problem, not on every poll.
    let mut unreadable: std::collections::HashMap<PathBuf, String> = Default::default();
    loop {
        let (lists, roots, skip, data_dir, poll) = {
            let c = cfg.read().await;
            (
                c.file_lists.paths.clone(),
                c.watch_paths.clone(),
                crate::indexer::exclusions::SkipList::of(&c),
                c.data_dir.clone(),
                c.file_lists.poll_secs.max(1),
            )
        };
        let crawled = store.get_meta("last_crawl_time").ok().flatten().is_some();
        let ready = crawled && !crawl_active.load(Ordering::Acquire);
        if ready {
            let syncing = Arc::clone(&store);
            let configured = lists;
            let report = tokio::task::spawn_blocking(move || {
                crate::indexer::file_lists::sync(&syncing, &configured, &roots, &skip, &data_dir)
            })
            .await;
            match report {
                Ok(Ok(report)) => {
                    if !report.loaded.is_empty() || !report.dropped.is_empty() {
                        let (store, m) = (Arc::clone(&store), Arc::clone(&metrics));
                        let _ = tokio::task::spawn_blocking(move || m.recount(&store)).await;
                    }
                    for l in &report.loaded {
                        tracing::info!(
                            "file list {}: {} entries ({} removed, {} under watch paths and {} excluded left out)",
                            l.list.display(),
                            l.entries,
                            l.removed,
                            l.under_watch_paths,
                            l.excluded,
                        );
                        if l.skipped > 0 {
                            tracing::warn!(
                                "file list {}: skipped {} unreadable rows; first: {}",
                                l.list.display(),
                                l.skipped,
                                l.first_problem.as_deref().unwrap_or("?"),
                            );
                        }
                    }
                    for (list, removed) in &report.dropped {
                        tracing::info!(
                            "file list {} left the config: removed {removed} entries",
                            list.display()
                        );
                    }
                    let now_unreadable: std::collections::HashMap<_, _> =
                        report.unreadable.into_iter().collect();
                    for (list, why) in &now_unreadable {
                        if unreadable.get(list) != Some(why) {
                            tracing::warn!(
                                "file list {}: {why}; its entries are kept",
                                list.display()
                            );
                        }
                    }
                    unreadable = now_unreadable;
                }
                Ok(Err(e)) => tracing::warn!("file lists: {e}"),
                Err(e) => tracing::warn!("file lists: {e}"),
            }
        }
        let wait = if ready { poll } else { 2 };
        tokio::select! {
            _ = shutdown.cancelled() => return,
            _ = tokio::time::sleep(Duration::from_secs(wait)) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_few_changes_wait_and_many_are_saved_at_once() {
        let five = Duration::from_secs(300);
        assert!(!save_due(0, QUIET_SAVE * 2, five), "nothing changed");
        assert!(!save_due(12, five, five), "a few, recently saved");
        assert!(save_due(12, QUIET_SAVE, five), "a few, saved long ago");
        assert!(save_due(SAVE_AT_ONCE, five, five), "many");
        let day = Duration::from_secs(86_400);
        assert!(!save_due(12, QUIET_SAVE, day), "a longer interval is kept");
        assert!(save_due(12, day, day));
    }
}
