//! Which physical disk a watch path is on, so a full crawl reads different
//! disks at once but one disk's roots one after another: two walks or file
//! table reads on one spinning disk lose more to seeking than they gain.
//!
//! Only Windows says which disk a volume is on (here, without administrator
//! rights). Elsewhere, and for a root whose disk can't be told, the roots
//! share one group and are crawled in turn, as before.

use std::path::PathBuf;

/// `roots` as groups of indices, one group per disk: each group in the order
/// the roots were given, the groups in the order of their first root.
pub fn by_disk(roots: &[PathBuf]) -> Vec<Vec<usize>> {
    group(roots.iter().map(|r| disk_of(r)))
}

/// Groups positions by key; every `None` goes in one group of its own.
fn group(keys: impl Iterator<Item = Option<u32>>) -> Vec<Vec<usize>> {
    let mut groups: Vec<(Option<u32>, Vec<usize>)> = Vec::new();
    for (i, key) in keys.enumerate() {
        match groups.iter_mut().find(|(k, _)| *k == key) {
            Some((_, g)) => g.push(i),
            None => groups.push((key, vec![i])),
        }
    }
    groups.into_iter().map(|(_, g)| g).collect()
}

#[cfg(windows)]
fn disk_of(path: &std::path::Path) -> Option<u32> {
    use std::os::windows::ffi::OsStrExt;
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::Storage::FileSystem::{
        CreateFileW, GetVolumePathNameW, FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_DELETE,
        FILE_SHARE_READ, FILE_SHARE_WRITE, IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS, OPEN_EXISTING,
    };
    use windows::Win32::System::Ioctl::VOLUME_DISK_EXTENTS;
    use windows::Win32::System::IO::DeviceIoControl;

    let wide =
        |s: &std::ffi::OsStr| -> Vec<u16> { s.encode_wide().chain(std::iter::once(0)).collect() };
    let w = wide(path.as_os_str());
    let mut buf = [0u16; 1024];
    // SAFETY: `w` is NUL-terminated and outlives the call; `buf` is a valid
    // output slice.
    unsafe { GetVolumePathNameW(PCWSTR(w.as_ptr()), &mut buf) }.ok()?;
    let n = buf.iter().position(|&c| c == 0)?;
    let volume = String::from_utf16_lossy(&buf[..n]);
    // `C:\` -> `\\.\C:`, a mount point's path likewise.
    let device = wide(std::ffi::OsStr::new(&format!(
        r"\\.\{}",
        volume.trim_end_matches('\\')
    )));
    // Asking for no access is enough for the extents, and needs no
    // administrator rights.
    // SAFETY: `device` is NUL-terminated and outlives the call.
    let h = unsafe {
        CreateFileW(
            PCWSTR(device.as_ptr()),
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            None,
            OPEN_EXISTING,
            FILE_FLAGS_AND_ATTRIBUTES(0),
            None,
        )
    }
    .ok()?;
    let mut out = VOLUME_DISK_EXTENTS::default();
    let mut got = 0u32;
    // SAFETY: `out` is a valid output buffer of the size passed. A volume
    // over several disks fails with ERROR_MORE_DATA, and is taken as one
    // whose disk can't be told.
    let asked = unsafe {
        DeviceIoControl(
            h,
            IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS,
            None,
            0,
            Some((&raw mut out).cast()),
            size_of::<VOLUME_DISK_EXTENTS>() as u32,
            Some(&mut got),
            None,
        )
    };
    // SAFETY: the handle came from a successful open and is closed only here.
    unsafe {
        let _ = CloseHandle(h);
    }
    asked.ok()?;
    (out.NumberOfDiskExtents == 1).then_some(out.Extents[0].DiskNumber)
}

#[cfg(not(windows))]
fn disk_of(_: &std::path::Path) -> Option<u32> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roots_on_one_disk_go_together_in_order() {
        let keys = [Some(3), Some(0), Some(3), None, Some(1), None, Some(0)];
        assert_eq!(
            group(keys.into_iter()),
            [vec![0, 2], vec![1, 6], vec![3, 5], vec![4]]
        );
    }

    #[test]
    fn roots_whose_disk_is_unknown_share_one_group() {
        assert_eq!(group([None, None].into_iter()), [vec![0, 1]]);
        assert!(group(std::iter::empty()).is_empty());
    }

    #[cfg(windows)]
    #[test]
    fn the_system_drive_is_on_a_disk() {
        let root = PathBuf::from(std::env::var("SystemDrive").unwrap_or("C:".into()) + "\\");
        assert!(disk_of(&root).is_some(), "no disk for {}", root.display());
    }
}
