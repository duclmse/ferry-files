//! Following the content settings: the text of files they no longer want goes,
//! and what they now want is read. They change while fsd runs (the config
//! editor) or while it's stopped (a file edited by hand).

use std::path::{Path, PathBuf};

use crate::indexer::content::{ContentSettings, content_signature};

use super::*;

/// The settings last applied, kept in `data_dir`, and the folders that were
/// away then, so not read (an unplugged disk's text is as it was).
const FILE: &str = "content_settings";

#[derive(Default, serde::Serialize, serde::Deserialize)]
struct Applied {
    settings: String,
    owed: Vec<PathBuf>,
}

/// How long after a failure it is tried again.
const AGAIN: Duration = Duration::from_secs(60);

/// Applies the content settings now and whenever they change. `fresh`: the
/// index is being built for the first time, so there is nothing to read anew.
pub(super) async fn keep_content_settings(c: Crawler, fresh: bool, shutdown: CancellationToken) {
    let file = c.cfg.read().await.data_dir.join(FILE);
    let mut applied: Applied = std::fs::read(&file)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    let save = |applied: &Applied| {
        let written = serde_json::to_vec(applied)
            .map_err(std::io::Error::from)
            .and_then(|b| std::fs::write(&file, b));
        if let Err(e) = written {
            tracing::warn!("{}: {e}", file.display());
        }
    };
    let mut fresh = fresh;
    // What the full-text store is turning text away by.
    let mut allowing = None;
    loop {
        let cfg = c.cfg.read().await.clone();
        let now = content_signature(&cfg);
        // A network share mounted or gone changes what is read, too.
        let shares = match cfg.exclusions.skip_network_content {
            true => crate::disks_kept::mount_points(),
            false => Vec::new(),
        };
        let mut wait = WATCH_PATHS_POLL;
        if allowing.as_ref() != Some(&(now.clone(), shares.clone())) {
            let settings = ContentSettings::new(&cfg);
            let tantivy = Arc::clone(&c.tantivy);
            // It waits for the documents being added.
            let set = tokio::task::spawn_blocking(move || {
                tantivy.set_allow(move |path| settings.wants(path))
            });
            match set.await {
                Ok(Ok(())) => allowing = Some((now.clone(), shares)),
                _ => tracing::warn!("content settings: the full-text store is unusable"),
            }
        }
        let returned = !applied.owed.is_empty() && {
            let away = away(&cfg);
            applied.owed.iter().any(|d| !away.contains(d))
        };
        if applied.settings != now || returned {
            // Stopped half way, by a crash or another change, it starts over.
            applied.settings.clear();
            save(&applied);
            match apply(&c, cfg, &now, fresh, &shutdown).await {
                Ok(Some(owed)) => {
                    applied = Applied {
                        settings: now,
                        owed,
                    };
                    save(&applied);
                    fresh = false;
                }
                Ok(None) => {}
                Err(e) => {
                    tracing::warn!("applying the content settings: {e}");
                    wait = AGAIN;
                }
            }
        }
        tokio::select! {
            _ = shutdown.cancelled() => return,
            _ = tokio::time::sleep(wait) => {}
        }
    }
}

/// The unplugged disks and the watch paths that can't be reached: their files
/// can't be read now.
fn away(cfg: &crate::config::Config) -> Vec<PathBuf> {
    let book = crate::disk_book::book(&cfg.data_dir);
    let mut away = crate::disks_kept::unplugged(cfg).disks().to_vec();
    away.extend(cfg.watch_paths.iter().filter(|r| !book.here(r)).cloned());
    away
}

