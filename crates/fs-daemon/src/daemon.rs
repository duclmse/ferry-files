//! Daemon lifecycle - startup, API server orchestration, graceful shutdown.

use std::path::PathBuf;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;

use tokio::sync::{RwLock, mpsc, watch};
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;
use tracing_subscriber::{EnvFilter, fmt, layer::SubscriberExt, util::SubscriberInitExt};

use crate::api::archive::ArchiveRegistry;
#[cfg(feature = "grpc")]
use crate::api::grpc::FileSearchService;
#[cfg(feature = "http")]
use crate::api::rest::AppState;
use crate::config;
use crate::error::AppError;
use crate::indexer::crawler::{IndexEvent, IndexMetrics, Scope, crawl_roots, process_events};
use crate::indexer::exclusions::ExclusionEngine;
#[cfg(feature = "http")]
use crate::scheduler::{ArchiveSemaphores, ClientRateLimiter, SchedulerMetrics};
use crate::store::{FileStore, tantivy_store::TantivyStore};
use crate::watcher;
use crate::zidx::zidx_path_for;

mod content;
mod crawler;
mod disks;
mod polls;
#[cfg(any(feature = "http", feature = "grpc", feature = "ipc"))]
mod servers;
mod skip_list;
mod upkeep;
mod watch_paths;

use crawler::*;
use disks::*;
use polls::*;
use skip_list::*;
use upkeep::*;
use watch_paths::*;

// ---------------------------------------------------------------------------
// Windows single-instance guard via named mutex
// ---------------------------------------------------------------------------

/// The Windows instance mutex for `data_dir`. One daemon per data folder,
/// as the PID file gives on Unix: what must not be shared is the index and
/// its Tantivy writer. A single machine-wide name refused a daemon for any
/// other folder, and a test daemon still shutting down blocked the next one.
/// Lowercased because Windows paths ignore case.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn instance_mutex_name(data_dir: &std::path::Path) -> String {
    let dir = data_dir
        .canonicalize()
        .unwrap_or_else(|_| data_dir.to_path_buf());
    let key = dir.to_string_lossy().to_lowercase();
    let hash = blake3::hash(key.as_bytes()).to_hex();
    format!("Global\\fs_daemon_{}", &hash[..16])
}

#[cfg(windows)]
mod win_guard {
    use super::AppError;
    use windows::Win32::Foundation::{
        CloseHandle, E_ACCESSDENIED, ERROR_ALREADY_EXISTS, GetLastError, HANDLE,
    };
    use windows::Win32::System::Threading::CreateMutexW;
    use windows::core::PCWSTR;

    pub struct InstanceGuard(HANDLE);

    // SAFETY: the guard only closes its handle, which any thread may do; it
    // is held across awaits on the daemon's multi-threaded runtime.
    unsafe impl Send for InstanceGuard {}

    impl Drop for InstanceGuard {
        fn drop(&mut self) {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }

