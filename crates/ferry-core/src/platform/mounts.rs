//! The computer's drives and mounts: what is mounted and where, free space, file systems, ejecting.

use super::*;

/// Follows disks and shares being mounted and unmounted: `changed` runs, on a thread of its own,
/// after each. macOS tells when /Volumes changes (kqueue), Linux when the mount table does (poll
/// on /proc/self/mountinfo); on Windows the drive letters in use are compared every 2 s, a call
/// that asks no drive anything. False where that can't be followed.
pub fn watch_mounts(changed: impl Fn() + Send + 'static) -> bool {
    #[cfg(target_os = "macos")]
    {
        let Ok(dir) = std::ffi::CString::new("/Volumes") else {
            return false;
        };
        // SAFETY: plain system calls on descriptors opened here; the event is filled in before use.
        unsafe {
            let fd = libc::open(dir.as_ptr(), libc::O_EVTONLY);
            if fd < 0 {
                return false;
            }
            let kq = libc::kqueue();
            if kq < 0 {
                libc::close(fd);
                return false;
            }
            let mut ev: libc::kevent = std::mem::zeroed();
            ev.ident = fd as usize;
            ev.filter = libc::EVFILT_VNODE;
            ev.flags = libc::EV_ADD | libc::EV_CLEAR;
            ev.fflags = libc::NOTE_WRITE;
            if libc::kevent(kq, &ev, 1, std::ptr::null_mut(), 0, std::ptr::null()) < 0 {
                libc::close(kq);
                libc::close(fd);
                return false;
            }
            std::thread::Builder::new()
                .name("mount-watch".into())
                .spawn(move || {
                    loop {
                        let mut got: libc::kevent = std::mem::zeroed();
                        let n =
                            libc::kevent(kq, std::ptr::null(), 0, &mut got, 1, std::ptr::null());
                        if n > 0 {
                            changed();
                        } else if n < 0
                            && std::io::Error::last_os_error().kind()
                                != std::io::ErrorKind::Interrupted
                        {
                            break;
                        }
                    }
                })
                .is_ok()
        }
    }
    #[cfg(target_os = "linux")]
    {
        use std::os::fd::AsRawFd;
        let Ok(table) = std::fs::File::open("/proc/self/mountinfo") else {
            return false;
        };
        std::thread::Builder::new()
            .name("mount-watch".into())
            .spawn(move || {
                loop {
                    let mut p = libc::pollfd {
                        fd: table.as_raw_fd(),
                        events: libc::POLLPRI,
                        revents: 0,
                    };
                    // SAFETY: one pollfd for a file this thread keeps open.
                    let n = unsafe { libc::poll(&mut p, 1, -1) };
                    if n > 0 && p.revents & (libc::POLLPRI | libc::POLLERR) != 0 {
                        changed();
                    } else if n < 0
                        && std::io::Error::last_os_error().kind() != std::io::ErrorKind::Interrupted
                    {
                        break;
                    }
                }
            })
            .is_ok()
    }
    #[cfg(windows)]
    {
        use windows::Win32::Storage::FileSystem::GetLogicalDrives;
        std::thread::Builder::new()
            .name("mount-watch".into())
            .spawn(move || {
                let mut last = unsafe { GetLogicalDrives() };
                loop {
                    std::thread::sleep(std::time::Duration::from_secs(2));
                    let now = unsafe { GetLogicalDrives() };
                    if now != last {
                        last = now;
                        changed();
                    }
                }
            })
            .is_ok()
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
    {
        let _ = changed;
        false
    }
}

/// The disks, as (name, app path), in the order of their paths (drive letters on Windows). On
/// Windows every drive, C: too; elsewhere those other than the one the system is on (USB drives,
/// SD cards, disk images). Network shares aren't disks: they're under Servers, with Unmount.
pub fn drives() -> Vec<(String, String)> {
    let mut out = drives_here();
    let net: Vec<String> = net_mounted().into_iter().map(|(_, at)| at).collect();
    out.retain(|(_, at)| !net.contains(at));
    out.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(&b.0)));
    out
}

