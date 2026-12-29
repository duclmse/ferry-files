//! One folder compared with the index, for a client that shows it now.

use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};

use super::{IndexEvent, build_file_record, is_hidden_name, unix_now, without_excluded};
use crate::config::Config;
use crate::error::Result;
use crate::indexer::exclusions::ExclusionEngine;
use crate::store::FileStore;

/// What differs between `dir` on disk and its entries in the index, as the
/// watcher would have told it: nothing for a folder outside every watch path,
/// left out by the exclusions, reached through a link, or that can't be read
/// whole. The caller puts the events in the watcher's channel, so they are
/// applied in order with its own. Blocking.
pub fn folder_differences(dir: &Path, cfg: &Config, store: &FileStore) -> Result<Vec<IndexEvent>> {
    let Some(root) = cfg
        .watch_paths
        .iter()
        .filter(|root| dir.starts_with(root))
        .max_by_key(|root| root.as_os_str().len())
    else {
        return Ok(Vec::new());
    };
    // `starts_with` compares names alone, so `..` could lead out of the root.
    if dir.components().any(|c| c == Component::ParentDir)
        || !crate::disk_book::book(&cfg.data_dir).here(root)
        || !plain_folders(dir, root)
    {
        return Ok(Vec::new());
    }
    let excl = ExclusionEngine::shared(cfg)?;
    if excl.keeps_out(dir) {
        return Ok(Vec::new());
    }
    let keep = |events| without_excluded(events, &excl, &cfg.watch_paths);
    if dir != root && keep(vec![IndexEvent::Modified(dir.to_path_buf())]).is_empty() {
        return Ok(Vec::new());
    }
    // A folder that isn't indexed is walked whole when its topmost unindexed
    // folder arrives as new; alone, its rows would have no parent.
    let missing = dir
        .ancestors()
        .take_while(|a| *a != root)
        .filter(|a| matches!(store.get_by_path(&a.to_string_lossy()), Ok(None)))
        .last();
    if let Some(top) = missing {
        return Ok(vec![IndexEvent::Created(top.to_path_buf())]);
    }

    let mut on_disk: HashMap<String, PathBuf> = HashMap::new();
    let Ok(listing) = std::fs::read_dir(dir) else {
        return Ok(Vec::new());
    };
    for entry in listing {
        // Half a listing would make the rest look deleted.
        let Ok(entry) = entry else {
            return Ok(Vec::new());
        };
        let path = entry.path();
        on_disk.insert(path.to_string_lossy().into_owned(), path);
    }
    let formats = &cfg.archive_index.formats;
    let mut events = Vec::new();
    for child in store.children_of(&dir.to_string_lossy())? {
        let Some(path) = on_disk.remove(&child) else {
            let path = PathBuf::from(&child);
            // Listed under another spelling, it is still there.
            let gone = std::fs::symlink_metadata(&path)
                .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound);
            if gone {
                events.push(IndexEvent::Deleted(path));
            }
            continue;
        };
        let Some(known) = store.get_by_path(&child)? else {
            continue;
        };
        // The crawl keeps a link's own size and time, an event its target's:
        // they'd differ after every crawl.
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        let now = build_file_record(&path, &meta, is_hidden_name(&path), unix_now());
        if now.is_dir != known.is_dir {
            events.push(IndexEvent::Deleted(path.clone()));
            events.push(IndexEvent::Created(path));
        } else if (now.size_bytes, now.mtime) != (known.size_bytes, known.mtime) {
            events.push(IndexEvent::Modified(path));
        }
    }
    let mut new: Vec<PathBuf> = on_disk.into_values().collect();
    new.sort_unstable();
    events.extend(new.into_iter().map(IndexEvent::Created));
    Ok(keep(events)
        .into_iter()
        .map(|e| crate::watcher::with_formats(e, formats))
        .collect())
}

/// Whether `dir` and every folder above it, up to `root`, is a folder and not
/// a link to one: the crawl doesn't follow links, so what is behind one is
/// indexed where it really is.
fn plain_folders(dir: &Path, root: &Path) -> bool {
    dir.ancestors()
        .take_while(|a| *a != root)
        .all(|a| std::fs::symlink_metadata(a).is_ok_and(|m| m.is_dir()))
}
