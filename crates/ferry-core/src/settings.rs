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

/// The "ferry-files" folder that `path` (an app path) is, or is in, when it's one of those the
/// app keeps its own folders in: its data's, or its cache's.
pub fn own_folder(path: &str) -> Option<String> {
    FOLDERS
        .iter()
        .map(|(which, _, _)| *which)
        .chain(["fsd"])
        .filter_map(|which| app_folder(which).ok()?.parent().map(Path::to_path_buf))
        // Any other "ferry-files" isn't the app's, nor is the folder around one kept elsewhere.
        .filter(|dir| dir.file_name().is_some_and(|n| n == "ferry-files"))
        .map(|dir| crate::platform::app_path(&dir))
        .find(|dir| {
            path.strip_prefix(dir.as_str())
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
        })
}

#[cfg(target_os = "macos")]
mod bulk;

/// How many folders and how many other items `dir` holds itself, not counting what's in its
/// folders: one listing, no entry looked at. A link counts as an item, not a folder. `None` if
/// it can't be listed.
pub fn folder_children(dir: &Path) -> Option<(u64, u64)> {
    let (mut folders, mut items) = (0, 0);
    for item in std::fs::read_dir(dir).ok()?.flatten() {
        match item.file_type() {
            Ok(t) if t.is_dir() => folders += 1,
            Ok(_) => items += 1,
            Err(_) => {}
        }
    }
    Some((folders, items))
}

/// How many files a folder holds, at any depth, and their bytes. Links aren't followed. Each
/// folder's entries are looked at on every core; on a Mac each folder is read in batches of
/// entries with their sizes (`bulk`): 200,000 files take 0.3 s, where a look at each entry on
/// every core took 0.6 s, and one at a time 1.5 to 2.3 s.
pub fn folder_size(dir: &Path) -> (u64, u64) {
    let never = std::sync::atomic::AtomicBool::new(false);
    folder_size_or_stop(dir, &never).unwrap_or_default()
}

/// `folder_size`, given up once `stop` is set (`None`): what's left isn't looked at, so a
/// large folder no longer wanted stops taking every core.
pub fn folder_size_or_stop(dir: &Path, stop: &std::sync::atomic::AtomicBool) -> Option<(u64, u64)> {
    folders_size_or_stop(std::slice::from_ref(&dir), stop)
}

/// `folder_size_or_stop` of several folders together, all on every core at once: one after
/// another, each one's last few folders would leave most cores idle.
fn folders_size_or_stop(
    dirs: &[impl AsRef<Path> + Sync],
    stop: &std::sync::atomic::AtomicBool,
) -> Option<(u64, u64)> {
    use rayon::prelude::*;
    let size = dirs
        .par_iter()
        .map(|d| {
            #[cfg(target_os = "macos")]
            let size = bulk::folder_size(d.as_ref(), stop);
            #[cfg(not(target_os = "macos"))]
            let size = walk_size(d.as_ref(), stop);
            size
        })
        .reduce(|| (0, 0), |a, b| (a.0 + b.0, a.1 + b.1));
    (!stop.load(std::sync::atomic::Ordering::Relaxed)).then_some(size)
}

/// `folder_size_or_stop`, from fsd's index when it has all of `dir` (`fsd::folder_size`): only
/// the folders whose contents fsd leaves out (`target`, `.git` …) are walked, which may still be
/// most of it. `indexed` is told fsd's part first, files and bytes, when there are such folders
/// left to walk. Files fsd's exclusions leave out one at a time (`.DS_Store`) aren't counted.
pub fn folder_size_indexed_or_stop(
    dir: &Path,
    stop: &std::sync::atomic::AtomicBool,
    indexed: impl FnOnce((u64, u64)),
) -> Option<(u64, u64)> {
    #[cfg(feature = "fsd")]
    if let Some(s) = crate::fsd::folder_size(&crate::platform::app_path(dir)) {
        let mut total = (s.files, s.bytes);
        if s.skipped.is_empty() {
            return Some(total);
        }
        indexed(total);
        let (f, b) = folders_size_or_stop(&s.skipped, stop)?;
        total = (total.0 + f, total.1 + b);
        return Some(total);
    }
    #[cfg(not(feature = "fsd"))]
    let _ = indexed;
    folder_size_or_stop(dir, stop)
}

/// `folder_size` by a look at each entry, on every core: everywhere but a Mac, and on one for
/// comparison. Stops looking once `stop` is set.
#[cfg_attr(target_os = "macos", allow(dead_code))]
fn walk_size(dir: &Path, stop: &std::sync::atomic::AtomicBool) -> (u64, u64) {
    use rayon::prelude::*;
    if stop.load(std::sync::atomic::Ordering::Relaxed) {
        return (0, 0);
    }
    let items: Vec<std::fs::DirEntry> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .collect();
    items
        .par_iter()
        .map(|item| match item.metadata() {
            Ok(m) if m.is_dir() => walk_size(&item.path(), stop),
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
    fn the_apps_folders_are_in_its_own() {
        let own = |p: &str| super::own_folder(p);
        // The SQL folder: the scripts folder is a scratch one in tests.
        let sql = crate::platform::app_path(&crate::platform::sql_dir());
        let dir = sql.strip_suffix("/sql").unwrap().to_string();
        let scripts = format!("{dir}/scripts");
        assert!(dir.ends_with("/ferry-files"));
        for p in [
            dir.clone(),
            scripts.clone(),
            format!("{scripts}/a/b.lua"),
            format!("{dir}/fsd/logs"),
        ] {
            assert_eq!(own(&p), Some(dir.clone()), "{p}");
        }
        // Beside it, above it, or another folder of that name.
        for p in [
            format!("{dir}-old/backups"),
            dir.strip_suffix("/ferry-files").unwrap().to_string(),
            "/projects/ferry-files/scripts".to_string(),
        ] {
            assert_eq!(own(&p), None, "{p}");
        }
    }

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
        // Asked to stop, it gives no answer rather than a short one.
        let stop = std::sync::atomic::AtomicBool::new(true);
        assert_eq!(super::folder_size_or_stop(dir.path(), &stop), None);
        // Its own: folders a and empty, then top.txt and, on Unix, the link.
        assert_eq!(
            super::folder_children(dir.path()),
            Some((2, 1 + u64::from(cfg!(unix))))
        );
        assert_eq!(super::folder_children(&dir.path().join("missing")), None);
    }
}
