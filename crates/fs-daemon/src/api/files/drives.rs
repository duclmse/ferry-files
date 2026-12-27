//! The computer's drives: `GET /fs/drives` and gRPC's `ListDrives`.

use serde::Serialize;

#[derive(Serialize)]
pub struct DriveInfo {
    pub letter: String,
    pub root: String,
    pub kind: &'static str,
    pub label: Option<String>,
    pub total_bytes: Option<u64>,
    pub free_bytes: Option<u64>,
}

#[cfg(windows)]
pub fn list_drives() -> Vec<DriveInfo> {
    use windows::{
        Win32::Storage::FileSystem::{
            GetDiskFreeSpaceExW, GetDriveTypeW, GetLogicalDrives, GetVolumeInformationW,
        },
        core::PCWSTR,
    };

    const DRIVE_REMOVABLE: u32 = 2;
    const DRIVE_FIXED: u32 = 3;
    const DRIVE_REMOTE: u32 = 4;
    const DRIVE_CDROM: u32 = 5;
    const DRIVE_RAMDISK: u32 = 6;

    let mask = unsafe { GetLogicalDrives() };
    let mut out = Vec::new();

    for bit in 0u32..26 {
        if mask & (1 << bit) == 0 {
            continue;
        }
        let letter = (b'A' + bit as u8) as char;
        let root_str = format!("{letter}:\\");
        let root_wide: Vec<u16> = root_str.encode_utf16().chain(std::iter::once(0)).collect();
        let root_pcwstr = PCWSTR(root_wide.as_ptr());

        let kind = match unsafe { GetDriveTypeW(root_pcwstr) } {
            DRIVE_FIXED => "fixed",
            DRIVE_REMOVABLE => "removable",
            DRIVE_REMOTE => "network",
            DRIVE_CDROM => "cdrom",
            DRIVE_RAMDISK => "ramdisk",
            _ => "unknown",
        };

        // Volume label (may fail for empty optical drives, etc.)
        let mut label_buf = vec![0u16; 256];
        let label = unsafe {
            GetVolumeInformationW(root_pcwstr, Some(&mut label_buf), None, None, None, None)
        }
        .ok()
        .and_then(|_| {
            let len = label_buf.iter().position(|&c| c == 0).unwrap_or(0);
            String::from_utf16(&label_buf[..len]).ok()
        })
        .filter(|s| !s.is_empty());

        // Disk space (may fail for ejected media)
        let mut total = 0u64;
        let mut free = 0u64;
        let space_ok =
            unsafe { GetDiskFreeSpaceExW(root_pcwstr, None, Some(&mut total), Some(&mut free)) }
                .is_ok();

        out.push(DriveInfo {
            letter: format!("{letter}:"),
            root: root_str,
            kind,
            label,
            total_bytes: space_ok.then_some(total),
            free_bytes: space_ok.then_some(free),
        });
    }
    out
}

#[cfg(not(windows))]
pub fn list_drives() -> Vec<DriveInfo> {
    vec![]
}

/// The free and whole size of the disk `path` is on; None when the system doesn't say.
#[cfg(all(windows, feature = "grpc"))]
pub fn space_at(path: &std::path::Path) -> Option<(u64, u64)> {
    use windows::{Win32::Storage::FileSystem::GetDiskFreeSpaceExW, core::HSTRING};
    let (mut free, mut total) = (0u64, 0u64);
    // SAFETY: the path is a NUL-terminated wide string and the numbers outlive the call.
    unsafe {
        GetDiskFreeSpaceExW(
            &HSTRING::from(path.as_os_str()),
            Some(&mut free),
            Some(&mut total),
            None,
        )
    }
    .ok()?;
    (total > 0).then_some((free, total))
}

