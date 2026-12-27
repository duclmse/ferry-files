pub mod journal;
mod live;

pub mod elevate;

use std::path::PathBuf;
use std::sync::Arc;

use tokio::sync::mpsc;
use tokio::sync::{RwLock, watch};
use tokio_util::sync::CancellationToken;

use crate::config::Config;
use crate::error::{AppError, Result};
use crate::indexer::crawler::IndexEvent;
use crate::store::FileStore;

fn is_archive_ext(path: &std::path::Path, formats: &[String]) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| formats.iter().any(|f| f.eq_ignore_ascii_case(e)))
        .unwrap_or(false)
}

/// The event with the archive variant for archive files, as notify's path
/// produces them.
pub fn with_formats(event: IndexEvent, formats: &[String]) -> IndexEvent {
    let archive = |p: &std::path::PathBuf| is_archive_ext(p, formats);
    match event {
        IndexEvent::Created(p) | IndexEvent::Modified(p) if archive(&p) => {
            IndexEvent::ArchiveModified(p)
        }
        IndexEvent::Deleted(p) if archive(&p) => IndexEvent::ArchiveDeleted(p),
        other => other,
    }
}

/// Windows' change notifications name a path by its 8.3 alias (`RUNNER~1`)
/// when that is how it was opened. The crawl and the journal replay use long
/// names, so an alias indexed a second copy of whatever it named, which no
/// later event under the long name removed.
///
/// Resolves an 8.3 alias through the file system: the path itself if it
/// still exists, else its folder (a deleted entry's own short name cannot
/// be resolved, and is kept).
pub(super) fn long_path(path: PathBuf) -> PathBuf {
    if !path.to_string_lossy().contains('~') {
        return path;
    }
    if let Ok(long) = std::fs::canonicalize(&path) {
        return crate::config::without_verbatim(long);
    }
    match (path.parent(), path.file_name()) {
        (Some(parent), Some(name)) => match std::fs::canonicalize(parent) {
            Ok(long) => crate::config::without_verbatim(long).join(name),
            Err(_) => path,
        },
        _ => path,
    }
}

/// Follows changes under the watch paths until shutdown (`live`). When a
/// source reports lost changes, the timestamp scan finds them
/// (`live::Recovery`); `reindex` asks for a crawl when that is too many to
/// apply one by one.
///
/// `roots` are the watch paths to follow: those that exist now. The daemon
/// starts the watcher again when they change.
pub async fn run_watcher(
    config: Arc<RwLock<Config>>,
    roots: Vec<PathBuf>,
    tx: mpsc::Sender<IndexEvent>,
    index: Arc<FileStore>,
    reindex: watch::Sender<bool>,
    shutdown: CancellationToken,
) -> Result<()> {
    let recovery = live::Recovery::spawn(
        Arc::clone(&config),
        roots.clone(),
        index,
        reindex,
        tx.clone(),
        shutdown.clone(),
    );
    live::run(config, roots, tx, recovery, shutdown)
        .await
        .map_err(AppError::Index)
}
