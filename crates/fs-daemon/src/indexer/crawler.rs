use std::path::{Path, PathBuf};
use std::sync::{Arc, atomic::Ordering, mpsc};

use tokio::sync::RwLock;
use tokio_util::sync::CancellationToken;

use crate::api::archive::ArchiveRegistry;
use crate::config::{Config, MftMode};
use crate::error::{AppError, Result};
use crate::store::{FileRecord, FileStore, tantivy_store::TantivyStore};

use super::archive::ArchiveCrawler;
use super::content::{ContentRules, content_limit};
use super::exclusions::ExclusionEngine;
use super::mft::MftCache;

mod crawl;
mod dzx_sidecars;
mod folder_check;
mod fsmeta;
mod keep;
mod metrics;
mod sweeps;
#[cfg(test)]
mod tests;

pub use folder_check::folder_differences;
pub use keep::read_missing_content;
pub use metrics::{IndexEvent, IndexMetrics, Notice, RootProgress, RootState, next_notice};

pub use sweeps::{mark_swept, sweep_owed, sweeps_owed};

use crawl::{SidecarConfig, crawl_archive_sync};
pub(crate) use fsmeta::is_hidden_name;
use fsmeta::{build_file_record, record_from_mft, unix_now};

// ---------------------------------------------------------------------------
// Per-entry work beyond the metadata row
// ---------------------------------------------------------------------------

struct SideWork {
    store: Arc<FileStore>,
    tantivy: Arc<TantivyStore>,
    metrics: Arc<IndexMetrics>,
    registry: Arc<ArchiveRegistry>,
    arc_cfg: crate::config::ArchiveIndexConfig,
    /// `arc_cfg` for archives whose entries' content isn't read.
    arc_off: crate::config::ArchiveIndexConfig,
    content: ContentRules,
    zidx_dir: Option<PathBuf>,
    dzx_dir: Option<PathBuf>,
    dzx_min_entry_bytes: u64,
    dzx_max_concurrent_builds: usize,
    /// `(watch_root, generation)` during a full crawl, so archive entries
    /// survive its stale-row sweep; `None` for watcher events.
    tag: Option<(String, i64)>,
}

#[derive(Clone)]
struct Stores {
    store: Arc<FileStore>,
    tantivy: Arc<TantivyStore>,
    metrics: Arc<IndexMetrics>,
    registry: Arc<ArchiveRegistry>,
}

impl SideWork {
    /// For the files at and under `under`.
    fn new(cfg: &Config, under: &Path, stores: &Stores, tag: Option<(String, i64)>) -> Self {
        let service = &cfg.archive_service;
        let sidecar_dir = |dir: &Option<PathBuf>, default: &str| {
            service
                .enabled
                .then(|| dir.clone().unwrap_or_else(|| cfg.data_dir.join(default)))
        };
        Self {
            store: Arc::clone(&stores.store),
            tantivy: Arc::clone(&stores.tantivy),
            metrics: Arc::clone(&stores.metrics),
            registry: Arc::clone(&stores.registry),
            arc_cfg: cfg.archive_index.clone(),
            arc_off: crate::config::ArchiveIndexConfig {
                inner_extension_limits: Default::default(),
                ..cfg.archive_index.clone()
            },
            content: ContentRules::new(cfg, under),
            zidx_dir: sidecar_dir(&service.zidx_dir, "zidx"),
            dzx_dir: sidecar_dir(&service.dzx_dir, "dzx"),
            dzx_min_entry_bytes: service.dzx_min_entry_bytes,
            dzx_max_concurrent_builds: service.dzx_max_concurrent_builds,
            tag,
        }
    }

    fn is_archive(&self, path: &Path) -> bool {
        self.arc_cfg.enabled
            && path.extension().and_then(|e| e.to_str()).is_some_and(|e| {
                self.arc_cfg
                    .formats
                    .iter()
                    .any(|f| f.eq_ignore_ascii_case(e))
            })
    }

    fn wanted(&self, path: &Path, is_dir: bool) -> bool {
        !is_dir && (self.is_archive(path) || self.limit(path).is_some())
    }

    /// How much of `path`'s content is read, if any.
    fn limit(&self, path: &Path) -> Option<u64> {
        content_limit(path, self.content.at(path)?)
    }

    fn run(&self, record: &FileRecord) {
        if record.is_dir {
            return;
        }
        let path = Path::new(&record.path);
        if let Some(max_bytes) = self.limit(path)
            && let Some(text) = super::content::read_content(path, max_bytes)
        {
            let mut r = record.clone();
            r.content_indexed = true;
            if self.tantivy.upsert(&r, Some(&text)).is_ok() {
                self.metrics.content_indexed.fetch_add(1, Ordering::Relaxed);
            }
        }

        // Archive indexing has its own BEGIN/COMMIT.
        if self.is_archive(path) {
            let off = Default::default();
            let crawler = match self.content.at(path) {
                Some(limits) => ArchiveCrawler::new(&self.arc_cfg, limits),
                None => ArchiveCrawler::new(&self.arc_off, &off),
            };
            if let Err(e) = crawl_archive_sync(
                path,
                &crawler,
                self.store.as_ref(),
                &self.tantivy,
                &self.metrics,
                SidecarConfig {
                    zidx_dir: self.zidx_dir.as_deref(),
                    registry: Some(&self.registry),
                    dzx: self
                        .dzx_dir
                        .as_deref()
                        .map(|d| (d, self.dzx_min_entry_bytes, self.dzx_max_concurrent_builds)),
                },
                self.tag
                    .as_ref()
                    .map(|(root, generation)| (root.as_str(), *generation)),
            ) {
                tracing::warn!("archive crawl error for {}: {e}", path.display());
            }
        }
    }
}

/// With `use_mft = "auto"`, a root whose last crawl found at least this many
/// entries reads the file table even if it is not a whole volume. On the
/// 2-core CI runner the table cost 9-10 s for all of C: whatever the root,
/// and the walk managed 2,200-10,000 entries a second, so the break-even
/// lies between about 22,000 and 100,000 entries; this leaves a margin.
/// Measured on one machine with a warm cache: revisit with cold numbers.
const MFT_AUTO_MIN_ENTRIES: u64 = 200_000;

fn entries_key(root: &str) -> String {
    format!("root_entries:{root}")
}

/// Clears what the crawl recorded about `root`, a watch path that left.
pub fn forget_root_meta(store: &FileStore, root: &str) {
    let _ = store.set_meta(&entries_key(root), "0");
}

/// Entries the last full crawl found under `root`; 0 if never crawled.
pub(crate) fn last_entries(store: &FileStore, root: &str) -> u64 {
    store
        .get_meta(&entries_key(root))
        .ok()
        .flatten()
        .and_then(|v| v.parse().ok())
        .unwrap_or(0)
}

/// Bounds the files waiting for content or archive work, so a walk that
/// outruns the workers waits for them instead of queueing the whole tree.
const SIDE_QUEUE: usize = 1024;