/// The drives, "C:" and so on, on Windows; nothing elsewhere. The letters in use come from
/// GetLogicalDrives, where each of the 26 was tried in turn. Only a removable or optical drive is
/// looked into, to leave out a card reader or disc drive with nothing in it; a network drive
/// isn't, as one that's not connected held the listing up for seconds (it fails when opened).
pub fn drive_letters() -> Vec<String> {
    #[cfg(windows)]
    {
        use windows::Win32::Storage::FileSystem::{GetDriveTypeW, GetLogicalDrives};
        // GetDriveTypeW's documented return values.
        const DRIVE_NO_ROOT_DIR: u32 = 1;
        const DRIVE_REMOVABLE: u32 = 2;
        const DRIVE_CDROM: u32 = 5;
        let used = unsafe { GetLogicalDrives() };
        (0..26u8)
            .filter(|i| used & (1 << i) != 0)
            .map(|i| format!("{}:", (b'A' + i) as char))
            .filter(|d| {
                let root: Vec<u16> = format!("{d}\\").encode_utf16().chain([0]).collect();
                match unsafe { GetDriveTypeW(windows::core::PCWSTR(root.as_ptr())) } {
                    DRIVE_NO_ROOT_DIR => false,
                    DRIVE_REMOVABLE | DRIVE_CDROM => Path::new(&format!("{d}\\")).is_dir(),
                    _ => true,
                }
            })
            .collect()
    }
    #[cfg(not(windows))]
    {
        vec![]
    }
}

/// Every drive of this PC's own, as native paths ("C:\\"), for fsd to index by default: the
/// disks, inside it or on USB, and removable drives. Network and optical drives are left out.
/// One that's away is offline to fsd, not an error, and caught up when it's back. Only on
/// Windows; empty elsewhere.
pub fn fixed_drives() -> Vec<PathBuf> {
    #[cfg(windows)]
    {
        use windows::Win32::Storage::FileSystem::GetDriveTypeW;
        // GetDriveTypeW's documented return values for a removable drive and a fixed disk.
        const DRIVE_REMOVABLE: u32 = 2;
        const DRIVE_FIXED: u32 = 3;
        (b'A'..=b'Z')
            .map(|c| format!("{}:", c as char))
            .filter(|d| {
                let root: Vec<u16> = format!("{d}\\").encode_utf16().chain([0]).collect();
                let kind = unsafe { GetDriveTypeW(windows::core::PCWSTR(root.as_ptr())) };
                kind == DRIVE_FIXED || kind == DRIVE_REMOVABLE
            })
            .map(|d| PathBuf::from(format!("{d}\\")))
            .collect()
    }
    #[cfg(not(windows))]
    {
        vec![]
    }
}

/// Whether the disk at app path `path` (one of `drives()`) can be ejected: on Windows a
/// removable or optical drive, or a disk on USB, FireWire or an SD card reader (not one inside
/// the computer); elsewhere every disk `drives()` lists.
pub fn ejectable(path: &str) -> bool {
    is_drive(path) && external_drive(path.trim_start_matches('/'))
}

/// Elsewhere every disk `drives()` lists is one plugged in: the system's own isn't listed.
#[cfg(not(windows))]
fn external_drive(_: &str) -> bool {
    true
}

/// Whether drive `d` ("E:") can be taken out: GetDriveTypeW says removable or optical, or the
/// disk's bus (IOCTL_STORAGE_QUERY_PROPERTY) is USB, FireWire, SD or MMC.
#[cfg(windows)]
pub(super) fn external_drive(d: &str) -> bool {
    use windows::Win32::Storage::FileSystem::{
        BusType1394, BusTypeMmc, BusTypeSd, BusTypeUsb, GetDriveTypeW,
    };
    use windows::Win32::System::Ioctl::{STORAGE_DEVICE_DESCRIPTOR, StorageDeviceProperty};
    // GetDriveTypeW's documented return values.
    const DRIVE_REMOVABLE: u32 = 2;
    const DRIVE_CDROM: u32 = 5;
    let root: Vec<u16> = format!("{d}\\").encode_utf16().chain([0]).collect();
    let kind = unsafe { GetDriveTypeW(windows::core::PCWSTR(root.as_ptr())) };
    if kind == DRIVE_REMOVABLE || kind == DRIVE_CDROM {
        return true;
    }
    // The descriptor is followed by its strings; only its fixed part is read.
    disk_says::<STORAGE_DEVICE_DESCRIPTOR>(d, StorageDeviceProperty).is_some_and(|(desc, got)| {
        got >= std::mem::offset_of!(STORAGE_DEVICE_DESCRIPTOR, RawPropertiesLength)
            && [BusTypeUsb, BusType1394, BusTypeSd, BusTypeMmc].contains(&desc.BusType)
    })
}

