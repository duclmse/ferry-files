//! Whether a disk takes several small files at once well, and how busy the computer is.

use super::*;

/// How many small files to copy at once between the disks holding `dirs` (app paths; one not made
/// yet counts as the folder it goes in). More than one only when every one of them is known to be
/// a solid-state disk inside the computer: a spinning disk is slower with several, and a network
/// or USB one often is. As many as the slowest of them takes.
pub fn copy_threads(dirs: &[String]) -> usize {
    let mut asked = std::collections::HashMap::new();
    let mut takes = |d: &String| {
        let mut p = native(d);
        while !p.exists() {
            if !p.pop() {
                return 1;
            }
        }
        disk_of(&p).map_or(1, |disk| {
            *asked.entry(disk).or_insert_with_key(|disk| {
                if solid_inside(disk).unwrap_or(false) {
                    solid_takes(disk)
                } else {
                    1
                }
            })
        })
    };
    dirs.iter().map(&mut takes).min().unwrap_or(1)
}

/// How many small files at once for a solid-state disk inside the computer.
const SOLID: usize = 4;

#[cfg(not(windows))]
fn solid_takes(_: &str) -> usize {
    SOLID
}

/// On Windows, where a copy writes every byte (NTFS can't share them as APFS does), an NVMe disk
/// gets a file for each processor thread, 16 at the most. rustyfiles, whose limits these are,
/// measured 10,000 small files on one at 9.5 s with 4 at once, 5.7 with 8 and 4.1 with 16.
/// `ops_bench --compare` measures Ferry's own.
#[cfg(windows)]
fn solid_takes(d: &str) -> usize {
    use windows::Win32::Storage::FileSystem::BusTypeNvme;
    use windows::Win32::System::Ioctl::{STORAGE_DEVICE_DESCRIPTOR, StorageDeviceProperty};
    // The descriptor is followed by its strings; only its fixed part is read.
    let nvme = disk_says::<STORAGE_DEVICE_DESCRIPTOR>(d, StorageDeviceProperty).is_some_and(
        |(desc, got)| {
            got >= std::mem::offset_of!(STORAGE_DEVICE_DESCRIPTOR, RawPropertiesLength)
                && desc.BusType == BusTypeNvme
        },
    );
    if nvme {
        std::thread::available_parallelism().map_or(SOLID, |n| n.get().clamp(SOLID, 16))
    } else {
        SOLID
    }
}

/// The time all the processors have spent since the computer started, in all and doing nothing.
pub struct CpuTimes {
    all: u64,
    idle: u64,
}

impl CpuTimes {
    /// How busy they were from `before` until this, in percent; None when no time went by.
    pub fn busy_since(&self, before: &CpuTimes) -> Option<u32> {
        let all = self.all.checked_sub(before.all).filter(|a| *a > 0)?;
        let idle = self.idle.saturating_sub(before.idle).min(all);
        Some(((all - idle) as f64 * 100.0 / all as f64) as u32)
    }
}

/// The processors' times now. None off Windows, where nothing asks for them yet.
#[cfg(not(windows))]
pub fn cpu_times() -> Option<CpuTimes> {
    None
}

#[cfg(windows)]
pub fn cpu_times() -> Option<CpuTimes> {
    use windows::Win32::Foundation::FILETIME;
    let (mut idle, mut kernel, mut user) = <(FILETIME, FILETIME, FILETIME)>::default();
    unsafe {
        windows::Win32::System::Threading::GetSystemTimes(
            Some(&mut idle),
            Some(&mut kernel),
            Some(&mut user),
        )
    }
    .ok()?;
    let n = |t: FILETIME| (t.dwHighDateTime as u64) << 32 | t.dwLowDateTime as u64;
    // The kernel's time has the idle time in it.
    Some(CpuTimes {
        all: n(kernel).checked_add(n(user))?,
        idle: n(idle),
    })
}

/// How much of the computer's memory is used, in percent. None off Windows, as `cpu_times`.
#[cfg(not(windows))]
pub fn memory_used() -> Option<u32> {
    None
}