/// Reads content and indexes archives for the files the walk hands over, on
/// `content_threads` threads apart from the walkers, so the walk is not held
/// up by file reads. After a cancel the queue is drained without work.
fn spawn_side_workers(
    threads: usize,
    side_work: &Arc<SideWork>,
    rx: mpsc::Receiver<FileRecord>,
    shutdown: &CancellationToken,
) -> Vec<std::thread::JoinHandle<()>> {
    let rx = Arc::new(std::sync::Mutex::new(rx));
    (0..threads.max(1))
        .map(|_| {
            let rx = Arc::clone(&rx);
            let side_work = Arc::clone(side_work);
            let shutdown = shutdown.clone();
            std::thread::spawn(move || {
                loop {
                    let next = match rx.lock() {
                        Ok(rx) => rx.recv(),
                        Err(_) => return,
                    };
                    let Ok(record) = next else { return };
                    if !shutdown.is_cancelled() {
                        side_work.run(&record);
                    }
                }
            })
        })
        .collect()
}

/// Returns false, having sent nothing, if the file table cannot be used.
///
/// Rows go out in walk order because the memory store shares a parent's path
/// only with entries added after it. They go out as the walk reaches them:
/// collecting them first held every row of a whole volume at once (840-880
/// MB peak over 1.4M entries against about 230 MB for Everything).
#[allow(clippy::too_many_arguments)]
fn crawl_from_mft(
    root: &Path,
    cache: &mut MftCache,
    store: &FileStore,
    excl: &ExclusionEngine,
    tx: &mpsc::SyncSender<(FileRecord, String)>,
    root_str: &str,
    side_work: &SideWork,
    side_tx: &mpsc::SyncSender<FileRecord>,
) -> bool {
    let started = std::time::Instant::now();
    // The crawl indexes the root itself, so an indexed root has been crawled.
    let first = store.get_by_path(root_str).ok().flatten().is_none();
    // A rescan, of a root already searchable, yields to the computer's own
    // work; a first crawl doesn't, as nothing can be found until it ends.
    let _priority = (!first).then(super::priority::Background::begin);
    let index = match cache.for_root(root, !first) {
        Ok(index) => index,
        Err(e) => {
            tracing::warn!("file table unavailable, walking {}: {e}", root.display());
            return false;
        }
    };
    // Only a root's first crawl adds its entries; later ones mostly update
    // entries in place, and reserving for them would double the store.
    if first && let Ok((entries, name_bytes)) = index.count_under(root) {
        // A tail is the name and the separator before it.
        store.reserve(entries, name_bytes + entries);
    }
    let read = started.elapsed();
    let now = unix_now();
    let mut sent = 0u64;
    let walking = std::time::Instant::now();
    let walked = index.walk(root, |path, file| {
        let is_hidden = is_hidden_name(path);
        if excl.should_exclude(path, is_hidden) {
            return false;
        }
        let row = record_from_mft(path, file, is_hidden, now);
        let side = side_work.wanted(path, row.is_dir).then(|| row.clone());
        let _ = tx.send((row, root_str.to_owned()));
        if let Some(side) = side {
            let _ = side_tx.send(side);
        }
        sent += 1;
        true
    });
    if let Err(e) = walked {
        tracing::warn!("file table unusable, walking {}: {e}", root.display());
        return false;
    }
    // The two parts' times, to tell the disk (reading the table) from the work on each entry
    // (the walk, which also waits while the store's writer is behind).
    tracing::info!(
        "file table: {sent} entries under {} (table {:.1} s, walk {:.1} s)",
        root.display(),
        read.as_secs_f64(),
        walking.elapsed().as_secs_f64()
    );
    true
}

// ---------------------------------------------------------------------------
// full_crawl
// ---------------------------------------------------------------------------

pub async fn full_crawl(
    config: Arc<RwLock<Config>>,
    store: Arc<FileStore>,
    tantivy: Arc<TantivyStore>,
    metrics: Arc<IndexMetrics>,
    registry: Arc<ArchiveRegistry>,
    shutdown: CancellationToken,
) -> Result<()> {
    crawl_roots(
        config,
        Scope::default(),
        store,
        tantivy,
        metrics,
        registry,
        shutdown,
    )
    .await
}

const CREATED_DATES: &str = "created_dates";

/// Whether the index was made when Mac and Linux crawls took the time a
/// file's details last changed for the date it was created. Only a crawl of
/// everything puts that right, as nothing else reads unchanged files again.
pub fn has_wrong_created_dates(store: &FileStore) -> bool {
    cfg!(unix)
        && matches!(store.get_meta("last_crawl_time"), Ok(Some(_)))
        && matches!(store.get_meta(CREATED_DATES), Ok(None))
}

/// The folder a walk couldn't open though it is there.
fn unreadable(e: &ignore::Error) -> Option<PathBuf> {
    use std::io::ErrorKind::{NotADirectory, NotFound};
    match e {
        ignore::Error::WithDepth { err, .. } => unreadable(err),
        ignore::Error::WithPath { path, err } => err
            .io_error()
            .is_some_and(|e| !matches!(e.kind(), NotFound | NotADirectory))
            .then(|| path.clone()),
        _ => None,
    }
}

fn left_out_key(root: &Path) -> String {
    format!("left_out:{}", root.to_string_lossy())
}

/// Keeps with the index whether macOS keeps fsd out of some of the watch path
/// `root`: once it is let in, only a crawl finds what is there.
pub fn note_left_out(store: &FileStore, excl: &ExclusionEngine, root: &Path) {
    let now = if excl.keeps_out_of(root) { "1" } else { "0" };
    let key = left_out_key(root);
    let had = store.get_meta(&key).ok().flatten();
    if had.as_deref().unwrap_or("0") != now
        && let Err(e) = store.set_meta(&key, now)
    {
        tracing::warn!("{key}: {e}");
    }
}

/// Whether `root` has folders fsd was kept out of and now isn't.
pub fn let_in_since(store: &FileStore, excl: &ExclusionEngine, root: &Path) -> bool {
    !excl.keeps_out_of(root)
        && matches!(store.get_meta(&left_out_key(root)), Ok(Some(v)) if v == "1")
}

/// What a crawl covers.
#[derive(Debug, Clone, Default)]
pub struct Scope {
    /// The roots to crawl; every watch path when `None`.
    pub roots: Option<Vec<PathBuf>>,
    /// Folders under them whose entries are known current: former watch
    /// paths an added root took in, watched until now. Their rows are tagged
    /// as crawled instead of walked again.
    pub keep: Vec<PathBuf>,
}

