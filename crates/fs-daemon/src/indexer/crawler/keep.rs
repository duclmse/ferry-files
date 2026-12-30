//! Reading the content that changed settings now want: the files already in the
//! index, which no crawl or event may look at again for long.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::{SideWork, Stores};
use crate::api::archive::ArchiveRegistry;
use crate::config::Config;
use crate::indexer::content::ContentSettings;
use crate::store::{FileStore, tantivy_store::TantivyStore};

use super::IndexMetrics;

/// How many files are read between two looks at `stop`.
const BETWEEN_LOOKS: usize = 64;

/// Reads the content of the indexed files that `cfg` wants and the index has no
/// text of, and every archive anew where content is on, as which of its entries have text can't be
/// told from outside. Unplugged disks are left. Returns whether it got through,
/// which it doesn't once `stop` says so. Blocking.
pub fn read_missing_content(
    cfg: &Config,
    store: Arc<FileStore>,
    tantivy: Arc<TantivyStore>,
    metrics: Arc<IndexMetrics>,
    registry: Arc<ArchiveRegistry>,
    stop: impl Fn() -> bool,
) -> crate::error::Result<bool> {
    let stores = Stores {
        store: Arc::clone(&store),
        tantivy: Arc::clone(&tantivy),
        metrics,
        registry,
    };
    let settings = ContentSettings::new(cfg);
    let unplugged = crate::disks_kept::unplugged(cfg);
    let work: Vec<(PathBuf, SideWork)> = cfg
        .watch_paths
        .iter()
        .map(|r| (r.clone(), SideWork::new(cfg, r, &stores, None)))
        .collect();
    // The deepest watch path's rules go for a file.
    let work_for = |path: &Path| {
        work.iter()
            .filter(|(root, _)| path.starts_with(root))
            .max_by_key(|(root, _)| root.as_os_str().len())
            .map(|(_, work)| work)
    };
    let Some((_, any)) = work.first() else {
        return Ok(true);
    };
    let paths = store.paths_where(&|path, is_dir, _| {
        !is_dir && (any.is_archive(Path::new(path)) || settings.wants(path))
    })?;
    for (i, path) in paths.iter().enumerate() {
        if i % BETWEEN_LOOKS == 0 && stop() {
            return Ok(false);
        }
        let file = Path::new(path);
        let Some(work) = work_for(file) else {
            continue;
        };
        if unplugged.holds(file) {
            continue;
        }
        if work.is_archive(file) {
            // No entry of it has text where content is off.
            if work.content.at(file).is_none() {
                continue;
            }
            // One that can't be opened now keeps its entries: reading it anew
            // starts by removing them.
            if std::fs::File::open(file).is_err() {
                continue;
            }
        } else if tantivy.holds(path)? {
            continue;
        }
        if let Some(record) = store.get_by_path(path)? {
            work.run(&record);
        }
    }
    Ok(true)
}