/// What the disk of drive `d` ("E:") says of `property` (IOCTL_STORAGE_QUERY_PROPERTY), and how
/// many of `T`'s bytes it filled in. `T` is the property's descriptor, as Windows lays it out.
#[cfg(windows)]
pub(super) fn disk_says<T: Default>(
    d: &str,
    property: windows::Win32::System::Ioctl::STORAGE_PROPERTY_ID,
) -> Option<(T, usize)> {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::Storage::FileSystem::{
        CreateFileW, FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
    };
    use windows::Win32::System::IO::DeviceIoControl;
    use windows::Win32::System::Ioctl::{
        IOCTL_STORAGE_QUERY_PROPERTY, PropertyStandardQuery, STORAGE_PROPERTY_QUERY,
    };
    // The volume, opened with no access rights: enough to ask about its disk, without admin.
    let volume: Vec<u16> = format!("\\\\.\\{d}").encode_utf16().chain([0]).collect();
    let h = unsafe {
        CreateFileW(
            windows::core::PCWSTR(volume.as_ptr()),
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            None,
            OPEN_EXISTING,
            FILE_FLAGS_AND_ATTRIBUTES(0),
            None,
        )
    }
    .ok()?;
    let query = STORAGE_PROPERTY_QUERY {
        PropertyId: property,
        QueryType: PropertyStandardQuery,
        AdditionalParameters: [0],
    };
    let mut desc = T::default();
    let mut got = 0u32;
    let asked = unsafe {
        DeviceIoControl(
            h,
            IOCTL_STORAGE_QUERY_PROPERTY,
            Some(&query as *const _ as *const std::ffi::c_void),
            std::mem::size_of::<STORAGE_PROPERTY_QUERY>() as u32,
            Some(&mut desc as *mut _ as *mut std::ffi::c_void),
            std::mem::size_of::<T>() as u32,
            Some(&mut got),
            None,
        )
    };
    unsafe {
        let _ = CloseHandle(h);
    }
    asked.is_ok().then_some((desc, got as usize))
}

/// The largest file the disk holding app path `dir` can take, when it's smaller than files can
/// be: 4 GB less a byte on FAT (FAT32, as many USB sticks and SD cards come).
pub fn max_file_size(dir: &str) -> Option<u64> {
    let fs = fs_type(dir)?.to_ascii_lowercase();
    ["fat", "fat12", "fat16", "fat32", "vfat", "msdos"]
        .contains(&fs.as_str())
        .then_some(u32::MAX as u64)
}

/// The file system of the disk holding app path `dir`: "NTFS", "FAT32", "exFAT" on Windows;
/// "apfs", "msdos", "exfat" on macOS; "ext4", "vfat", "exfat" on Linux.
pub(super) fn fs_type(dir: &str) -> Option<String> {
    #[cfg(windows)]
    {
        use windows::Win32::Storage::FileSystem::GetVolumeInformationW;
        let d = dir
            .trim_start_matches('/')
            .get(..2)
            .filter(|d| d.ends_with(':'))?;
        let root: Vec<u16> = format!("{d}\\").encode_utf16().chain([0]).collect();
        let mut name = [0u16; 64];
        unsafe {
            GetVolumeInformationW(
                windows::core::PCWSTR(root.as_ptr()),
                None,
                None,
                None,
                None,
                Some(&mut name),
            )
        }
        .ok()?;
        let len = name.iter().position(|&c| c == 0).unwrap_or(0);
        Some(String::from_utf16_lossy(&name[..len]))
    }
    #[cfg(target_os = "macos")]
    {
        let out = command("mount").output().ok()?;
        fs_in_mount(&String::from_utf8_lossy(&out.stdout), dir)
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let text = std::fs::read_to_string("/proc/self/mounts").ok()?;
        mounts_typed(&text)
            .into_iter()
            .filter(|(_, at, _)| holds(at, dir))
            .max_by_key(|(_, at, _)| at.len())
            .map(|(_, _, t)| t)
    }
}

/// Whether mount point `at` holds `dir`.
#[cfg(any(unix, test))]
pub(super) fn holds(at: &str, dir: &str) -> bool {
    let at = at.trim_end_matches('/');
    at.is_empty() || dir == at || dir.starts_with(&format!("{at}/"))
}

/// The file system type of the mount holding `dir`, from macOS's `mount` output:
/// "/dev/disk4s1 on /Volumes/STICK (msdos, local, nodev, nosuid, noowners)".
#[cfg(any(target_os = "macos", test))]
pub(super) fn fs_in_mount(out: &str, dir: &str) -> Option<String> {
    out.lines()
        .filter_map(|l| {
            let (_, rest) = l.split_once(" on ")?;
            let (at, opts) = rest.rsplit_once(" (")?;
            Some((
                at.to_string(),
                opts.split([',', ')']).next()?.trim().to_string(),
            ))
        })
        .filter(|(at, _)| holds(at, dir))
        .max_by_key(|(at, _)| at.len())
        .map(|(_, t)| t)
}