/// Crawls the roots of `scope`: a watch path added while the daemon runs is
/// crawled alone. Each root's stale rows go with its own crawl, so the other
/// roots' rows are left as they are.
pub async fn crawl_roots(
    config: Arc<RwLock<Config>>,
    scope: Scope,
    store: Arc<FileStore>,
    tantivy: Arc<TantivyStore>,
    metrics: Arc<IndexMetrics>,
    registry: Arc<ArchiveRegistry>,
    shutdown: CancellationToken,
) -> Result<()> {
    let cfg = config.read().await.clone();

    let exclusions = Arc::new(ExclusionEngine::for_config(&cfg)?);
    let Scope { roots, keep } = scope;
    let whole = roots.is_none();
    let watch_paths = roots.unwrap_or_else(|| cfg.watch_paths.clone());
    let keep = Arc::new(keep);
    for root in &watch_paths {
        metrics.set_root(&root.to_string_lossy(), RootState::Pending, None);
    }

    // One generation per full crawl. Each upserted row is marked with the
    // watch_root it was found under and this generation. After each root
    // finishes, rows with an older generation are stale and deleted in SQL -
    // no full path list is materialised in Rust memory.
    let generation = store.begin_crawl_generation()?;
    // Counted up from zero while the crawl runs, as its progress. A crawl of
    // some roots counts on from what the others hold.
    if whole {
        metrics.total_files.store(0, Ordering::Relaxed);
        metrics.total_dirs.store(0, Ordering::Relaxed);
    }

    let stores = Stores {
        store: Arc::clone(&store),
        tantivy: Arc::clone(&tantivy),
        metrics: Arc::clone(&metrics),
        registry: Arc::clone(&registry),
    };
    let store_w = Arc::clone(&store);
    let metrics_w = Arc::clone(&metrics);
    let excl_w = Arc::clone(&exclusions);
    let shutdown_w = shutdown.clone();
    let cfg_w = cfg.clone();
    let book = crate::disk_book::book(&cfg.data_dir);

    let use_mft = cfg.indexer.use_mft;
    let crawl_threads = cfg.indexer.crawl_threads;
    let content_threads = cfg.indexer.content_threads;
    let disks_at_once = cfg.indexer.disks_at_once;

    tokio::task::spawn_blocking(move || -> Result<()> {
        let groups = if disks_at_once {
            super::disks::by_disk(&watch_paths)
        } else {
            vec![(0..watch_paths.len()).collect()]
        };
        let crawl_group = |group: &[usize]| -> Result<()> {
            let mut mft_cache = MftCache::default();
            for (at, &i) in group.iter().enumerate() {
                let watch_path = &watch_paths[i];
                if shutdown_w.is_cancelled() {
                    break;
                }

                let watch_root = watch_path.to_string_lossy().into_owned();
                // Walked, a missing root would read as empty and its sweep would
                // remove every entry it had; so would another disk mounted in
                // the place of the one indexed there.
                if !book.here(watch_path) {
                    tracing::warn!("{watch_root} is offline; not crawled, its entries stay");
                    metrics_w.set_root(&watch_root, RootState::Offline, None);
                    continue;
                }
                if excl_w.keeps_out(watch_path) {
                    note_left_out(&store_w, &excl_w, watch_path);
                    tracing::warn!(
                        "{watch_root} needs Full Disk Access; not crawled, its entries stay"
                    );
                    let held = last_entries(&store_w, &watch_root);
                    metrics_w.set_root(&watch_root, RootState::Ready, Some(held));
                    continue;
                }
                let root_count = metrics_w.set_root(&watch_root, RootState::Crawling, None);

                let closed = Arc::new(std::sync::Mutex::new(Vec::new()));
                let skip = super::skip_of(Arc::clone(&excl_w));
                let walker = super::walk_builder(watch_path)
                    .filter_entry(move |e| !skip(e.path(), is_hidden_name(e.path())))
                    .threads(crawl_threads)
                    .build_parallel();
                let side_work = Arc::new(SideWork::new(
                    &cfg_w,
                    watch_path,
                    &stores,
                    Some((watch_root.clone(), generation)),
                ));
                if side_work.content.on_network() && !cfg_w.content.extension_limits.is_empty() {
                    tracing::info!(
                        "no content indexed under {}: network mount",
                        watch_path.display()
                    );
                }
                let excl = Arc::clone(&excl_w);
                let root_str = watch_root.clone();

                // Dedicated writer thread batches upserts in groups of 500
                // inside a single BEGIN/COMMIT, reducing write transactions to ⌈N/500⌉.
                // Metrics are incremented here (not in the walker) so that
                // `total_files` reflects rows actually written to the store - tests
                // and the REST /stats endpoint use it as a crawl-completion signal.
                // Benchmarked (scripts/bench.sh) against a 615k-file / 88k-dir tree:
                // 500 -> ~40s, 4000 -> ~21s, 10000 -> ~18s, 25000+ -> ~16s (plateau,
                // walker/stat-syscall-bound). 10000 captures most of the win while
                // keeping the per-crash replay window (unwritten buffered rows) small.
                const BATCH_SIZE: usize = 10000;
                // Room for several batches: with a channel smaller than one batch
                // the walkers stalled for every commit and the writer then waited
                // for them to refill it (crawl 52-57 s -> 42-45 s on 2.4M files).
                let (tx, rx) = mpsc::sync_channel::<(FileRecord, String)>(4 * BATCH_SIZE);
                let writer_thread = {
                    let store_b = Arc::clone(&store_w);
                    let metrics_b = Arc::clone(&metrics_w);
                    std::thread::spawn(move || {
                        let mut buf: Vec<(FileRecord, String)> = Vec::with_capacity(BATCH_SIZE);
                        let mut entries: u64 = 0;
                        let mut busy = std::time::Duration::ZERO;
                        // One add per counter per batch, not per row.
                        let mut write = |buf: &mut Vec<(FileRecord, String)>| {
                            let t = std::time::Instant::now();
                            if let Err(e) = store_b.batch_upsert_crawl(buf, generation) {
                                tracing::warn!("batch_upsert_crawl error: {e}");
                            } else {
                                let dirs = buf.iter().filter(|(r, _)| r.is_dir).count() as u64;
                                let all = buf.len() as u64;
                                metrics_b.total_dirs.fetch_add(dirs, Ordering::Relaxed);
                                metrics_b
                                    .total_files
                                    .fetch_add(all - dirs, Ordering::Relaxed);
                                root_count.fetch_add(all, Ordering::Relaxed);
                            }
                            buf.clear();
                            busy += t.elapsed();
                        };
                        for item in rx {
                            entries += 1;
                            buf.push(item);
                            if buf.len() >= BATCH_SIZE {
                                write(&mut buf);
                            }
                        }
                        if !buf.is_empty() {
                            write(&mut buf);
                        }
                        drop(write);
                        tracing::info!(
                            "crawl writer: {entries} entries stored in {:.1} s",
                            busy.as_secs_f64()
                        );
                        entries
                    })
                };

                let (side_tx, side_rx) = mpsc::sync_channel::<FileRecord>(SIDE_QUEUE);
                let side_workers =
                    spawn_side_workers(content_threads, &side_work, side_rx, &shutdown_w);

                let previous = last_entries(&store_w, &watch_root);
                let try_mft = match use_mft {
                    MftMode::On => true,
                    MftMode::Off => false,
                    MftMode::Auto => {
                        super::mft::is_volume_root(watch_path)
                            || mft_cache.has_drive_of(watch_path)
                            || previous >= MFT_AUTO_MIN_ENTRIES
                    }
                };
                let from_mft = try_mft
                    && crawl_from_mft(
                        watch_path,
                        &mut mft_cache,
                        &store_w,
                        &excl,
                        &tx,
                        &root_str,
                        &side_work,
                        &side_tx,
                    );
                if try_mft {
                    let later: Vec<PathBuf> = group[at + 1..]
                        .iter()
                        .map(|&j| watch_paths[j].clone())
                        .collect();
                    mft_cache.release_unless_needed(watch_path, &later);
                }
                let kept: Arc<Vec<PathBuf>> = Arc::new(
                    keep.iter()
                        .filter(|k| k.starts_with(watch_path))
                        .cloned()
                        .collect(),
                );
                if !from_mft {
                    walker.run(|| {
                        let tx_w = tx.clone();
                        let side_tx = side_tx.clone();
                        let excl = Arc::clone(&excl);
                        let side_work = Arc::clone(&side_work);
                        let root_str = root_str.clone();
                        let kept = Arc::clone(&kept);
                        let closed = Arc::clone(&closed);
                        let stop = shutdown_w.clone();

                        Box::new(move |result| {
                            if stop.is_cancelled() {
                                return ignore::WalkState::Quit;
                            }
                            let entry = match result {
                                Ok(e) => e,
                                Err(e) => {
                                    tracing::warn!("walk error: {e}");
                                    if let Some(dir) = unreadable(&e)
                                        && let Ok(mut list) = closed.lock()
                                    {
                                        list.push(dir);
                                    }
                                    return ignore::WalkState::Continue;
                                }
                            };

                            let path = entry.path();
                            let Ok(meta) = entry.metadata() else {
                                return ignore::WalkState::Continue;
                            };

                            let is_hidden = is_hidden_name(path);
                            // The walk's filter isn't asked about the root.
                            if entry.depth() == 0 && excl.should_exclude(path, is_hidden) {
                                return if meta.is_dir() {
                                    ignore::WalkState::Skip
                                } else {
                                    ignore::WalkState::Continue
                                };
                            }

                            let record = build_file_record(path, &meta, is_hidden, unix_now());
                            let side = side_work
                                .wanted(path, meta.is_dir())
                                .then(|| record.clone());
                            let _ = tx_w.send((record, root_str.clone()));
                            if let Some(side) = side {
                                let _ = side_tx.send(side);
                            }
                            if meta.is_dir() && kept.iter().any(|k| k == path) {
                                return ignore::WalkState::Skip;
                            }
                            ignore::WalkState::Continue
                        })
                    });
                }

                // Archive entries carry this generation too, so the workers finish
                // before the stale rows go.
                drop(side_tx);
                for worker in side_workers {
                    let _ = worker.join();
                }

                // Closing tx signals the writer thread that no more records are coming.
                // Join before removing stale rows so all crawl_generation marks are committed.
                drop(tx);
                let mut entries = writer_thread.join().ok();
                // A walk cut short saw only part of the root: sweeping after it
                // would remove the rest. The next crawl finishes the job.
                if shutdown_w.is_cancelled() {
                    tracing::info!("{watch_root}: crawl stopped for shutdown; its entries stay");
                    break;
                }
                for k in kept.iter() {
                    match store_w.retag_under(&k.to_string_lossy(), generation) {
                        Ok(n) => {
                            tracing::info!("{}: {n} entries kept, not walked", k.display());
                            entries = entries.map(|e| e + n as u64);
                        }
                        Err(e) => tracing::warn!("keeping {}: {e}", k.display()),
                    }
                }
                // What was indexed while fsd was let in stays: it isn't known
                // to be gone.
                let mut unread = excl_w.kept_out_in(watch_path);
                if let Ok(mut closed) = closed.lock() {
                    unread.append(&mut closed);
                }
                // Looked at now rather than as the crawl began: one may have
                // been unplugged meanwhile.
                unread.extend(
                    crate::disks_kept::unplugged(&cfg_w)
                        .disks()
                        .iter()
                        .filter(|d| d.starts_with(watch_path))
                        .cloned(),
                );
                for k in unread {
                    if kept.iter().any(|o| k.starts_with(o)) {
                        continue;
                    }
                    match store_w.retag_under(&k.to_string_lossy(), generation) {
                        Ok(0) => {}
                        Ok(n) => {
                            tracing::info!("{}: {n} entries kept, not read", k.display());
                            entries = entries.map(|e| e + n as u64);
                        }
                        Err(e) => tracing::warn!("keeping {}: {e}", k.display()),
                    }
                }
                if let Some(entries) = entries {
                    let _ = store_w.set_meta(&entries_key(&watch_root), &entries.to_string());
                }

                // Remove stale rows for this watch root in SQL - no Rust Vec of paths.
                let removed = store_w.remove_stale_for_root(&watch_root, generation)?;
                if removed > 0 {
                    tracing::info!("reconcile: removed {removed} stale entries under {watch_root}");
                }
                if !shutdown_w.is_cancelled() {
                    note_left_out(&store_w, &excl_w, watch_path);
                    metrics_w.set_root(&watch_root, RootState::Ready, entries);
                }
            }
            Ok(())
        };
        if groups.len() <= 1 {
            return groups.first().map_or(Ok(()), |g| crawl_group(g));
        }
        // Each disk on a thread of its own. Every one finishes, so no root is
        // left half crawled; the first error is the one returned.
        std::thread::scope(|s| {
            let running: Vec<_> = groups.iter().map(|g| s.spawn(|| crawl_group(g))).collect();
            let mut first = Ok(());
            for r in running {
                let done = r
                    .join()
                    .unwrap_or_else(|_| Err(AppError::Index("a crawl thread panicked".into())));
                if first.is_ok() {
                    first = done;
                }
            }
            first
        })
    })
    .await
    .map_err(|e| AppError::Index(e.to_string()))??;

    // Not a finished crawl: without `last_crawl_time` the next start crawls
    // again. The daemon commits and saves on its way out.
    if shutdown.is_cancelled() {
        return Ok(());
    }

    // Blocking: the commit drains Tantivy's indexing queue and fsyncs, and
    // total_files counts every row.
    let now = unix_now();
    tokio::task::spawn_blocking(move || {
        if let Err(e) = tantivy.commit() {
            tracing::error!("final tantivy commit: {e}");
        }
        if let Err(e) = tantivy.reload_reader() {
            tracing::error!("tantivy reload: {e}");
        }
        let first = matches!(store.get_meta("last_crawl_time"), Ok(None));
        if whole || first {
            let _ = store.set_meta(CREATED_DATES, "1");
        }
        let _ = store.set_meta("last_crawl_time", &now.to_string());
        let total = store.total_files().unwrap_or(0);
        let _ = store.set_meta("total_files", &total.to_string());
        // The walk's tally counts entries it saw, not what the index holds
        // after stale rows went.
        metrics.recount(&store);
        // Last, so a client that waits for it reads the final counts.
        metrics.last_crawl_secs.store(now as u64, Ordering::Relaxed);
    })
    .await
    .map_err(|e| AppError::Index(e.to_string()))?;

    Ok(())
}