/// The free and whole size of the disk `path` is on; None when the system doesn't say.
#[cfg(all(unix, feature = "grpc"))]
#[allow(clippy::unnecessary_cast)] // As in `list_volumes`.
pub fn space_at(path: &std::path::Path) -> Option<(u64, u64)> {
    let st = nix::sys::statvfs::statvfs(path).ok()?;
    let unit = st.fragment_size() as u64;
    let total = st.blocks() as u64 * unit;
    (total > 0).then(|| (st.blocks_available() as u64 * unit, total))
}

/// A disk and its space: `GET /fs/volumes` and gRPC's `ListVolumes`.
#[derive(Serialize, Debug, PartialEq)]
pub struct VolumeInfo {
    /// The folder it starts at: "C:\\" on Windows.
    pub path: String,
    pub name: String,
    pub total_bytes: u64,
    pub free_bytes: u64,
}

/// Windows' drives that have room.
#[cfg(windows)]
pub fn list_volumes(_watch_paths: &[std::path::PathBuf]) -> Vec<VolumeInfo> {
    list_drives()
        .into_iter()
        .filter_map(|d| {
            Some(VolumeInfo {
                name: d.label.clone().unwrap_or_else(|| d.letter.clone()),
                path: d.root,
                total_bytes: d.total_bytes.filter(|t| *t > 0)?,
                free_bytes: d.free_bytes?,
            })
        })
        .collect()
}

/// The disks holding "/" and the watch paths, each once. A disk's folder is the highest one on
/// it above the path, as a client tells which disk a folder is on by its path: on macOS that's
/// "/Users" for a home folder (on the Data volume, firmlinked there), not its mount point.
#[cfg(unix)]
// statvfs's fields are u32 on some systems (macOS's block counts) and u64 on others.
#[allow(clippy::unnecessary_cast)]
pub fn list_volumes(watch_paths: &[std::path::PathBuf]) -> Vec<VolumeInfo> {
    use std::os::unix::fs::MetadataExt;
    let mut out: Vec<(u64, VolumeInfo)> = Vec::new();
    for p in
        std::iter::once(std::path::Path::new("/")).chain(watch_paths.iter().map(|p| p.as_path()))
    {
        let Ok(dev) = std::fs::metadata(p).map(|m| m.dev()) else {
            continue;
        };
        if out.iter().any(|(d, _)| *d == dev) {
            continue;
        }
        let mut top = p;
        while let Some(up) = top.parent() {
            match std::fs::metadata(up) {
                Ok(m) if m.dev() == dev => top = up,
                _ => break,
            }
        }
        let Ok(st) = nix::sys::statvfs::statvfs(top) else {
            continue;
        };
        let unit = st.fragment_size() as u64;
        let total = st.blocks() as u64 * unit;
        if total == 0 {
            continue;
        }
        let path = top.to_string_lossy().into_owned();
        out.push((
            dev,
            VolumeInfo {
                name: match top.file_name() {
                    Some(n) => n.to_string_lossy().into_owned(),
                    None => path.clone(),
                },
                path,
                total_bytes: total,
                // What a user may still write, as df shows it: the root's reserve left out.
                free_bytes: st.blocks_available() as u64 * unit,
            },
        ));
    }
    out.into_iter().map(|(_, v)| v).collect()
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn volumes_are_the_root_and_the_disks_of_watch_paths_once() {
        let here = std::env::temp_dir();
        let v = list_volumes(&[here.clone(), here.join("not-there"), "/".into()]);
        assert_eq!(v[0].path, "/");
        assert_eq!(v[0].name, "/");
        assert!(
            v.iter()
                .all(|v| v.total_bytes > 0 && v.free_bytes <= v.total_bytes)
        );
        let devs: Vec<u64> = v
            .iter()
            .map(|v| std::os::unix::fs::MetadataExt::dev(&std::fs::metadata(&v.path).unwrap()))
            .collect();
        assert!(
            devs.iter().enumerate().all(|(i, d)| !devs[..i].contains(d)),
            "{v:?}"
        );
        let here = here.canonicalize().unwrap();
        assert!(v.iter().any(|v| here.starts_with(&v.path)), "{v:?}");
    }
}
