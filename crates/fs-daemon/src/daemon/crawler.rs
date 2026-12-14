//! The crawl spawner: starts a full crawl as a background task, for the initial
//! crawl and for API-triggered reindexes, and never two at once.
//!
//! The caller (or `spawn_crawl`, for the initial crawl) sets `active` before
//! calling it; the spawned task clears it when it finishes.

use super::*;

/// What a crawl needs.
#[derive(Clone)]
pub(super) struct Crawler {
    pub(super) active: Arc<AtomicBool>,
    pub(super) store: Arc<FileStore>,
    pub(super) tantivy: Arc<TantivyStore>,
    pub(super) metrics: Arc<IndexMetrics>,
    pub(super) registry: Arc<ArchiveRegistry>,
    pub(super) cfg: Arc<RwLock<crate::config::Config>>,
}

impl Crawler {
    /// Crawls `roots`, or every watch path, in the background.
    pub(super) fn spawn(&self, roots: Option<Vec<PathBuf>>, shutdown: CancellationToken) {
        let scope = Scope {
            roots,
            keep: Vec::new(),
        };
        spawn_crawl(self.clone(), scope, shutdown);
    }

    /// `spawn`, keeping the entries of `keep` instead of walking them
    /// (`Scope::keep`).
    pub(super) fn spawn_keeping(
        &self,
        roots: Vec<PathBuf>,
        keep: Vec<PathBuf>,
        shutdown: CancellationToken,
    ) {
        let scope = Scope {
            roots: Some(roots),
            keep,
        };
        spawn_crawl(self.clone(), scope, shutdown);
    }
}

pub(super) fn spawn_crawl(c: Crawler, scope: Scope, shutdown: CancellationToken) {
    let roots = scope.roots.clone();
    let Crawler {
        active: ca,
        store,
        tantivy,
        metrics,
        registry,
        cfg,
    } = c;
    // Set the flag so concurrent reindex requests are rejected until done.
    ca.store(true, Ordering::Release);
    tokio::spawn(async move {
        let what = match &roots {
            None => "full crawl".to_owned(),
            Some(r) => format!(
                "crawl of {}",
                r.iter()
                    .map(|p| p.display().to_string())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        };
        tracing::info!("{what} starting");
        let cancelled = shutdown.clone();
        if let Err(e) = crawl_roots(
            cfg,
            scope,
            Arc::clone(&store),
            tantivy,
            metrics,
            registry,
            shutdown,
        )
        .await
        {
            tracing::error!("{what} error: {e}");
        } else if cancelled.is_cancelled() {
            tracing::info!("{what} stopped for shutdown");
        } else {
            tracing::info!("{what} complete");
            let warm = Arc::clone(&store);
            if let Err(e) = tokio::task::spawn_blocking(move || {
                warm.trim();
                warm.warm_search()
            })
            .await
            {
                tracing::warn!("search warm-up panicked: {e}");
            }
            tracing::info!("memory store: {}", store.heap_summary());
        }
        ca.store(false, Ordering::Release);
    });
}

// ---------------------------------------------------------------------------