// ---------------------------------------------------------------------------
// process_event - incremental update from watcher
// ---------------------------------------------------------------------------

/// Removes `path` and, for a folder, everything indexed under it: a folder
/// moved out of the tree is reported alone, and its contents went with it.
pub(crate) fn remove_path(store: &FileStore, tantivy: &TantivyStore, path: &str) {
    let dir = match store.remove_tree(path) {
        Ok(Some((_, dir))) => dir,
        Ok(None) => false,
        Err(e) => {
            tracing::warn!("remove {path}: {e}");
            return;
        }
    };
    // A folder's documents go in one query, not one delete per path.
    let forgotten = if dir {
        tantivy.remove_under(path)
    } else {
        tantivy.remove(path)
    };
    if let Err(e) = forgotten {
        tracing::warn!("tantivy remove: {e}");
    }
}

fn log_if_slow(start: std::time::Instant, what: &str, path: &str) {
    let took = start.elapsed();
    if took > SLOW {
        tracing::info!("{what} {path} in {:.1}s", took.as_secs_f64());
    }
}

fn parent_indexed(cfg: &Config, store: &FileStore, batch: &FileBatch, path: &Path) -> bool {
    let Some(parent) = path.parent() else {
        return false;
    };
    if cfg.watch_paths.iter().any(|root| root == parent) {
        return true;
    }
    let parent = parent.to_string_lossy();
    batch.has(&parent) || indexed_dir(store, &parent)
}

