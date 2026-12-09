//! Tidying the index, when asked (`IpcRequest::Tidy`, `fs tidy`) or every
//! `store.tidy_interval_hours`. What the config no longer covers goes:
//! entries the exclusions leave out now, entries outside every watch path
//! and file list (a watch path removed without `forget`, an older config),
//! and the inner entries of archives that are gone. Then the memory store
//! gives back the room its removed entries still hold, which it otherwise
//! does only past a threshold.
//!
//! A crawl keeps its own roots right, so this touches nothing under a watch
//! path that the exclusions let in.

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Instant;

use fs_protocol::ipc_protocol::TidyReport;
use tokio::sync::RwLock;

use crate::config::Config;
use crate::error::Result;
use crate::indexer::crawler::{remove_archive, remove_path, sweep_skipped, IndexMetrics};
use crate::indexer::exclusions::ExclusionEngine;
use crate::indexer::file_lists;
use crate::store::{tantivy_store::TantivyStore, FileStore};

/// Store meta key: Unix time the last tidy finished.
const LAST_TIDY: &str = "last_tidy_secs";

/// Tidies the index. Blocking.
pub fn tidy(cfg: &Config, store: &FileStore, tantivy: &TantivyStore) -> Result<TidyReport> {
    let start = Instant::now();
    let excl = ExclusionEngine::for_config(cfg)?;
    let excluded = sweep_skipped(&excl, store, tantivy)?;
    let outside = remove_outside(cfg, store, tantivy)?;
    let mut archives = 0;
    for archive in store.archives_with_entries()? {
        if store.get_by_path(&archive)?.is_none() {
            remove_archive(store, tantivy, &archive);
            archives += 1;
        }
    }
    let compacted = store.compact_now();
    Ok(TidyReport {
        excluded: excluded as u64,
        outside: outside as u64,
        archives,
        compacted: compacted as u64,
        millis: start.elapsed().as_millis() as u64,
    })
}

/// Removes the entries outside every watch path that no file list put
/// there, with what is under them; returns how many paths, folders counted
/// once. A folder that holds a list's entries, or a watch path, stays.
fn remove_outside(cfg: &Config, store: &FileStore, tantivy: &TantivyStore) -> Result<usize> {
    let _held = file_lists::hold();
    let Some(listed) = file_lists::listed_paths(&cfg.file_lists.paths, &cfg.data_dir)? else {
        tracing::info!("tidy: a file list is not read yet; entries outside the watch paths stay");
        return Ok(0);
    };
    let roots: Vec<String> = cfg
        .watch_paths
        .iter()
        .map(|p| p.to_string_lossy().into_owned())
        .collect();
    let mut holding: HashSet<&str> = HashSet::new();
    for p in &listed {
        let mut at = p.as_str();
        while let Some(i) = at.rfind(['/', '\\']) {
            at = &at[..i];
            // Its ancestors are in already.
            if at.is_empty() || !holding.insert(at) {
                break;
            }
        }
    }
    let mut out = store.paths_where(&|p, _, _| {
        !file_lists::under_any(p, &roots)
            && !listed.contains(p)
            && !holding.contains(p)
            && !roots.iter().any(|r| file_lists::under_any(r, &[p]))
    })?;
    out.sort_unstable();
    let mut tops: Vec<String> = Vec::new();
    for p in out {
        if tops
            .last()
            .is_some_and(|t| file_lists::under_any(&p, std::slice::from_ref(t)))
        {
            continue;
        }
        tops.push(p);
    }
    for p in &tops {
        remove_path(store, tantivy, p);
    }
    if !tops.is_empty() {
        tracing::info!("tidy: removed {} paths outside the watch paths", tops.len());
    }
    Ok(tops.len())
}

/// Tidies one at a time, for the API and the timer alike.
pub struct Tidier {
    cfg: Arc<RwLock<Config>>,
    store: Arc<FileStore>,
    tantivy: Arc<TantivyStore>,
    metrics: Arc<IndexMetrics>,
    crawl_active: Arc<AtomicBool>,
    busy: tokio::sync::Mutex<()>,
}

impl Tidier {
    pub fn new(
        cfg: Arc<RwLock<Config>>,
        store: Arc<FileStore>,
        tantivy: Arc<TantivyStore>,
        metrics: Arc<IndexMetrics>,
        crawl_active: Arc<AtomicBool>,
    ) -> Arc<Self> {
        Arc::new(Self {
            cfg,
            store,
            tantivy,
            metrics,
            crawl_active,
            busy: tokio::sync::Mutex::new(()),
        })
    }

