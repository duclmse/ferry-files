//! Files on any device, as the UIs work on them: copies of phone files for the computer's apps,
//! removing a whole folder (each file backed up), finding files by name and packing them in a ZIP.

pub mod convert;
pub mod find;
pub mod pack;
pub mod pasted;
pub mod picture;
pub mod speed_test;
pub mod tags;
pub mod web;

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
    // A file in an archive is copied out, as a phone's is.
    if mac && !crate::inside::is_inside(path) {
        return Ok(crate::platform::native(path));
    }
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (dev.key(), path).hash(&mut h);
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

/// Puts `file`, made on the computer of the file at `path` on `dev`, beside that one as `name`,
/// never over a file already there ("x (2).zip" then). Its path.
pub fn put_beside(
    dev: &Device,
    path: &str,
    name: &str,
    file: &std::path::Path,
) -> Result<String, String> {
    let dir = device::dirname(path);
    let name = crate::preview::archive::packed::untaken(name, |name| {
        let there = dev.stat(&device::join(&dir, name));
        Ok(there.map_err(|e| e.to_string())?.is_some())
    })?;
    let to = device::join(&dir, &name);
    dev.write_from(&to, file, None, true)
        .map_err(|e| format!("Couldn't save {name}: {e}"))?;
    Ok(to)
}

/// Copies files on the computer into `dir` on a device (Upload). A file already there is
/// replaced, its old version backed up first, as `Device::write_from` does. One line per file.
pub fn upload(dev: &Device, dir: &str, files: &[std::path::PathBuf]) -> Vec<String> {
    files
        .iter()
        .map(|local| {
            let name = local
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let target = device::join(dir, &name);
            match dev.write_whole(&target, local, None, false, false) {
                Ok(r) if r.backup.is_some() => format!("{name}: replaced (old version backed up)"),
                Ok(_) => format!("{name}: uploaded"),
                Err(e) => format!("{name}: {e}"),
            }
        })
        .collect()
}

/// Copies a device's file to `dest` on the computer (Download).
pub fn download(dev: &Device, path: &str, dest: &std::path::Path) -> Result<(), String> {
    dev.read_to(
        path,
        dest,
        &mut |_| {},
        &std::sync::atomic::AtomicBool::new(false),
    )
    .map(|_| ())
    .map_err(|e| e.to_string())
}

/// Where copies of phone files opened in the computer's apps go.
pub fn opened_dir() -> std::path::PathBuf {
    // The tests' copies go in a folder of their own, not among the user's (as backups do).
    if crate::platform::TESTING {
        return std::env::temp_dir().join("ferry-test-opened");
    }
    dirs::cache_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("ferry-files")
        .join("opened")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upload_and_download_go_through_the_device() {
        let dir = std::env::temp_dir().join(format!("ferry-files-updown-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("to")).unwrap();
        let from = dir.join("a.txt");
        std::fs::write(&from, b"hello").unwrap();
        let dev = Device::new(Box::new(crate::local::Local));
        let to = crate::platform::app_path(&dir.join("to"));
        let lines = upload(&dev, &to, std::slice::from_ref(&from));
        let back = dir.join("back.txt");
        let got = download(&dev, &device::join(&to, "a.txt"), &back);
        let read = std::fs::read(&back);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(lines, ["a.txt: uploaded"]);
        assert_eq!(got, Ok(()));
        assert_eq!(read.unwrap(), b"hello");
    }
}