/// Removes the entries `excl` skips, and what is under them, from both
/// stores; returns how many paths it removed, folders counted once. A
/// crawl leaves skipped paths out, but entries indexed before a pattern was
/// added would otherwise stay until the next full crawl: their changes are
/// dropped as skipped too.
pub fn sweep_skipped(
    excl: &ExclusionEngine,
    store: &FileStore,
    tantivy: &TantivyStore,
) -> Result<usize> {
    let top = store.topmost_where(&|p, hidden, _| excl.skips_spelled(p, hidden))?;
    if top.is_empty() {
        return Ok(0);
    }
    // A ZIP's entries are rows of their own, outside its folder's subtree.
    if store.total_archive_entries()? > 0 {
        let gone: std::collections::HashSet<&Path> = top.iter().map(Path::new).collect();
        for zip in store.list_archive_paths()? {
            if Path::new(&zip).ancestors().any(|a| gone.contains(a)) {
                remove_archive(store, tantivy, &zip);
            }
        }
    }
    for p in &top {
        remove_path(store, tantivy, p);
    }
    Ok(top.len())
}

/// What `before` left out and `now` lets in, among what is in the indexed
/// folders and the watch paths `roots`: each a file, or a folder to walk.
/// A folder left out was never indexed, so only the folders indexed are
/// listed, not walked: names alone, no file read or looked at.
pub fn newly_allowed(
    before: &ExclusionEngine,
    now: &ExclusionEngine,
    store: &FileStore,
    roots: &[PathBuf],
) -> Result<Vec<PathBuf>> {
    use rayon::prelude::*;
    let mut dirs: Vec<PathBuf> = store
        .paths_where(&|_, _, dir| dir)?
        .into_iter()
        .map(PathBuf::from)
        .collect();
    dirs.extend(roots.iter().cloned());
    dirs.retain(|d| !now.keeps_out(d));
    dirs.sort_unstable();
    dirs.dedup();
    let mut found: Vec<PathBuf> = dirs
        .par_iter()
        .flat_map_iter(|dir| {
            std::fs::read_dir(dir)
                .into_iter()
                .flatten()
                .filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|p| {
                    let hidden = is_hidden_name(p);
                    before.skips(p, hidden) && !now.should_exclude(p, hidden)
                })
                .collect::<Vec<_>>()
        })
        .collect();
    found.sort_unstable();
    Ok(found)
}

/// Whether `path` is indexed as a folder: one row lookup, where asking for
/// the subtree of every deleted or renamed file cost a query each.
fn indexed_dir(store: &FileStore, path: &str) -> bool {
    matches!(store.get_by_path(path), Ok(Some(r)) if r.is_dir)
}

/// Created, modified and deleted events, applied in order: plain files are
/// collected per path, last event winning, and written in one transaction;
/// a folder's subtree work flushes them first so it sees them in order.
fn apply_file_events(events: Vec<IndexEvent>, cfg: &Config, stores: &Stores) -> Spent {
    let mut batch = FileBatch::default();
    let count = events.len();
    let waited = crate::store::memory_store::lock_wait();
    for event in events {
        let (path, deleted) = match event {
            IndexEvent::Created(p) | IndexEvent::Modified(p) => (p, false),
            IndexEvent::Deleted(p) => (p, true),
            _ => continue,
        };
        let path_str = path.to_string_lossy().into_owned();
        let stat = std::time::Instant::now();
        let meta = if deleted {
            None
        } else {
            batch.spent.stats += 1;
            match std::fs::metadata(&path) {
                Ok(meta) => Some(meta),
                // FSEvents reports an unpaired rename's old side, or a
                // deletion, as a modification of a path that is gone.
                Err(_) if std::fs::symlink_metadata(&path).is_err() => None,
                Err(_) => continue,
            }
        };
        batch.spent.stat += stat.elapsed();
        let Some(meta) = meta else {
            let lookup = std::time::Instant::now();
            let was_dir = indexed_dir(&stores.store, &path_str);
            batch.spent.lookup += lookup.elapsed();
            if was_dir {
                batch.flush(cfg, stores);
                let start = std::time::Instant::now();
                remove_path(&stores.store, &stores.tantivy, &path_str);
                log_if_slow(start, "removed folder", &path_str);
                batch.spent.folders_removed += 1;
                batch.spent.remove += start.elapsed();
            } else {
                batch.remove(path_str);
            }
            continue;
        };
        let record = build_file_record(&path, &meta, is_hidden_name(&path), unix_now());
        // A folder moved in, or renamed without a pairing the debouncer saw,
        // is reported alone; its contents arrive with no events. Its parent
        // is indexed; a path that names an indexed folder another way (an
        // alias) has an unindexed parent too, and must not be walked again.
        let lookup = std::time::Instant::now();
        let unseen = meta.is_dir()
            && !batch.has(&record.path)
            && matches!(stores.store.get_by_path(&record.path), Ok(None))
            && parent_indexed(cfg, &stores.store, &batch, &path);
        batch.spent.lookup += lookup.elapsed();
        if unseen {
            match ExclusionEngine::shared(cfg) {
                Ok(excl) => {
                    let start = std::time::Instant::now();
                    for child in records_under(&path, &excl) {
                        batch.upsert(child);
                        batch.spent.walked += 1;
                        // A folder of a whole volume (a disk image, macOS's
                        // update volume) held at once was 600 MB.
                        if batch.changes.len() >= WALK_CHUNK {
                            batch.flush(cfg, stores);
                        }
                    }
                    log_if_slow(start, "walked unseen folder", &record.path);
                    batch.spent.walk += start.elapsed();
                }
                Err(e) => tracing::warn!("exclusions: {e}"),
            }
        }
        if let Some(parent) = path.parent() {
            batch.parents.insert(parent.to_string_lossy().into_owned());
        }
        batch.upsert(record);
    }
    batch.flush(cfg, stores);
    batch.sweep(cfg, stores);
    stores
        .metrics
        .events_processed
        .fetch_add(count as u64, Ordering::Relaxed);
    batch.spent.lock_wait = crate::store::memory_store::lock_wait() - waited;
    batch.spent
}

