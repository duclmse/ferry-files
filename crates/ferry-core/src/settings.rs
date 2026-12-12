//! The app's own folders on the computer (backups, thumbnails, copies of opened phone files,
//! scripts, database drivers, fsd's), how much they hold, and clearing the caches among them.

use crate::device;
use serde::Serialize;
use std::path::{Path, PathBuf};

#[derive(Serialize, Clone, Debug)]
pub struct Folder {
    /// An app path.
    pub path: String,
    pub files: u64,
    pub bytes: u64,
}

/// The folders shown in Settings > Files, in order, with what each is called and holds.
pub const FOLDERS: [(&str, &str, &str); 6] = [
    (
        "backups",
        "Backups",
        "Files from before they were replaced or deleted",
    ),
    (
        "history",
        "Local history",
        "Each save from the editor, kept per file (the Editor's Timeline)",
    ),
    ("thumbs", "Thumbnail cache", "Safe to clear"),
    (
        "opened",
        "Opened phone files",
        "Phone files opened in other apps",
    ),
    ("scripts", "Scripts", "Lua scripts for Run script…"),
    (
        "db-drivers",
        "Database drivers",
        "Drivers added in Settings > Databases",
    ),
];

/// The folders the app keeps on the computer: "backups", "history" (the editor's local
/// history), "thumbs" (the thumbnail cache),
/// "opened" (copies of phone files opened in the computer's apps), "scripts", "db-drivers", or
/// "fsd" (the fsd service's settings, index and logs).
pub fn app_folder(which: &str) -> Result<PathBuf, String> {
    match which {
        "backups" => Ok(device::backup_dir()),
        "history" => Ok(crate::local_history::root()),
        "thumbs" => Ok(crate::preview::thumbs::cache_dir()),
        "opened" => Ok(crate::files::opened_dir()),
        "scripts" => Ok(crate::platform::scripts_dir()),
        "db-drivers" => Ok(crate::platform::db_ext_dir()),
        "fsd" => Ok(crate::platform::fsd_dir()),
        other => Err(format!("Unknown folder {other:?}.")),
    }
}

#[cfg(target_os = "macos")]
mod bulk;

/// How many files a folder holds, at any depth, and their bytes. Links aren't followed. Each
/// folder's entries are looked at on every core; on a Mac each folder is read in batches of
/// entries with their sizes (`bulk`): 200,000 files take 0.3 s, where a look at each entry on
/// every core took 0.6 s, and one at a time 1.5 to 2.3 s.
pub fn folder_size(dir: &Path) -> (u64, u64) {
    #[cfg(target_os = "macos")]
    return bulk::folder_size(dir);
    #[cfg(not(target_os = "macos"))]
    walk_size(dir)
}

/// `folder_size` by a look at each entry, on every core: everywhere but a Mac, and on one for
/// comparison.
#[cfg_attr(target_os = "macos", allow(dead_code))]
fn walk_size(dir: &Path) -> (u64, u64) {
    use rayon::prelude::*;
    let items: Vec<std::fs::DirEntry> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .collect();
    items
        .par_iter()
        .map(|item| match item.metadata() {
            Ok(m) if m.is_dir() => walk_size(&item.path()),
            Ok(m) => (1, m.len()),
            Err(_) => (0, 0),
        })
        .reduce(|| (0, 0), |a, b| (a.0 + b.0, a.1 + b.1))
}

/// Each of `FOLDERS`, where it is and what it holds. Slow: it walks them.
pub fn folders() -> Vec<(String, Folder)> {
    FOLDERS
        .iter()
        .filter_map(|(which, _, _)| {
            let dir = app_folder(which).ok()?;
            let (files, bytes) = folder_size(&dir);
            Some((
                which.to_string(),
                Folder {
                    path: crate::platform::app_path(&dir),
                    files,
                    bytes,
                },
            ))
        })
        .collect()
}

/// One of the app's folders, as an app path to show it at, made if it isn't there yet.
pub fn made_folder(which: &str) -> Result<String, String> {
    let dir = app_folder(which)?;
    std::fs::create_dir_all(&dir).map_err(|e| format!("Can't create {}: {e}", dir.display()))?;
    Ok(crate::platform::app_path(&dir))
}

/// Empties the thumbnail cache (made again when shown) or the copies of opened phone files; the
/// local history goes to the Trash. Backups are cleared from the Backups panel instead
/// (`safety::clear_backups`), to the Trash too.
pub fn clear_cache(which: &str) -> Result<(), String> {
    if which == "history" {
        return crate::local_history::clear();
    }
    if !matches!(which, "thumbs" | "opened") {
        return Err(format!("{which:?} can't be cleared."));
    }
    let dir = app_folder(which)?;
    match std::fs::remove_dir_all(&dir) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            Err(format!("Can't clear {}: {e}", dir.display()))
        }
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_folder_size_counts_files_at_every_depth() {
        let dir = tempfile::tempdir().unwrap();
        let deep = dir.path().join("a/b/c");
        std::fs::create_dir_all(&deep).unwrap();
        std::fs::create_dir(dir.path().join("empty")).unwrap();
        std::fs::write(dir.path().join("top.txt"), b"12345").unwrap();
        std::fs::write(dir.path().join("a/mid.txt"), b"123").unwrap();
        std::fs::write(deep.join("low.txt"), b"12").unwrap();
        // A link to a folder isn't walked: its files would count twice.
        #[cfg(unix)]
        std::os::unix::fs::symlink(dir.path().join("a"), dir.path().join("again")).unwrap();
        let (files, bytes) = super::folder_size(dir.path());
        assert_eq!(
            bytes,
            10 + if cfg!(unix) {
                std::fs::symlink_metadata(dir.path().join("again"))
                    .unwrap()
                    .len()
            } else {
                0
            }
        );
        assert_eq!(files, 3 + u64::from(cfg!(unix)));
        assert_eq!(super::folder_size(&dir.path().join("missing")), (0, 0));
    }
}
