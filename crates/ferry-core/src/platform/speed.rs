//! Whether a disk takes several small files at once well.

use super::*;

/// How many small files to copy at once between the disks holding `dirs` (app paths; one not made
/// yet counts as the folder it goes in). More than one only when every one of them is known to be
/// a solid-state disk inside the computer: a spinning disk is slower with several, and a network
/// or USB one often is.
pub fn copy_threads(dirs: &[String]) -> usize {
    const AT_ONCE: usize = 4;
    let mut asked = std::collections::HashMap::new();
    let all = dirs.iter().all(|d| {
        let mut p = native(d);
        while !p.exists() {
            if !p.pop() {
                return false;
            }
        }
        disk_of(&p).is_some_and(|disk| {
            *asked
                .entry(disk)
                .or_insert_with_key(|disk| solid_inside(disk).unwrap_or(false))
        })
    });
    if all && !dirs.is_empty() { AT_ONCE } else { 1 }
}

/// The disk's device ("/dev/disk3s5"); None for a network one.
#[cfg(target_os = "macos")]
fn disk_of(p: &Path) -> Option<String> {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(p.as_os_str().as_bytes()).ok()?;
    let mut s: libc::statfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statfs(c.as_ptr(), &mut s) } != 0 || s.f_flags & libc::MNT_LOCAL as u32 == 0 {
        return None;
    }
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