/// Where an event batch's time went, logged when the batch is slow.
#[derive(Default)]
struct Spent {
    /// Reading the changed paths' metadata, and how many.
    stat: std::time::Duration,
    stats: usize,
    /// Asking the index whether a path is there, or a folder.
    lookup: std::time::Duration,
    /// Walking folders that arrived with no events of their contents, and
    /// the entries found.
    walk: std::time::Duration,
    walked: usize,
    /// Removing deleted folders with what was under them, and how many.
    remove: std::time::Duration,
    folders_removed: usize,
    /// Writing the changed rows, and how many.
    store: std::time::Duration,
    rows: usize,
    /// Content and archive work for changed files.
    side: std::time::Duration,
    /// Checking each touched folder's indexed children on disk: folders,
    /// children missing from its listing and so checked one by one, and
    /// gone ones removed.
    sweep: std::time::Duration,
    swept: usize,
    checked: usize,
    gone: usize,
    /// Of all the above, the time spent waiting for the store's lock.
    lock_wait: std::time::Duration,
    /// Events that aren't plain creations, changes or deletions (renames,
    /// archives), applied one by one, and how many.
    other: std::time::Duration,
    others: usize,
    /// Dropping excluded paths.
    exclude: std::time::Duration,
}

impl Spent {
    fn add(&mut self, o: Spent) {
        self.stat += o.stat;
        self.stats += o.stats;
        self.lookup += o.lookup;
        self.walk += o.walk;
        self.walked += o.walked;
        self.remove += o.remove;
        self.folders_removed += o.folders_removed;
        self.store += o.store;
        self.rows += o.rows;
        self.side += o.side;
        self.sweep += o.sweep;
        self.swept += o.swept;
        self.checked += o.checked;
        self.gone += o.gone;
        self.lock_wait += o.lock_wait;
        self.other += o.other;
        self.others += o.others;
        self.exclude += o.exclude;
    }
}

impl std::fmt::Display for Spent {
    /// The parts that took any time: `stat 0.2s (25), sweep 3.1s (4 folders,
    /// 3 not listed, 0 gone), …`.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let parts = [
            ("stat", self.stat, format!("{}", self.stats)),
            ("lookup", self.lookup, String::new()),
            ("walk", self.walk, format!("{} found", self.walked)),
            (
                "remove folders",
                self.remove,
                format!("{}", self.folders_removed),
            ),
            ("store", self.store, format!("{} rows", self.rows)),
            ("side work", self.side, String::new()),
            (
                "sweep",
                self.sweep,
                format!(
                    "{} folders, {} not listed, {} gone",
                    self.swept, self.checked, self.gone
                ),
            ),
            ("other events", self.other, format!("{}", self.others)),
            ("exclusions", self.exclude, String::new()),
            (
                "of which waiting for the store",
                self.lock_wait,
                String::new(),
            ),
        ];
        let mut first = true;
        for (name, took, detail) in parts {
            if took < std::time::Duration::from_millis(10) {
                continue;
            }
            if !first {
                f.write_str(", ")?;
            }
            first = false;
            write!(f, "{name} {:.2}s", took.as_secs_f64())?;
            if !detail.is_empty() {
                write!(f, " ({detail})")?;
            }
        }
        if first {
            f.write_str("nothing measured")?;
        }
        Ok(())
    }
}

#[derive(Default)]
struct FileBatch {
    /// The latest change per path: an upsert, or `None` for a removal.
    changes: std::collections::HashMap<String, Option<FileRecord>>,
    parents: std::collections::BTreeSet<String>,
    spent: Spent,
}

impl FileBatch {
    fn upsert(&mut self, record: FileRecord) {
        self.changes.insert(record.path.clone(), Some(record));
    }

    fn remove(&mut self, path: String) {
        self.changes.insert(path, None);
    }

    fn has(&self, path: &str) -> bool {
        matches!(self.changes.get(path), Some(Some(_)))
    }

    fn flush(&mut self, cfg: &Config, stores: &Stores) {
        let mut upserts = Vec::new();
        let mut removes = Vec::new();
        for (path, change) in self.changes.drain() {
            match change {
                Some(record) => upserts.push(record),
                None => removes.push(path),
            }
        }
        let start = std::time::Instant::now();
        self.spent.rows += upserts.len() + removes.len();
        let applied = stores.store.apply_changes(&upserts, &removes);
        for path in removes.iter().filter(|_| applied.is_ok()) {
            if let Err(e) = stores.tantivy.remove(path) {
                tracing::warn!("tantivy remove: {e}");
            }
        }
        self.spent.store += start.elapsed();
        if let Err(e) = applied {
            tracing::warn!("watcher batch of {}: {e}", upserts.len() + removes.len());
            return;
        }
        let start = std::time::Instant::now();
        // One for each watch path: it holds the mounts inside it.
        let mut side: std::collections::HashMap<PathBuf, SideWork> =
            std::collections::HashMap::new();
        for record in upserts.iter().filter(|r| !r.is_dir) {
            let path = Path::new(&record.path);
            let root = cfg
                .watch_paths
                .iter()
                .filter(|root| path.starts_with(root))
                .max_by_key(|root| root.as_os_str().len())
                .cloned()
                .unwrap_or_else(|| path.parent().unwrap_or(path).to_path_buf());
            side.entry(root)
                .or_insert_with_key(|root| SideWork::new(cfg, root, stores, None))
                .run(record);
        }
        self.spent.side += start.elapsed();
    }

    /// Checks the touched folders due for it (`sweeps`).
    fn sweep(&mut self, cfg: &Config, stores: &Stores) {
        let start = std::time::Instant::now();
        let due = sweeps::due(std::mem::take(&mut self.parents));
        let did = sweeps::sweep(&due, cfg, &stores.store, &stores.tantivy, false);
        self.spent.swept += did.folders;
        self.spent.checked += did.checked;
        self.spent.gone += did.gone;
        self.spent.sweep += start.elapsed();
    }
}