#[cfg(target_os = "macos")]
pub(super) fn drives_here() -> Vec<(String, String)> {
    let root = std::fs::canonicalize("/").ok();
    std::fs::read_dir("/Volumes")
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') || name.starts_with("com.apple.") {
                return None;
            }
            let path = e.path();
            // The startup disk shows in /Volumes as a link to "/".
            if std::fs::canonicalize(&path).ok() == root || !path.is_dir() {
                return None;
            }
            Some((name, path.display().to_string()))
        })
        .collect()
}

/// What's mounted under /media, /run/media or /mnt (where desktops and people put removable
/// disks), from /proc/self/mounts.
#[cfg(all(unix, not(target_os = "macos")))]
pub(super) fn drives_here() -> Vec<(String, String)> {
    let text = std::fs::read_to_string("/proc/self/mounts").unwrap_or_default();
    mounts(&text)
        .into_iter()
        .filter(|(_, at)| {
            ["/media/", "/run/media/", "/mnt/"]
                .iter()
                .any(|p| at.starts_with(p))
        })
        .filter(|(_, at)| Path::new(at).is_dir())
        .map(|(_, at)| (crate::device::basename(&at).to_string(), at))
        .collect()
}

/// (device, mount point) of each line of /proc/mounts.
#[cfg(all(unix, not(target_os = "macos")))]
pub fn mounts(text: &str) -> Vec<(String, String)> {
    mounts_typed(text)
        .into_iter()
        .map(|(dev, at, _)| (dev, at))
        .collect()
}

/// (device, mount point, file system type) of each line of /proc/mounts, whose spaces and such
/// are written `\040`.
#[cfg(any(all(unix, not(target_os = "macos")), test))]
pub fn mounts_typed(text: &str) -> Vec<(String, String, String)> {
    fn unescape(s: &str) -> String {
        let b = s.as_bytes();
        let mut out = Vec::with_capacity(b.len());
        let mut i = 0;
        while i < b.len() {
            if b[i] == b'\\'
                && i + 3 < b.len()
                && b[i + 1..i + 4].iter().all(|c| (b'0'..=b'7').contains(c))
            {
                out.push((b[i + 1] - b'0') * 64 + (b[i + 2] - b'0') * 8 + (b[i + 3] - b'0'));
                i += 4;
            } else {
                out.push(b[i]);
                i += 1;
            }
        }
        String::from_utf8_lossy(&out).into_owned()
    }
    text.lines()
        .filter_map(|l| {
            let mut f = l.split(' ');
            Some((
                unescape(f.next()?),
                unescape(f.next()?),
                f.next().unwrap_or_default().to_string(),
            ))
        })
        .collect()
}

/// Every drive (a card reader without a card isn't one), named like File Explorer does:
/// "USB stick (E:)", "Local Disk (C:)".
#[cfg(windows)]
pub(super) fn drives_here() -> Vec<(String, String)> {
    use windows::Win32::Storage::FileSystem::{
        GetDriveTypeW, GetLogicalDrives, GetVolumeInformationW,
    };
    // GetDriveTypeW's documented return value for a network drive.
    const DRIVE_REMOTE: u32 = 4;
    let mask = unsafe { GetLogicalDrives() };
    let remote = |d: &str| {
        let root: Vec<u16> = format!("{d}\\").encode_utf16().chain([0]).collect();
        unsafe { GetDriveTypeW(windows::core::PCWSTR(root.as_ptr())) == DRIVE_REMOTE }
    };
    (0..26u8)
        .filter(|i| mask & (1 << i) != 0)
        .map(|i| format!("{}:", (b'A' + i) as char))
        .map(|d| {
            let r = remote(&d);
            (d, r)
        })
        // A network drive isn't looked into: one not connected held the list up for seconds.
        .filter(|(d, remote)| *remote || Path::new(&format!("{d}\\")).is_dir())
        .map(|(d, remote)| {
            if remote {
                return (format!("Network Drive ({d})"), format!("/{d}"));
            }
            let root: Vec<u16> = format!("{d}\\").encode_utf16().chain([0]).collect();
            let mut label = [0u16; 261];
            let ok = unsafe {
                GetVolumeInformationW(
                    windows::core::PCWSTR(root.as_ptr()),
                    Some(&mut label),
                    None,
                    None,
                    None,
                    None,
                )
            }
            .is_ok();
            let len = label.iter().position(|&c| c == 0).unwrap_or(0);
            let label = if ok {
                String::from_utf16_lossy(&label[..len])
            } else {
                String::new()
            };
            let name = if !label.is_empty() {
                format!("{label} ({d})")
            } else if fixed_disk(Path::new(&d)) {
                format!("Local Disk ({d})")
            } else {
                format!("Drive ({d})")
            };
            (name, format!("/{d}"))
        })
        .collect()
}