#[cfg(windows)]
pub fn memory_used() -> Option<u32> {
    use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut m = MEMORYSTATUSEX {
        dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    unsafe { GlobalMemoryStatusEx(&mut m) }.ok()?;
    Some(m.dwMemoryLoad)
}

/// What the system says of the disk `p` is on.
#[cfg(target_os = "macos")]
pub(super) fn statfs(p: &Path) -> Option<libc::statfs> {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(p.as_os_str().as_bytes()).ok()?;
    // SAFETY: a plain struct for the call to fill in, used only when it did.
    let mut s: libc::statfs = unsafe { std::mem::zeroed() };
    (unsafe { libc::statfs(c.as_ptr(), &mut s) } == 0).then_some(s)
}

/// The disk's device ("/dev/disk3s5"); None for a network one.
#[cfg(target_os = "macos")]
fn disk_of(p: &Path) -> Option<String> {
    let s = statfs(p).filter(|s| s.f_flags & libc::MNT_LOCAL as u32 != 0)?;
    let name = unsafe { std::ffi::CStr::from_ptr(s.f_mntfromname.as_ptr()) };
    let name = name.to_str().ok()?;
    name.starts_with("/dev/").then(|| name.to_string())
}

/// What the driver of the drive under the disk says of it, from IOKit's registry: `diskutil`
/// says the same, but takes a quarter of a second, longer than copying a few hundred files.
#[cfg(target_os = "macos")]
fn solid_inside(disk: &str) -> Option<bool> {
    use std::ffi::{CStr, CString, c_char, c_void};
    type CFRef = *const c_void;
    // As IOKitLib.h, device_types.h (`io_object_t`), CFBase.h, CFDictionary.h and CFString.h
    // declare them.
    #[link(name = "IOKit", kind = "framework")]
    unsafe extern "C" {
        fn IOBSDNameMatching(main_port: u32, options: u32, name: *const c_char) -> CFRef;
        fn IOServiceGetMatchingService(main_port: u32, matching: CFRef) -> u32;
        fn IORegistryEntrySearchCFProperty(
            entry: u32,
            plane: *const c_char,
            key: CFRef,
            allocator: CFRef,
            options: u32,
        ) -> CFRef;
        fn IOObjectRelease(object: u32) -> i32;
    }
    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFStringCreateWithCString(alloc: CFRef, s: *const c_char, encoding: u32) -> CFRef;
        fn CFDictionaryGetTypeID() -> usize;
        fn CFDictionaryGetValue(dict: CFRef, key: CFRef) -> CFRef;
        fn CFGetTypeID(cf: CFRef) -> usize;
        fn CFEqual(a: CFRef, b: CFRef) -> u8;
        fn CFRelease(cf: CFRef);
    }
    const UTF8: u32 = 0x0800_0100;
    // kIORegistryIterateRecursively | kIORegistryIterateParents
    const UP: u32 = 1 | 2;

    /// A reference this function owns, released when dropped; never null.
    struct Owned(CFRef);
    impl Drop for Owned {
        fn drop(&mut self) {
            unsafe { CFRelease(self.0) }
        }
    }
    let owned = |r: CFRef| (!r.is_null()).then_some(Owned(r));
    let text =
        |s: &CStr| owned(unsafe { CFStringCreateWithCString(std::ptr::null(), s.as_ptr(), UTF8) });

    let name = CString::new(disk.strip_prefix("/dev/")?).ok()?;
    let entry = unsafe {
        let matching = IOBSDNameMatching(0, 0, name.as_ptr());
        if matching.is_null() {
            return None;
        }
        // Takes `matching` over.
        IOServiceGetMatchingService(0, matching)
    };
    if entry == 0 {
        return None;
    }
    // Whether `key` in the first `group` going up from the disk is `value`.
    let says = |group: &CStr, key: &CStr, value: &CStr| {
        let (group, key, value) = (text(group)?, text(key)?, text(value)?);
        unsafe {
            let found = owned(IORegistryEntrySearchCFProperty(
                entry,
                c"IOService".as_ptr(),
                group.0,
                std::ptr::null(),
                UP,
            ))?;
            if CFGetTypeID(found.0) != CFDictionaryGetTypeID() {
                return None;
            }
            // Belongs to `found`.
            let is = CFDictionaryGetValue(found.0, key.0);
            (!is.is_null()).then(|| CFEqual(is, value.0) != 0)
        }
    };
    let solid = says(c"Device Characteristics", c"Medium Type", c"Solid State");
    let inside = says(
        c"Protocol Characteristics",
        c"Physical Interconnect Location",
        c"Internal",
    );
    unsafe { IOObjectRelease(entry) };
    Some(solid? && inside?)
}

/// The disk's number, as in `/sys/dev/block`. A network folder's (and btrfs's) isn't there.
#[cfg(all(unix, not(target_os = "macos")))]
fn disk_of(p: &Path) -> Option<String> {
    use std::os::unix::fs::MetadataExt;
    let d = std::fs::metadata(p).ok()?.dev();
    Some(format!("{}:{}", libc::major(d), libc::minor(d)))
}

