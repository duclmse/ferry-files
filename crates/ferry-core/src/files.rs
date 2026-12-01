//! Files on any device, as the UIs work on them: copies of phone files for the computer's apps,
//! removing a whole folder (each file backed up) and finding files by name.

pub mod find;

use crate::device::{self, Device};

/// Removes a file, or a folder with everything in it: each file backed up, like any delete, then
/// the folders, deepest first. Used to undo a copy. Stops at the first error.
pub fn remove_all(dev: &Device, path: &str) -> Result<u32, String> {
    let Some(st) = dev.stat(path).map_err(|e| e.to_string())? else {
        return Err(format!("{path} isn't there any more."));
    };
    let mut backups = 0;
    if st.dir {
        for e in dev.listdir(path).map_err(|e| e.to_string())? {
            backups += remove_all(dev, &e.path)?;
        }
    }
    if dev.remove(path).map_err(|e| e.to_string())?.is_some() {
        backups += 1;
    }
    Ok(backups)
}

/// The file as a path on the computer: itself for the computer's files; device files are copied to
/// the app's cache first (`files::opened_dir`), so changes made to them don't go back to the device.
pub fn local_copy(dev: &Device, mac: bool, path: &str) -> Result<std::path::PathBuf, String> {
    if mac {
        return Ok(crate::platform::native(path));
    }
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (dev.label(), path).hash(&mut h);
    // One folder per device and path, so files with the same name don't overwrite each other.
    let dir = opened_dir().join(format!("{:016x}", h.finish()));
    std::fs::create_dir_all(&dir).map_err(|e| format!("Can't create {}: {e}", dir.display()))?;
    let local = dir.join(device::basename(path));
    dev.read_to(
        path,
        &local,
        &mut |_| {},
        &std::sync::atomic::AtomicBool::new(false),
    )
    .map_err(|e| e.to_string())?;
    Ok(local)
}

/// Where copies of phone files opened in the computer's apps go.
pub fn opened_dir() -> std::path::PathBuf {
    dirs::cache_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("ferry-files")
        .join("opened")
}