    pub fn acquire(data_dir: &std::path::Path) -> Result<InstanceGuard, AppError> {
        let name: Vec<u16> = super::instance_mutex_name(data_dir)
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        unsafe {
            let running =
                || AppError::Config(format!("fsd is already running for {}", data_dir.display()));
            // Denied: another account's fsd holds it, as Ferry's service (SYSTEM) does for a
            // user's fsd started on the service's config.
            let handle = CreateMutexW(None, true, PCWSTR(name.as_ptr())).map_err(|e| {
                if e.code() == E_ACCESSDENIED {
                    AppError::Config(format!(
                        "fsd is already running for {}, as another account (a service?)",
                        data_dir.display()
                    ))
                } else {
                    AppError::Config(format!("CreateMutexW: {e}"))
                }
            })?;
            // A valid handle with ERROR_ALREADY_EXISTS means another instance owns the mutex.
            if GetLastError() == ERROR_ALREADY_EXISTS {
                let _ = CloseHandle(handle);
                return Err(running());
            }
            Ok(InstanceGuard(handle))
        }
    }
}

// Maximum concurrent filesystem-event processing tasks.
// Beyond this, new events wait for a running task to finish rather than
// spawning unboundedly. Keeps memory and store-lock contention bounded
// under inotify/FSEvents bursts (e.g. large `git checkout`).

// How long shutdown waits for a running crawl to wind down. The walk quits at
// once; a file-table read (`indexer.use_mft`) runs to its end.
const CRAWL_STOP: Duration = Duration::from_secs(20);

// Longer than the time an extension process is given to stop.
const EXTENSION_DRAIN: Duration = Duration::from_secs(35);

// ---------------------------------------------------------------------------
// Public entry point
// ---------------------------------------------------------------------------

pub async fn run(config_path: PathBuf, opts: RunOptions) -> Result<(), AppError> {
    run_with_options(config_path, CancellationToken::new(), opts).await
}

/// How the daemon was started, beyond what the config says.
#[derive(Debug, Clone, Copy, Default)]
pub struct RunOptions {
    /// Started by the system's service manager for every user of the
    /// computer, rather than for the user who runs it.
    pub system_service: bool,
}

/// Like [`run`] but accepts an external shutdown token so tests (and
/// embedders) can cancel the daemon programmatically.
pub async fn run_with_shutdown(
    config_path: PathBuf,
    shutdown: CancellationToken,
) -> Result<(), AppError> {
    run_with_options(config_path, shutdown, RunOptions::default()).await
}

/// A server the config turns on but this build of fsd left out.
#[cfg(not(all(feature = "http", feature = "grpc", feature = "ipc")))]
fn not_built(name: &str, feature: &str, enabled: bool, _opts: RunOptions) {
    if enabled {
        tracing::warn!(
            "{name} is enabled in the config, but this fsd was built without the `{feature}` feature"
        );
    }
}

pub async fn run_with_options(
    config_path: PathBuf,
    shutdown: CancellationToken,
    opts: RunOptions,
) -> Result<(), AppError> {
    #[cfg_attr(not(feature = "ipc"), allow(unused_variables))]
    let started_secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    // ── 1. Load & validate config ──────────────────────────────────────────
    let cfg = config::load(&config_path)?;
    let errors = config::validate(&cfg);
    if !errors.is_empty() {
        for e in &errors {
            eprintln!("Config error: {e}");
        }
        return Err(AppError::Config("invalid configuration".into()));
    }

    std::fs::create_dir_all(&cfg.data_dir).map_err(AppError::Io)?;
    std::fs::create_dir_all(&cfg.log_dir).map_err(AppError::Io)?;

    // ── 2. Logging ─────────────────────────────────────────────────────────
    let file_appender = tracing_appender::rolling::Builder::new()
        .rotation(tracing_appender::rolling::Rotation::DAILY)
        .filename_suffix("fs.log")
        .build(&cfg.log_dir)
        .map_err(|e| AppError::Io(std::io::Error::other(e)))?;
    let (non_blocking, _guard) = tracing_appender::non_blocking(file_appender);
    // Ignore error when already initialised (happens in integration tests that
    // run multiple daemon instances within the same process).
    let _ = tracing_subscriber::registry()
        .with(EnvFilter::from_default_env().add_directive(tracing::Level::INFO.into()))
        .with(fmt::layer().with_writer(std::io::stderr))
        .with(fmt::layer().with_writer(non_blocking).with_ansi(false))
        .try_init();

    tracing::info!("fsd {} starting", crate::VERSION);

    let loaded_extensions = crate::extensions::load(&config_path)?;
    for problem in &loaded_extensions.problems {
        tracing::error!("extensions: {problem}");
    }
    #[cfg_attr(not(feature = "ipc"), allow(unused_variables))]
    let extension_problems = loaded_extensions.problems.clone();
    let extensions = Arc::new(loaded_extensions.extensions);

    // ── 3. Instance guard: lock file (Unix) / named mutex (Windows) ────────
    #[cfg(unix)]
    let _instance_guard = crate::stop::acquire(&cfg.data_dir)?;
    #[cfg(windows)]
    let _instance_guard = win_guard::acquire(&cfg.data_dir)?;
    #[cfg(windows)]
    if let Err(e) = crate::stop::listen(&cfg.data_dir, shutdown.clone()) {
        tracing::warn!("`fsd stop` will not reach this daemon: {e}");
    }

    // ── 4-5. Stores ────────────────────────────────────────────────────────
    let store = Arc::new(FileStore::from_config(&cfg)?);
    {
        let store = Arc::clone(&store);
        tokio::task::spawn_blocking(move || store.warm_search());
    }
    let t_tantivy = std::time::Instant::now();
    let tantivy = Arc::new(TantivyStore::new(&cfg.data_dir.join("tantivy"))?);
    tracing::info!(
        "full-text index opened in {:.1}s",
        t_tantivy.elapsed().as_secs_f64()
    );
    let metrics = IndexMetrics::new();
    // A warm start does not crawl, so the time comes from the last one.
    if let Some(t) = store
        .get_meta("last_crawl_time")
        .ok()
        .flatten()
        .and_then(|v| v.parse::<u64>().ok())
    {
        metrics.last_crawl_secs.store(t, Ordering::Relaxed);
    }

    // ── 5b. Archive registry ───────────────────────────────────────────────
    let archive_registry: Arc<ArchiveRegistry> = {
        if cfg.archive_service.enabled {
            let zidx_dir = cfg
                .archive_service
                .zidx_dir
                .clone()
                .unwrap_or_else(|| cfg.data_dir.join("zidx"));
            std::fs::create_dir_all(&zidx_dir).map_err(AppError::Io)?;
            let cache_size = cfg.archive_service.index_cache_size;
            let dzx_dir = cfg
                .archive_service
                .dzx_dir
                .clone()
                .unwrap_or_else(|| cfg.data_dir.join("dzx"));
            let reg =
                Arc::new(ArchiveRegistry::new(zidx_dir.clone(), cache_size).with_dzx_dir(dzx_dir));
            // Warm the registry from existing .zidx files without a full re-crawl.
            if let Ok(zip_paths) = store.list_archive_paths() {
                for zip_str in zip_paths {
                    let zip_path = std::path::PathBuf::from(&zip_str);
                    let zidx_path = zidx_path_for(&zidx_dir, &zip_path);
                    if zidx_path.exists() {
                        reg.register(zip_path);
                    }
                }
            }
            reg
        } else {
            Arc::new(ArchiveRegistry::disabled())
        }
    };

    // ── 6. Shared config ───────────────────────────────────────────────────
    crate::indexer::exclusions::log_own_dirs_under(&cfg);
    // Read once: the APIs change it (`config_edit`), nothing follows the file.
    let shared_cfg = Arc::new(RwLock::new(cfg));
    let watch_list = crate::watch_list::WatchList::with_editor(
        Arc::clone(&shared_cfg),
        crate::config_edit::ConfigEditor::new(Arc::clone(&shared_cfg), Arc::clone(&extensions)),
    );

    // ── 7. Crawl-in-progress guard ─────────────────────────────────────────
    // Prevents two concurrent full crawls (initial + API-triggered reindex)
    // from fighting over the store's write lock.
    let crawl_active = Arc::new(AtomicBool::new(false));

    // ── 8. Reindex watch channel ───────────────────────────────────────────
    let (reindex_tx, mut reindex_rx) = watch::channel(false);

    // ── 10. Shutdown signal → cancel token ────────────────────────────────
    {
        let shutdown_c = shutdown.clone();
        tokio::spawn(async move {
            wait_for_shutdown_signal().await;
            shutdown_c.cancel();
        });
    }

    // ── 10b. Extensions ─────────────────────────────────────────────────────
    let mut extension_tasks = JoinSet::new();
    for ext in extensions.iter() {
        let name = ext.name().to_owned();
        let run = ext.run(shutdown.clone());
        tracing::info!("starting extension {name}");
        // An extension failing must not take file search down with it.
        extension_tasks.spawn(async move {
            if let Err(e) = run.await {
                tracing::error!("extension {name} stopped: {e:#}");
            }
        });
    }

    // ── 11. Tantivy commit loop ────────────────────────────────────────────
    {
        let tantivy_c = Arc::clone(&tantivy);
        let shutdown_c = shutdown.clone();
        let cfg_c = Arc::clone(&shared_cfg);
        tokio::spawn(async move {
            loop {
                let interval_secs = cfg_c.read().await.indexer.commit_interval_secs;
                tokio::select! {
                    _ = shutdown_c.cancelled() => break,
                    _ = tokio::time::sleep(Duration::from_secs(interval_secs)) => {
                        // A commit waits for every queued document to be
                        // indexed and then fsyncs; on a runtime worker that
                        // stalled every request (seconds on a 2-core host
                        // after a crawl queued thousands of documents).
                        // The reader reloads only on request, so searches
                        // see the commit only after the reload.
                        let t = Arc::clone(&tantivy_c);
                        match tokio::task::spawn_blocking(move || t.commit_if_changed()).await {
                            Ok(Ok(_)) => {}
                            Ok(Err(e)) => tracing::warn!("tantivy commit error: {e}"),
                            Err(e) => tracing::warn!("tantivy commit panicked: {e}"),
                        }
                    }
                }
            }
        });
    }

    // ── 11b. Periodic memory-store snapshot ────────────────────────────────
    tokio::spawn(keep_snapshot_fresh(
        Arc::clone(&store),
        Arc::clone(&shared_cfg),
        Arc::clone(&crawl_active),
        shutdown.clone(),
    ));

    // ── 11c. Everything file lists ─────────────────────────────────────────
    tokio::spawn(keep_file_lists(
        Arc::clone(&store),
        Arc::clone(&metrics),
        Arc::clone(&shared_cfg),
        Arc::clone(&crawl_active),
        shutdown.clone(),
    ));

    // ── 11d. File and folder counts for stats ──────────────────────────────
    tokio::spawn(keep_counts(
        Arc::clone(&store),
        Arc::clone(&metrics),
        Arc::clone(&crawl_active),
        shutdown.clone(),
    ));

    // ── 11d'. A rising memory peak, logged with when it happened ───────────
    tokio::spawn(log_peak_memory(shutdown.clone()));

    // ── 11e. Tidying the index, when asked and on a timer ─────────────────
    let tidier = crate::indexer::tidy::Tidier::new(
        Arc::clone(&shared_cfg),
        Arc::clone(&store),
        Arc::clone(&tantivy),
        Arc::clone(&metrics),
        Arc::clone(&crawl_active),
    );
    tokio::spawn(keep_tidy(
        Arc::clone(&tidier),
        Arc::clone(&shared_cfg),
        shutdown.clone(),
    ));

    // ── 11f. The code index of the folders in `[code]` ─────────────────────
    // On a thread of its own, so reading a slow disk holds nothing else up.
    let code = crate::code_index::CodeIndex::start(Arc::clone(&shared_cfg), Default::default());

    // ── 13. Filesystem watcher → IndexEvent channel ────────────────────────
    let (ev_tx, mut ev_rx) = mpsc::channel::<IndexEvent>(1024);
    let catchup_tx = ev_tx.clone();
    #[cfg(feature = "ipc")]
    let checks_tx = ev_tx.clone();
    let crawler = Crawler {
        active: Arc::clone(&crawl_active),
        store: Arc::clone(&store),
        tantivy: Arc::clone(&tantivy),
        metrics: Arc::clone(&metrics),
        registry: Arc::clone(&archive_registry),
        cfg: Arc::clone(&shared_cfg),
    };
    tokio::spawn(follow_skip_list(
        crawler.clone(),
        ev_tx.clone(),
        shutdown.clone(),
    ));
    tokio::spawn(follow_disks(
        Arc::clone(&watch_list),
        Arc::clone(&shared_cfg),
        ev_tx.clone(),
        shutdown.clone(),
    ));
    tokio::spawn(follow_watch_paths(
        crawler.clone(),
        Arc::clone(&watch_list),
        ev_tx,
        reindex_tx.clone(),
        shutdown.clone(),
    ));

    // ── 14. IPC server ─────────────────────────────────────────────────────
    // Each API server starts as the config says and follows its changes. A
    // server that can't listen is logged, and fsd runs on without it until a
    // change.
    #[cfg(not(feature = "ipc"))]
    not_built("IPC", "ipc", shared_cfg.read().await.api.ipc_enabled, opts);
    #[cfg(feature = "ipc")]
    {
        let about = Arc::new(crate::api::ipc_server::About {
            config_path: std::path::absolute(&config_path).unwrap_or_else(|_| config_path.clone()),
            started_secs,
            extension_problems: extension_problems.clone(),
        });
        let ipc = servers::Switch::new(
            servers::Ipc(crate::api::ipc_server::IpcShared {
                cfg: Arc::clone(&shared_cfg),
                code: Arc::clone(&code),
                store: Arc::clone(&store),
                tantivy: Arc::clone(&tantivy),
                metrics: Arc::clone(&metrics),
                reindex_tx: reindex_tx.clone(),
                events: checks_tx,
                extensions: Arc::clone(&extensions),
                watch_list: Arc::clone(&watch_list),
                tidier: Arc::clone(&tidier),
                shared: opts.system_service,
                about,
            }),
            shutdown.clone(),
        );
        let _ = ipc.apply(&shared_cfg.read().await.api).await;
        watch_list.config().follow(ipc.follower());
    }

    // ── 15. REST server ────────────────────────────────────────────────────
    #[cfg(not(feature = "http"))]
    not_built(
        "REST",
        "http",
        shared_cfg.read().await.api.rest_enabled,
        opts,
    );
    #[cfg(feature = "http")]
    {
        let (sched_max_per_archive, rate_per_client, burst_per_client) = {
            let cfg = shared_cfg.read().await;
            let s = &cfg.archive_service.scheduler;
            (s.max_per_archive, s.rate_per_client, s.burst_per_client)
        };
        let app_state = AppState {
            store: Arc::clone(&store),
            tantivy: Arc::clone(&tantivy),
            config: Arc::clone(&shared_cfg),
            metrics: Arc::clone(&metrics),
            reindex_tx: reindex_tx.clone(),
            archive_registry: Arc::clone(&archive_registry),
            archive_semaphores: ArchiveSemaphores::new(sched_max_per_archive),
            scheduler_metrics: SchedulerMetrics::new(),
            rate_limiter: Arc::new(ClientRateLimiter::new(rate_per_client, burst_per_client)),
            watch_list: Arc::clone(&watch_list),
        };
        let rest = servers::Switch::new(servers::Rest(app_state), shutdown.clone());
        let _ = rest.apply(&shared_cfg.read().await.api).await;
        watch_list.config().follow(rest.follower());
    }

    // ── 16. gRPC server ────────────────────────────────────────────────────
    #[cfg(not(feature = "grpc"))]
    not_built(
        "gRPC",
        "grpc",
        shared_cfg.read().await.api.grpc_enabled,
        opts,
    );
    #[cfg(feature = "grpc")]
    {
        let data_dir = shared_cfg.read().await.data_dir.clone();
        tokio::task::spawn_blocking(move || crate::api::web::clear_unfinished(&data_dir))
            .await
            .unwrap_or_else(|e| tracing::warn!("unfinished downloads weren't looked for: {e}"));
        let grpc = servers::Switch::new(
            servers::Grpc(FileSearchService {
                store: Arc::clone(&store),
                tantivy: Arc::clone(&tantivy),
                config: Arc::clone(&shared_cfg),
                metrics: Arc::clone(&metrics),
                reindex_tx: reindex_tx.clone(),
                watch_list: Arc::clone(&watch_list),
                downloads: crate::api::web::Downloads::new(
                    Arc::clone(&shared_cfg),
                    shutdown.clone(),
                ),
                stop: CancellationToken::new(),
            }),
            shutdown.clone(),
        );
        let _ = grpc.apply(&shared_cfg.read().await.api).await;
        watch_list.config().follow(grpc.follower());
    }

    // ── 17a. Notify systemd the daemon is ready ────────────────────────────
    #[cfg(target_os = "linux")]
    {
        if let Err(e) = sd_notify::notify(&[sd_notify::NotifyState::Ready]) {
            tracing::debug!("sd_notify ready skipped: {e}");
        }
    }

    // ── 17. Initial crawl, or catch up on changes made while stopped ───────
    // The live watcher only sees changes from now on; anything that happened
    // while the daemon was down comes from the OS change log or a timestamp
    // scan (journal.rs), root by root.
    {
        let needs_crawl = store
            .get_meta("last_crawl_time")
            .map(|v| v.is_none())
            .unwrap_or(true); // on error assume uncrawled
        let wrong_dates = crate::indexer::crawler::has_wrong_created_dates(&store);
        let (roots, book) = {
            let c = shared_cfg.read().await;
            (c.watch_paths.clone(), crate::disk_book::book(&c.data_dir))
        };
        for p in crate::config::missing_watch_paths(&*shared_cfg.read().await) {
            tracing::warn!("watch path {} is offline; its entries stay", p.display());
        }
        // A crawled index starts with its roots ready, as its last crawl left
        // them; a crawl or catch-up that follows moves them on.
        for root in &roots {
            let path = root.to_string_lossy();
            if !book.here(root) {
                metrics.set_root(&path, crate::indexer::crawler::RootState::Offline, None);
            } else if !needs_crawl {
                let entries = crate::indexer::crawler::last_entries(&store, &path);
                metrics.set_root(
                    &path,
                    crate::indexer::crawler::RootState::Ready,
                    Some(entries),
                );
            }
        }
        let crawl_active = Arc::clone(&crawl_active);
        let store = Arc::clone(&store);
        let cfg = Arc::clone(&shared_cfg);
        let crawler = crawler.clone();
        let shutdown = shutdown.clone();
        tokio::spawn(async move {
            if needs_crawl {
                tracing::info!("full crawl: index has never been built");
                crawler.spawn(None, shutdown.clone());
            } else if wrong_dates {
                tracing::info!("full crawl, once: the index has wrong creation dates");
                crawler.spawn(None, shutdown.clone());
            } else {
                let present: Vec<PathBuf> = roots.into_iter().filter(|r| book.here(r)).collect();
                let let_in = let_in_roots(&crawler, &present).await;
                let rest = present
                    .into_iter()
                    .filter(|r| !let_in.contains(r))
                    .collect();
                let mut crawl = catch_up_roots(&crawler, rest, &catchup_tx).await;
                crawl.extend(let_in);
                if !crawl.is_empty() {
                    crawler.spawn(Some(crawl), shutdown.clone());
                }
            }
            // After the crawl above has claimed `active`.
            tokio::spawn(content::keep_content_settings(
                crawler,
                needs_crawl,
                shutdown.clone(),
            ));
            keep_journal_position(store, cfg, crawl_active, shutdown).await;
        });
    }

    // ── 18. Main event loop ────────────────────────────────────────────────
    let mut sweep_tick = tokio::time::interval(Duration::from_secs(1));
    sweep_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            _ = shutdown.cancelled() => {
                break;
            }
            Some(event) = ev_rx.recv() => {
                // One batch at a time, in arrival order: events for one path
                // apply in the order they happened, and a batch shares one
                // write transaction. The bounded channel holds the watcher
                // back while a batch runs.
                let limit = shared_cfg.read().await.indexer.event_batch_size.max(1);
                let mut batch = vec![event];
                while batch.len() < limit {
                    match ev_rx.try_recv() {
                        Ok(event) => batch.push(event),
                        Err(_) => break,
                    }
                }
                // The code index only notes them, to read later.
                code.events(&batch);
                process_events(
                    batch,
                    Arc::clone(&shared_cfg),
                    Arc::clone(&store),
                    Arc::clone(&tantivy),
                    Arc::clone(&metrics),
                    Arc::clone(&archive_registry),
                )
                .await;
            }
            // Here, not in a task of its own: a sweep removes rows, and must
            // not cross a batch that adds them.
            _ = sweep_tick.tick(), if crate::indexer::crawler::sweeps_owed() => {
                crate::indexer::crawler::sweep_owed(
                    Arc::clone(&shared_cfg),
                    Arc::clone(&store),
                    Arc::clone(&tantivy),
                )
                .await;
            }
            Ok(()) = reindex_rx.changed() => {
                let full = *reindex_rx.borrow();
                if crawl_active
                    .compare_exchange(false, true, Ordering::AcqRel, Ordering::Relaxed)
                    .is_ok()
                {
                    tracing::info!("reindex requested (full={full})");
                    crawler.spawn(None, shutdown.clone());
                } else {
                    tracing::info!("reindex ignored: crawl already active");
                }
            }
        }
    }

    // ── 19. Graceful shutdown ──────────────────────────────────────────────
    #[cfg(target_os = "linux")]
    {
        let _ = sd_notify::notify(&[sd_notify::NotifyState::Stopping]);
    }
    tracing::info!("draining in-flight events (max 10s)…");
    let drain_deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    let mut pending = Vec::new();
    while let Ok(event) = ev_rx.try_recv() {
        pending.push(event);
    }
    code.events(&pending);
    let code_stopped = tokio::task::spawn_blocking(move || code.stop());
    if !pending.is_empty() {
        let drained = process_events(
            pending,
            Arc::clone(&shared_cfg),
            Arc::clone(&store),
            Arc::clone(&tantivy),
            Arc::clone(&metrics),
            Arc::clone(&archive_registry),
        );
        if tokio::time::timeout_at(drain_deadline, drained)
            .await
            .is_err()
        {
            tracing::warn!("in-flight events not all applied before the deadline");
        }
    }

    // A crawl's writer may still be adding rows; wait for it to stop (its
    // walk quits on the token), so the save below holds all it wrote and
    // nothing writes after it.
    let crawl_deadline = tokio::time::Instant::now() + CRAWL_STOP;
    while crawl_active.load(Ordering::Acquire) {
        if tokio::time::Instant::now() >= crawl_deadline {
            tracing::warn!("crawl did not stop within {CRAWL_STOP:?}; saving without it");
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    if let Err(e) = code_stopped.await {
        tracing::warn!("the code index didn't stop cleanly: {e}");
    }

    tracing::info!("final tantivy commit…");
    let _ = tantivy.commit();

    // Save the store's snapshot on a clean shutdown.
    {
        let data_dir = shared_cfg.read().await.data_dir.clone();
        if let Err(e) = store.flush_to_disk(&data_dir) {
            tracing::warn!("store flush error: {e}");
        }
    }

    // Last, so index flushing is not held up by a long extension drain.
    let drain = async { while extension_tasks.join_next().await.is_some() {} };
    if tokio::time::timeout(EXTENSION_DRAIN, drain).await.is_err() {
        tracing::warn!("extensions did not stop within {EXTENSION_DRAIN:?}");
    }

    tracing::info!("fsd stopped");
    Ok(())
}

// Cross-platform shutdown signal handler
//
// On Unix: waits for SIGTERM or SIGINT (covers systemd, kill, Ctrl-C).
// On Windows (non-service): waits for Ctrl-C; the Windows Service path
//   receives PRESHUTDOWN/STOP via the SCM handler in service.rs instead.
// ---------------------------------------------------------------------------

async fn wait_for_shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        match (
            signal(SignalKind::terminate()),
            signal(SignalKind::interrupt()),
        ) {
            (Ok(mut sigterm), Ok(mut sigint)) => {
                tokio::select! {
                    _ = sigterm.recv() => tracing::info!("SIGTERM received, shutting down"),
                    _ = sigint.recv()  => tracing::info!("SIGINT received, shutting down"),
                }
            }
            (Err(e), _) | (_, Err(e)) => {
                tracing::error!("failed to register Unix signal handler: {e}; ctrl-c only");
                tokio::signal::ctrl_c().await.ok();
                tracing::info!("ctrl-c received, shutting down");
            }
        }
    }
    #[cfg(windows)]
    {
        // Closing the console window gives the process about 5 s before
        // Windows ends it: enough to save the index, which a kill loses.
        use tokio::signal::windows::{ctrl_break, ctrl_close};
        match (ctrl_break(), ctrl_close()) {
            (Ok(mut brk), Ok(mut close)) => {
                tokio::select! {
                    r = tokio::signal::ctrl_c() => {
                        r.ok();
                        tracing::info!("ctrl-c received, shutting down");
                    }
                    _ = brk.recv() => tracing::info!("ctrl-break received, shutting down"),
                    _ = close.recv() => tracing::info!("console closed, shutting down"),
                }
            }
            (Err(e), _) | (_, Err(e)) => {
                tracing::error!("failed to register console handlers: {e}; ctrl-c only");
                tokio::signal::ctrl_c().await.ok();
                tracing::info!("ctrl-c received, shutting down");
            }
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        tokio::signal::ctrl_c().await.ok();
        tracing::info!("ctrl-c received, shutting down");
    }
}

#[cfg(test)]
mod tests {
    use super::instance_mutex_name;

    #[test]
    fn instance_mutex_is_per_data_folder() {
        let a = tempfile::tempdir().unwrap();
        let b = tempfile::tempdir().unwrap();
        let name = instance_mutex_name(a.path());
        assert!(name.starts_with(r"Global\fs_daemon_"), "{name}");
        assert!(
            !name[7..].contains('\\'),
            "only the namespace may hold a backslash"
        );
        assert_eq!(name, instance_mutex_name(a.path()));
        assert_ne!(name, instance_mutex_name(b.path()));
    }
}