#[cfg(all(unix, not(target_os = "macos")))]
fn solid_inside(disk: &str) -> Option<bool> {
    let at = std::fs::canonicalize(format!("/sys/dev/block/{disk}")).ok()?;
    // A partition's folder is in its disk's, which has the queue.
    let read = |name: &str| {
        [Some(at.as_path()), at.parent()]
            .into_iter()
            .flatten()
            .find_map(|d| std::fs::read_to_string(d.join(name)).ok())
    };
    let usb = at.to_string_lossy().contains("/usb");
    Some(!usb && read("queue/rotational")?.trim() == "0" && read("removable")?.trim() == "0")
}

/// The drive ("C:").
#[cfg(windows)]
fn disk_of(p: &Path) -> Option<String> {
    let p = app_path(p);
    let d = p.strip_prefix('/')?.get(..2)?;
    d.ends_with(':').then(|| d.to_ascii_uppercase())
}

#[cfg(windows)]
fn solid_inside(d: &str) -> Option<bool> {
    use windows::Win32::Storage::FileSystem::GetDriveTypeW;
    use windows::Win32::System::Ioctl::{
        DEVICE_SEEK_PENALTY_DESCRIPTOR, StorageDeviceSeekPenaltyProperty,
    };
    // GetDriveTypeW's documented return value.
    const DRIVE_FIXED: u32 = 3;
    let root: Vec<u16> = format!("{d}\\").encode_utf16().chain([0]).collect();
    let kind = unsafe { GetDriveTypeW(windows::core::PCWSTR(root.as_ptr())) };
    if kind != DRIVE_FIXED || external_drive(d) {
        return Some(false);
    }
    let (desc, got) =
        disk_says::<DEVICE_SEEK_PENALTY_DESCRIPTOR>(d, StorageDeviceSeekPenaltyProperty)?;
    let whole = got >= std::mem::size_of::<DEVICE_SEEK_PENALTY_DESCRIPTOR>();
    Some(whole && !desc.IncursSeekPenalty)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `diskutil` as the reference, for every disk mounted here.
    #[cfg(target_os = "macos")]
    #[test]
    fn disks_are_what_diskutil_says() {
        let out = command("mount").output().unwrap();
        let mut seen = 0;
        for l in String::from_utf8_lossy(&out.stdout).lines() {
            let Some(disk) = l.split(" on ").next().filter(|d| d.starts_with("/dev/")) else {
                continue;
            };
            let out = command("/usr/sbin/diskutil")
                .args(["info", "-plist", disk])
                .output()
                .unwrap();
            let Ok(info) = plist::Value::from_reader_xml(&out.stdout[..]) else {
                continue;
            };
            let is = |key: &str| info.as_dictionary()?.get(key)?.as_boolean();
            let want = is("SolidState") == Some(true) && is("Internal") == Some(true);
            assert_eq!(solid_inside(disk).unwrap_or(false), want, "{disk}");
            seen += 1;
        }
        assert!(seen > 0);
    }

    #[test]
    fn how_busy_the_processors_were() {
        let at = |all, idle| CpuTimes { all, idle };
        assert_eq!(at(200, 125).busy_since(&at(100, 100)), Some(75));
        assert_eq!(at(200, 100).busy_since(&at(100, 100)), Some(100));
        assert_eq!(at(100, 100).busy_since(&at(100, 100)), None);
        assert_eq!(at(50, 0).busy_since(&at(100, 0)), None);
        #[cfg(windows)]
        {
            let before = cpu_times().unwrap();
            std::thread::sleep(std::time::Duration::from_millis(200));
            assert!(cpu_times().unwrap().busy_since(&before).unwrap() <= 100);
            assert!((1..=100).contains(&memory_used().unwrap()));
        }
    }

    #[test]
    fn unknown_disks_get_one_at_a_time() {
        assert_eq!(copy_threads(&[]), 1);
        #[cfg(target_os = "macos")]
        {
            assert_eq!(solid_inside("/dev/ferry-no-such-disk"), None);
            // Mounted, but no disk.
            assert_eq!(disk_of(Path::new("/dev")), None);
        }
        // A folder not made yet is on its parent's disk.
        let t = app_path(&std::env::temp_dir());
        let new = format!("{t}/ferry-not-made/yet");
        assert_eq!(copy_threads(&[new]), copy_threads(&[t]));
    }
}