/// Free and total bytes of the disk holding the folder at app path `dir`.
pub fn free_space(dir: &str) -> Option<(u64, u64)> {
    #[cfg(windows)]
    {
        use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
        let path: Vec<u16> = native(dir)
            .as_os_str()
            .to_string_lossy()
            .encode_utf16()
            .chain([0])
            .collect();
        let (mut free, mut total) = (0u64, 0u64);
        unsafe {
            GetDiskFreeSpaceExW(
                windows::core::PCWSTR(path.as_ptr()),
                Some(&mut free),
                Some(&mut total),
                None,
            )
        }
        .ok()?;
        Some((free, total))
    }
    #[cfg(not(windows))]
    {
        // -P: one line per disk however long its name, the same on macOS and Linux.
        let out = command("df").args(["-Pk", dir]).output().ok()?;
        parse_df(&String::from_utf8_lossy(&out.stdout))
    }
}

/// The second line of `df -Pk` (or of adb's `df -k`): name, 1K-blocks, used, available, ...
pub fn parse_df(out: &str) -> Option<(u64, u64)> {
    let line = out.lines().nth(1)?;
    let cols: Vec<&str> = line.split_whitespace().collect();
    let total: u64 = cols.get(1)?.parse().ok()?;
    let free: u64 = cols.get(3)?.parse().ok()?;
    Some((free * 1024, total * 1024))
}

/// Whether `path` is one of `drives()`.
pub(super) fn is_drive(path: &str) -> bool {
    drives().iter().any(|(_, p)| p == path)
}

/// Ejects a disk from `drives()` (its app path) that's `ejectable`.
pub fn eject(path: &str) -> Result<(), String> {
    if !ejectable(path) {
        return Err(format!("{path} isn't a disk that can be ejected."));
    }
    let name = crate::device::basename(path).to_string();
    let failed = |why: String| {
        let why = if why.trim().is_empty() {
            "the disk is in use".to_string()
        } else {
            why.trim().to_string()
        };
        Err(format!(
            "Couldn't eject {name}: {why}. Close files open on it and try again."
        ))
    };
    #[cfg(target_os = "macos")]
    {
        let out = command("diskutil")
            .args(["eject", path])
            .output()
            .map_err(|e| format!("Can't run diskutil: {e}"))?;
        if out.status.success() {
            Ok(())
        } else {
            failed(String::from_utf8_lossy(&out.stderr).into_owned())
        }
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        // udisks (what desktops mount removable disks with) unmounts it, then powers the
        // disk off where it can; without it, `umount`, which works for disks in /etc/fstab.
        let text = std::fs::read_to_string("/proc/self/mounts").unwrap_or_default();
        let dev = mounts(&text)
            .into_iter()
            .find(|(_, at)| at == path)
            .map(|(d, _)| d);
        let unmounted = match &dev {
            Some(dev) => command("udisksctl").args(["unmount", "-b", dev]).output(),
            None => command("umount").arg(path).output(),
        };
        let out = match unmounted {
            Ok(out) => out,
            Err(_) => command("umount")
                .arg(path)
                .output()
                .map_err(|e| format!("Can't run umount: {e}"))?,
        };
        if !out.status.success() {
            return failed(String::from_utf8_lossy(&out.stderr).into_owned());
        }
        if let Some(dev) = dev {
            let _ = command("udisksctl")
                .args(["power-off", "-b", &dev])
                .output();
        }
        Ok(())
    }
    #[cfg(windows)]
    {
        // File Explorer's own Eject, through the shell.
        let drive = path.trim_start_matches('/');
        let script = format!(
            "(New-Object -ComObject Shell.Application).Namespace(17).ParseName('{drive}').InvokeVerb('Eject')"
        );
        let out = command("powershell")
            .args(["-NoProfile", "-NonInteractive", "-Command", &script])
            .output()
            .map_err(|e| format!("Can't run PowerShell: {e}"))?;
        if !out.status.success() {
            return failed(String::from_utf8_lossy(&out.stderr).into_owned());
        }
        // The verb doesn't say whether it worked: the drive going away does.
        for _ in 0..20 {
            if !Path::new(&format!("{drive}\\")).exists() {
                return Ok(());
            }
            std::thread::sleep(std::time::Duration::from_millis(250));
        }
        failed(String::new())
    }
}
