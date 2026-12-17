//! The Trash (Recycle Bin) of the account fsd runs as: `/fs/delete?trash=true` moves there, and
//! `POST /fs/restore?path=` puts the last item moved from `path` back.

use std::path::Path;

/// Where each item moved to the Trash went, on the Mac, which has no list of its Trash to look
/// in. Kept while fsd runs: after a restart those items are put back from the Finder.
#[cfg(target_os = "macos")]
static TRASHED: std::sync::Mutex<Vec<(std::path::PathBuf, std::path::PathBuf)>> =
    std::sync::Mutex::new(Vec::new());

/// Moves `path` to the Trash. Refused where there's none: Windows would delete a file on a
/// network or removable drive for good, and elsewhere a disk with no Trash makes the move fail.
pub fn to_trash(path: &Path) -> Result<(), String> {
    #[cfg(windows)]
    {
        let fixed = super::drives::list_drives().into_iter().any(|d| {
            d.kind == "fixed"
                && path
                    .to_string_lossy()
                    .to_ascii_uppercase()
                    .starts_with(&d.root.to_ascii_uppercase())
        });
        if !fixed {
            return Err(format!(
                "{} is not on a fixed disk, which has no Recycle Bin",
                path.display()
            ));
        }
    }
    #[cfg(target_os = "macos")]
    {
        // NSFileManager, not the Finder through AppleScript, which a daemon can't answer prompts
        // for; it also says where the item went.
        use objc2_foundation::{NSFileManager, NSString, NSURL};
        let url = NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()));
        let mut went = None;
        NSFileManager::defaultManager()
            .trashItemAtURL_resultingItemURL_error(&url, Some(&mut went))
            .map_err(|e| {
                format!(
                    "could not move {} to the Trash: {}",
                    path.display(),
                    e.localizedDescription()
                )
            })?;
        if let Some(at) = went.and_then(|u| u.path()) {
            if let Ok(mut t) = TRASHED.lock() {
                t.push((path.to_path_buf(), std::path::PathBuf::from(at.to_string())));
            }
        }
        Ok(())
    }
    #[cfg(not(target_os = "macos"))]
    trash::delete(path).map_err(|e| format!("could not move {} to the Trash: {e}", path.display()))
}

/// Puts the item last moved to the Trash from `path` back there.
pub fn put_back(path: &Path) -> Result<(), String> {
    if path.symlink_metadata().is_ok() {
        return Err(format!("something is at {} again", path.display()));
    }
    #[cfg(target_os = "macos")]
    {
        let mut t = TRASHED.lock().map_err(|e| e.to_string())?;
        let i = t
            .iter()
            .rposition(|(from, _)| from == path)
            .ok_or_else(|| format!("{} wasn't moved to the Trash by this fsd", path.display()))?;
        let at = t[i].1.clone();
        std::fs::rename(&at, path)
            .map_err(|e| format!("could not take {} out of the Trash: {e}", path.display()))?;
        t.remove(i);
        Ok(())
    }
    #[cfg(not(target_os = "macos"))]
    {
        let items = trash::os_limited::list().map_err(|e| e.to_string())?;
        let last = items
            .into_iter()
            .filter(|i| i.original_parent.join(&i.name) == path)
            .max_by_key(|i| i.time_deleted)
            .ok_or_else(|| format!("{} isn't in the Trash any more", path.display()))?;
        trash::os_limited::restore_all([last])
            .map_err(|e| format!("could not take {} out of the Trash: {e}", path.display()))
    }
}