    /// Tidies now, unless a tidy or a crawl is running: a crawl sweeps what
    /// it did not see when it ends, and tidying meanwhile would only make
    /// the counts it reports wrong.
    pub async fn run(&self) -> std::result::Result<TidyReport, String> {
        let Ok(_one) = self.busy.try_lock() else {
            return Err("the index is being tidied already".into());
        };
        if self.crawl_active.load(Ordering::Acquire) {
            return Err("a crawl is running; tidy once it is done".into());
        }
        let cfg = self.cfg.read().await.clone();
        let (store, tantivy, metrics) = (
            Arc::clone(&self.store),
            Arc::clone(&self.tantivy),
            Arc::clone(&self.metrics),
        );
        tokio::task::spawn_blocking(move || {
            let r = tidy(&cfg, &store, &tantivy).map_err(|e| e.to_string())?;
            metrics.recount(&store);
            if let Err(e) = store.set_meta(LAST_TIDY, &now_secs().to_string()) {
                tracing::warn!("tidy: storing when it ran: {e}");
            }
            tracing::info!(
                "tidied the index in {:.1}s: {} excluded, {} outside, {} archives, {} compacted",
                r.millis as f64 / 1000.0,
                r.excluded,
                r.outside,
                r.archives,
                r.compacted
            );
            Ok(r)
        })
        .await
        .map_err(|e| e.to_string())?
    }

    /// Whether `hours` have passed since the last tidy (or none ran yet).
    pub fn due(&self, hours: u64) -> bool {
        let last = self
            .store
            .get_meta(LAST_TIDY)
            .ok()
            .flatten()
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(0);
        now_secs().saturating_sub(last) >= hours.saturating_mul(3600)
    }
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::memory_store::MemoryStore;
    use crate::store::sqlite_store::SqliteStore;
    use crate::store::FileRecord;
    use std::path::{Path, PathBuf};
    use tempfile::TempDir;

    fn rec(path: &Path, dir: bool) -> FileRecord {
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        FileRecord {
            id: None,
            path: path.to_string_lossy().into_owned(),
            extension: path.extension().map(|e| e.to_string_lossy().into_owned()),
            name,
            size_bytes: 1,
            mtime: 1,
            ctime: 1,
            is_dir: dir,
            is_hidden: false,
            is_symlink: false,
            attrib_bitmask: 0,
            content_indexed: false,
            tantivy_id: None,
            indexed_at: 1,
            archive_path: None,
        }
    }

    /// The watch path narrowed to `keep` and `*.log` left out: what was
    /// indexed of the rest goes, and so does a ZIP's inner entry whose ZIP is
    /// gone; `keep`, its folder and the files the exclusions let in stay.
    #[test]
    fn what_the_config_no_longer_covers_goes() {
        let dir = TempDir::new().unwrap();
        let top = crate::config::without_verbatim(dir.path().canonicalize().unwrap());
        let (r, keep, old) = (
            top.join("r"),
            top.join("r").join("keep"),
            top.join("r").join("old"),
        );
        std::fs::create_dir_all(&keep).unwrap();
        let data = top.join("data");
        std::fs::create_dir_all(&data).unwrap();
        let text = format!(
            "watch_paths = ['{}']\ndata_dir = '{}'\nlog_dir = '{}'\n[exclusions]\npath_patterns = ['**/*.log']\n",
            keep.display(),
            data.display(),
            top.join("logs").display()
        );
        let cfg = crate::config::from_text(&text, &top.join("config.toml")).unwrap();
        let mem = data.join("mem");
        std::fs::create_dir_all(&mem).unwrap();
        let stores = [
            FileStore::Sqlite(Arc::new(SqliteStore::new(&data.join("t.db")).unwrap())),
            FileStore::Memory(Arc::new(MemoryStore::new(&mem).unwrap())),
        ];
        for store in stores {
            let tantivy = TantivyStore::new(Path::new(":memory:")).unwrap();
            let paths: Vec<(PathBuf, bool)> = vec![
                (r.clone(), true),
                (keep.clone(), true),
                (keep.join("a.txt"), false),
                (keep.join("d.log"), false),
                (old.clone(), true),
                (old.join("b.txt"), false),
            ];
            for (p, d) in &paths {
                store.upsert_file(&rec(p, *d)).unwrap();
            }
            let mut inner = rec(&keep.join("gone.zip!/x.txt"), false);
            inner.archive_path = Some(keep.join("gone.zip").to_string_lossy().into_owned());
            store.upsert_archive_batch(&[inner], None).unwrap();

            let report = tidy(&cfg, &store, &tantivy).unwrap();
            let has = |p: &Path| store.get_by_path(&p.to_string_lossy()).unwrap().is_some();
            assert!(has(&r) && has(&keep) && has(&keep.join("a.txt")));
            assert!(!has(&keep.join("d.log")));
            assert!(!has(&old) && !has(&old.join("b.txt")));
            assert!(store.archives_with_entries().unwrap().is_empty());
            assert_eq!(
                (report.excluded, report.outside, report.archives),
                (1, 1, 1)
            );
        }
    }
}
