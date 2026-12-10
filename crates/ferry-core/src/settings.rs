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

/// How many files a folder holds, at any depth, and their bytes.
pub fn folder_size(dir: &Path) -> (u64, u64) {
    let (mut files, mut bytes) = (0, 0);
    for item in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        match item.metadata() {
            Ok(m) if m.is_dir() => {
                let (f, b) = folder_size(&item.path());
                files += f;
                bytes += b;
            }
            Ok(m) => {
                files += 1;
                bytes += m.len();
            }
            Err(_) => {}
        }
    }
    (files, bytes)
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