/// One pass over the index for `cfg`. The folders that were away, or
/// nothing where it was stopped: by shutdown, or by the settings changing again.
async fn apply(
    c: &Crawler,
    cfg: crate::config::Config,
    now: &str,
    fresh: bool,
    shutdown: &CancellationToken,
) -> crate::error::Result<Option<Vec<PathBuf>>> {
    let joined = |e: tokio::task::JoinError| crate::error::AppError::Index(e.to_string());
    // The batches that started under other settings are in after this.
    drop(c.tantivy.applying.write().await);
    let unplugged = crate::disks_kept::unplugged(&cfg);
    let owed = away(&cfg);
    let settings = ContentSettings::new(&cfg);
    let (tantivy, stop) = (Arc::clone(&c.tantivy), shutdown.clone());
    tokio::task::spawn_blocking(move || {
        tantivy.remove_where(
            |path| !settings.wants(path) && !unplugged.holds(Path::new(path)),
            || stop.is_cancelled(),
        )
    })
    .await
    .map_err(joined)??;
    if shutdown.is_cancelled() {
        return Ok(None);
    }
    if fresh {
        commit(c).await?;
        return Ok(Some(owed));
    }
    // Not beside a crawl: both would write an archive's entries.
    while c
        .active
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Relaxed)
        .is_err()
    {
        tokio::select! {
            _ = shutdown.cancelled() => return Ok(None),
            _ = tokio::time::sleep(JOURNAL_CRAWL_POLL) => {}
        }
        // A long crawl: the newer settings are to be applied, not these.
        if content_signature(&*c.cfg.read().await) != now {
            return Ok(None);
        }
    }
    let (crawler, stop, now) = (c.clone(), shutdown.clone(), now.to_owned());
    let read = tokio::task::spawn_blocking(move || {
        let changed = || content_signature(&crawler.cfg.blocking_read()) != now;
        crate::indexer::crawler::read_missing_content(
            &cfg,
            Arc::clone(&crawler.store),
            Arc::clone(&crawler.tantivy),
            Arc::clone(&crawler.metrics),
            Arc::clone(&crawler.registry),
            || stop.is_cancelled() || changed(),
        )
    })
    .await;
    c.active.store(false, Ordering::Release);
    if !read.map_err(joined)?? {
        return Ok(None);
    }
    commit(c).await?;
    Ok(Some(owed))
}

/// Before a pass is noted as done: what it removed and read must not be lost
/// with the process.
async fn commit(c: &Crawler) -> crate::error::Result<()> {
    let tantivy = Arc::clone(&c.tantivy);
    tokio::task::spawn_blocking(move || tantivy.commit_if_changed().map(drop))
        .await
        .map_err(|e| crate::error::AppError::Index(e.to_string()))?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn an_unplugged_disks_text_stays_until_it_is_back() {
        let dir = tempfile::tempdir().unwrap();
        let base = crate::config::without_verbatim(dir.path().canonicalize().unwrap());
        let (root, data) = (base.join("watch"), base.join("data"));
        std::fs::create_dir_all(&data).unwrap();
        // Never mounted, as an unplugged one isn't.
        let disk = root.join("disk");
        crate::disks_kept::keep_for_test(&data, &disk);
        let text = format!(
            "watch_paths = ['{}']\ndata_dir = '{}'\nlog_dir = '{}'\n\
             [content]\nextension_limits = {{}}\n",
            root.display(),
            data.display(),
            base.join("logs").display(),
        );
        let cfg = crate::config::from_text(&text, &base.join("config.toml")).unwrap();
        let tantivy = Arc::new(TantivyStore::new(Path::new(":memory:")).unwrap());
        for path in [root.join("here.txt"), disk.join("away.txt")] {
            let record = crate::store::FileRecord {
                path: path.to_string_lossy().into_owned(),
                id: None,
                name: String::new(),
                extension: None,
                size_bytes: 10,
                mtime: 0,
                ctime: 0,
                is_dir: false,
                is_symlink: false,
                content_indexed: true,
                is_hidden: false,
                attrib_bitmask: 0,
                tantivy_id: None,
                indexed_at: 0,
                archive_path: None,
            };
            tantivy.upsert(&record, Some("plumquartz")).unwrap();
        }
        let crawler = Crawler {
            active: Arc::new(AtomicBool::new(false)),
            store: Arc::new(FileStore::empty()),
            tantivy: Arc::clone(&tantivy),
            metrics: IndexMetrics::new(),
            registry: Arc::new(ArchiveRegistry::disabled()),
            cfg: Arc::new(RwLock::new(cfg)),
        };
        let found = || {
            tantivy.commit_if_changed().unwrap();
            tantivy.paths_matching("plumquartz", 10).len()
        };
        let wait = |want: usize| async move {
            let end = std::time::Instant::now() + Duration::from_secs(10);
            while found() != want {
                assert!(std::time::Instant::now() < end, "{} documents", found());
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        };
        let shutdown = CancellationToken::new();
        let task = tokio::spawn(keep_content_settings(
            crawler.clone(),
            false,
            shutdown.clone(),
        ));
        wait(1).await;
        // As good as back: it's no longer counted as unplugged.
        crawler.cfg.write().await.disks.keep_unplugged = false;
        wait(0).await;
        shutdown.cancel();
        task.await.unwrap();
    }
}