/// Watcher events in order, `event_batch_size` at most: runs of created,
/// modified and deleted events are applied together, the rest one by one
/// where they fall. One caller at a time keeps each path's events in order.
pub async fn process_events(
    events: Vec<IndexEvent>,
    config: Arc<RwLock<Config>>,
    store: Arc<FileStore>,
    tantivy: Arc<TantivyStore>,
    metrics: Arc<IndexMetrics>,
    registry: Arc<ArchiveRegistry>,
) {
    let text = Arc::clone(&tantivy);
    let _applying = text.applying.read().await;
    let cfg = Arc::new(config.read().await.clone());
    let stores = Stores {
        store,
        tantivy,
        metrics,
        registry,
    };
    let start = std::time::Instant::now();
    let received = events.len();
    let mut spent = Spent::default();
    let events = match ExclusionEngine::shared(&cfg) {
        Ok(excl) => without_unplugged(
            without_excluded(events, &excl, &cfg.watch_paths),
            &crate::disks_kept::unplugged(&cfg),
        ),
        Err(e) => {
            // Unfiltered, fsd's own writes would come back as events. Crawls
            // refuse such a list too; `config::validate` keeps it out.
            tracing::warn!("exclusions: {e}; {received} changes dropped");
            Vec::new()
        }
    };
    spent.exclude = start.elapsed();
    let kept = events.len();
    if kept > 0 {
        let metrics = Arc::clone(&stores.metrics);
        let store = Arc::clone(&stores.store);
        let seen = events.clone();
        let indexed =
            move |p: &Path| matches!(store.get_by_path(&p.to_string_lossy()), Ok(Some(_)));
        // Awaited, so that batches are kept in the order they were applied.
        if let Err(e) =
            tokio::task::spawn_blocking(move || metrics.record_changes(&seen, indexed)).await
        {
            tracing::warn!("keeping changes: {e}");
        }
    }
    let applied = stores.metrics.has_subscribers().then(|| Notice::Applied {
        events: kept as u32,
        folders: event_folders(&events),
    });
    let mut run = Vec::new();
    for event in events {
        if matches!(
            event,
            IndexEvent::Created(_) | IndexEvent::Modified(_) | IndexEvent::Deleted(_)
        ) {
            run.push(event);
            continue;
        }
        spent.add(flush_run(&mut run, &cfg, &stores).await);
        let one = std::time::Instant::now();
        process_event(
            event,
            Arc::clone(&config),
            Arc::clone(&stores.store),
            Arc::clone(&stores.tantivy),
            Arc::clone(&stores.metrics),
            Arc::clone(&stores.registry),
        )
        .await;
        spent.other += one.elapsed();
        spent.others += 1;
    }
    spent.add(flush_run(&mut run, &cfg, &stores).await);
    if let Some(notice) = applied.filter(|_| kept > 0) {
        stores.metrics.notify(notice);
    }
    let took = start.elapsed();
    if took > SLOW {
        tracing::info!(
            "slow event batch: {kept} of {received} events applied in {:.1}s: {spent}",
            took.as_secs_f64()
        );
    }
}

/// The distinct folders `events` happened in, at most `NOTICE_FOLDERS`.
fn event_folders(events: &[IndexEvent]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for e in events {
        let paths: [Option<&Path>; 2] = match e {
            IndexEvent::Renamed { from, to } => [Some(from), Some(to)],
            IndexEvent::Created(p)
            | IndexEvent::Modified(p)
            | IndexEvent::Deleted(p)
            | IndexEvent::ArchiveModified(p)
            | IndexEvent::ArchiveDeleted(p) => [Some(p), None],
        };
        for folder in paths.into_iter().flatten().filter_map(Path::parent) {
            let folder = folder.to_string_lossy();
            if !out.iter().any(|f| *f == folder) {
                if out.len() == fs_protocol::ipc_protocol::NOTICE_FOLDERS {
                    return out;
                }
                out.push(folder.into_owned());
            }
        }
    }
    out
}

/// An event batch or folder operation slower than this is logged, so a
/// stall in the single event consumer can be traced to its cause.
const SLOW: std::time::Duration = std::time::Duration::from_secs(1);

/// Drops events for paths the crawl excludes, as the crawl does. Without
/// this, a data folder inside a watched tree (`C:\` as a root) fed its own
/// database and index writes back in as events, each causing more writes.
/// A rename across the boundary becomes the side that stays visible.
///
/// The folders above a path, up to its watch path, count too: a crawl doesn't
/// go into one it skips, and `**/cache` or a hidden folder names the folder
/// alone, not what is in it.
///
/// Paths outside every watch path are dropped the same way: a watcher that
/// is stopping, after its path was removed, may still deliver some, and they
/// would put back entries just forgotten.
///
/// So are events naming a watch path itself: one that vanishes is offline,
/// and its entries stay (`daemon::watch_paths`). The watcher reports a
/// renamed-away root as its deletion.
fn without_excluded(
    events: Vec<IndexEvent>,
    excl: &ExclusionEngine,
    roots: &[PathBuf],
) -> Vec<IndexEvent> {
    let reached_from = |p: &Path, root: &Path| {
        p != root
            && p.starts_with(root)
            && p.ancestors()
                .take_while(|a| *a != root)
                .all(|a| !excl.should_exclude(a, is_hidden_name(a)))
    };
    let out = |p: &Path| !roots.iter().any(|r| reached_from(p, r));
    events
        .into_iter()
        .filter_map(|event| match event {
            IndexEvent::Renamed { from, to } => match (out(&from), out(&to)) {
                (false, false) => Some(IndexEvent::Renamed { from, to }),
                (false, true) => Some(IndexEvent::Deleted(from)),
                (true, false) => Some(IndexEvent::Created(to)),
                (true, true) => None,
            },
            IndexEvent::Created(ref p)
            | IndexEvent::Modified(ref p)
            | IndexEvent::Deleted(ref p)
            | IndexEvent::ArchiveModified(ref p)
            | IndexEvent::ArchiveDeleted(ref p) => (!out(p)).then_some(event),
        })
        .collect()
}

/// Drops what is reported of external disks that are unplugged and keep their
/// entries: ejecting one arrives as the deletion of its folder.
fn without_unplugged(
    events: Vec<IndexEvent>,
    unplugged: &crate::disks_kept::Unplugged,
) -> Vec<IndexEvent> {
    if unplugged.disks().is_empty() {
        return events;
    }
    events
        .into_iter()
        .filter_map(|event| match event {
            IndexEvent::Renamed { from, to } => {
                match (unplugged.touches(&from), unplugged.holds(&to)) {
                    (false, false) => Some(IndexEvent::Renamed { from, to }),
                    (true, false) => Some(IndexEvent::Created(to)),
                    (false, true) => Some(IndexEvent::Deleted(from)),
                    (true, true) => None,
                }
            }
            // FSEvents may report a deletion as a modification.
            IndexEvent::Deleted(ref p) => (!unplugged.touches(p)).then_some(event),
            IndexEvent::Created(ref p) | IndexEvent::Modified(ref p) => {
                let gone = unplugged.touches(p) && std::fs::symlink_metadata(p).is_err();
                (!gone && !unplugged.holds(p)).then_some(event)
            }
            IndexEvent::ArchiveModified(ref p) | IndexEvent::ArchiveDeleted(ref p) => {
                (!unplugged.holds(p)).then_some(event)
            }
        })
        .collect()
}

async fn flush_run(run: &mut Vec<IndexEvent>, cfg: &Arc<Config>, stores: &Stores) -> Spent {
    if run.is_empty() {
        return Spent::default();
    }
    let events = std::mem::take(run);
    let (cfg, stores) = (Arc::clone(cfg), stores.clone());
    tokio::task::spawn_blocking(move || apply_file_events(events, &cfg, &stores))
        .await
        .unwrap_or_default()
}

/// Removes an archive's row and its entries, from both stores.
pub(crate) fn remove_archive(store: &FileStore, tantivy: &TantivyStore, path: &str) {
    let inner = store.paths_in_archive(path).unwrap_or_default();
    for p in inner
        .iter()
        .map(String::as_str)
        .chain(std::iter::once(path))
    {
        if let Err(e) = tantivy.remove(p) {
            tracing::warn!("tantivy remove: {e}");
        }
    }
    if let Err(e) = store.remove_archive_entries(path) {
        tracing::warn!("remove entries of {path}: {e}");
    }
    if let Err(e) = store.remove_file(path) {
        tracing::warn!("remove {path}: {e}");
    }
}

/// How many walked entries are held before they're stored: a folder of a
/// whole volume shouldn't be held whole.
#[cfg(not(test))]
const WALK_CHUNK: usize = 10_000;
#[cfg(test)]
const WALK_CHUNK: usize = 3;

/// Everything under `dir`, as the crawl would record it, as it's walked.
fn records_under(dir: &Path, excl: &Arc<ExclusionEngine>) -> impl Iterator<Item = FileRecord> {
    super::PrunedWalk::new(dir, super::skip_of(Arc::clone(excl)))
        .map(|(path, meta)| build_file_record(&path, &meta, is_hidden_name(&path), unix_now()))
}

pub async fn process_event(
    event: IndexEvent,
    config: Arc<RwLock<Config>>,
    store: Arc<FileStore>,
    tantivy: Arc<TantivyStore>,
    metrics: Arc<IndexMetrics>,
    registry: Arc<ArchiveRegistry>,
) {
    let cfg = config.read().await.clone();

    match event {
        event @ (IndexEvent::Created(_) | IndexEvent::Modified(_) | IndexEvent::Deleted(_)) => {
            let stores = Stores {
                store,
                tantivy,
                metrics,
                registry,
            };
            tokio::task::spawn_blocking(move || apply_file_events(vec![event], &cfg, &stores))
                .await
                .ok();
        }

        IndexEvent::Renamed { from, to } => {
            let stores = Stores {
                store: Arc::clone(&store),
                tantivy: Arc::clone(&tantivy),
                metrics: Arc::clone(&metrics),
                registry: Arc::clone(&registry),
            };
            let side_work = SideWork::new(&cfg, &to, &stores, None);
            let excl = ExclusionEngine::shared(&cfg);
            tokio::task::spawn_blocking(move || {
                let from_str = from.to_string_lossy().into_owned();
                // Full-text documents are keyed by path, so everything under
                // the old name goes, archive entries included.
                let old = if indexed_dir(&store, &from_str) {
                    store.paths_under(&from_str).unwrap_or_default()
                } else {
                    Vec::new()
                };
                for path in old.iter().chain(std::iter::once(&from_str)) {
                    let _ = tantivy.remove(path);
                }
                let _ = store.remove_archive_entries(&from_str);
                let _ = store.remove_file(&from_str);
                let _ = store.remove_directory(&from_str);
                registry.unregister(&from);

                let Ok(meta) = std::fs::metadata(&to) else {
                    return;
                };
                let top = build_file_record(&to, &meta, is_hidden_name(&to), unix_now());
                // A directory rename is one event: nothing is reported for
                // its contents, which now live under the new name.
                let under: Box<dyn Iterator<Item = FileRecord>> = match &excl {
                    Ok(excl) if meta.is_dir() => Box::new(records_under(&to, excl)),
                    Ok(_) => Box::new(std::iter::empty()),
                    Err(e) => {
                        tracing::warn!("rename: exclusions: {e}");
                        Box::new(std::iter::empty())
                    }
                };
                let mut moved = std::iter::once(top).chain(under).peekable();
                while moved.peek().is_some() {
                    let chunk: Vec<FileRecord> = moved.by_ref().take(WALK_CHUNK).collect();
                    if let Err(e) = store.upsert_files(&chunk) {
                        tracing::warn!("rename upsert under {}: {e}", to.display());
                        return;
                    }
                    for record in &chunk {
                        side_work.run(record);
                    }
                }
            })
            .await
            .ok();
            metrics.events_processed.fetch_add(1, Ordering::Relaxed);
        }

        IndexEvent::ArchiveModified(path) => {
            let stores = Stores {
                store: Arc::clone(&store),
                tantivy: Arc::clone(&tantivy),
                metrics: Arc::clone(&metrics),
                registry: Arc::clone(&registry),
            };
            let side_work = SideWork::new(&cfg, &path, &stores, None);
            // Not awaited: a large archive takes a while, and the next event
            // need not wait for it.
            tokio::task::spawn_blocking(move || {
                let Ok(meta) = std::fs::metadata(&path) else {
                    // FSEvents can report a deletion as a modification.
                    let path_str = path.to_string_lossy();
                    remove_archive(&side_work.store, &side_work.tantivy, &path_str);
                    side_work.registry.unregister(&path);
                    return;
                };
                let record = build_file_record(&path, &meta, is_hidden_name(&path), unix_now());
                if let Err(e) = side_work.store.upsert_file(&record) {
                    tracing::warn!("ArchiveModified upsert: {e}");
                    return;
                }
                side_work.run(&record);
                // Deleted while this ran: the delete's cleanup may have come
                // before these rows, so they go now.
                if !path.exists() {
                    remove_archive(&side_work.store, &side_work.tantivy, &record.path);
                }
            });
            metrics.events_processed.fetch_add(1, Ordering::Relaxed);
        }

        IndexEvent::ArchiveDeleted(path) => {
            registry.unregister(&path);
            let path_str = path.to_string_lossy().into_owned();
            tokio::task::spawn_blocking(move || remove_archive(&store, &tantivy, &path_str))
                .await
                .ok();
            metrics.events_processed.fetch_add(1, Ordering::Relaxed);
        }
    }
}
