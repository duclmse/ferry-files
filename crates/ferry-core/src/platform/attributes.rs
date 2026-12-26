//! What a file has besides its contents: who may read it, its tags and other extended
//! attributes, its access list, its dates. A save and a copy keep them (`local::swap_in`).

use std::fs::File;
use std::io::Result;
use std::path::Path;

/// Whether `e` says the disk has no such thing (FAT, some shares), rather than that it failed.
#[cfg(unix)]
fn not_there(e: &std::io::Error) -> bool {
    matches!(
        e.raw_os_error(),
        Some(libc::EPERM | libc::ENOTSUP | libc::EINVAL | libc::ENOSYS)
    )
}

/// A new file at `path` that only this user can read (on macOS and Linux; on Windows it takes
/// its folder's access list, as any file made there).
pub fn create_private(path: &Path) -> Result<File> {
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    o.open(path)
}

/// A new folder at `path` that only this user can open (on Windows, as `create_private`).
pub fn create_private_dir(path: &Path) -> Result<()> {
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut b = std::fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        b.mode(0o700);
    }
    b.create(path)
}

/// Marks the file at `path` as come from another computer, as a browser does what it downloads,
/// so the system asks before a program in it runs: macOS's quarantine, Windows' zone. Linux has
/// none. A disk that can't hold the mark goes without.
pub fn mark_received(path: &Path) {
    #[cfg(target_os = "macos")]
    {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let mark = format!("0081;{now:x};Ferry;");
        let _ = xattr::set(path, "com.apple.quarantine", mark.as_bytes());
    }
    #[cfg(windows)]
    {
        let mut stream = path.as_os_str().to_owned();
        stream.push(":Zone.Identifier");
        let _ = std::fs::write(stream, "[ZoneTransfer]\r\nZoneId=3\r\n");
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    let _ = path;
}

/// Whether `a` can be read by some that `b` can't.
pub fn more_open(a: &Path, b: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = |p: &Path| std::fs::metadata(p).map(|m| m.permissions().mode() & 0o777);
        match (mode(a), mode(b)) {
            (Ok(a), Ok(b)) => a & !b != 0,
            _ => true,
        }
    }
    #[cfg(not(unix))]
    {
        let _ = (a, b);
        false
    }
}

/// Gives file or folder `to`, just made by this program, what `from` has besides its contents
/// and dates: its owner and group where allowed, permissions, access list, extended attributes
/// (tags) and, on macOS, whether it's hidden. What `to`'s disk can't hold is left out, but
/// permissions it can hold and didn't take are an error, or a private file could end up
/// readable by others. Nothing on Windows, where the system's own copy and `swap_file` do it.
#[cfg(unix)]
pub fn keep_attributes(from: &Path, to: &Path) -> Result<()> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let (m, now) = (std::fs::metadata(from)?, std::fs::metadata(to)?);
    // While `to` can still be written, which its permissions may not allow afterwards.
    extended(from, to);
    let mut mode = m.mode() & if m.is_dir() { 0o7777 } else { 0o777 };
    if m.uid() != now.uid() {
        let _ = std::os::unix::fs::chown(to, Some(m.uid()), None);
    }
    if m.gid() != now.gid() && std::os::unix::fs::chown(to, None, Some(m.gid())).is_err() {
        // What its group could do isn't for another group: that one gets what everybody has.
        mode = mode & !0o2070 | (mode & 0o007) << 3;
    }
    match std::fs::set_permissions(to, std::fs::Permissions::from_mode(mode)) {
        Err(e) if !not_there(&e) => return Err(e),
        _ => {}
    }
    #[cfg(target_os = "macos")]
    {
        use std::os::macos::fs::MetadataExt;
        const UF_HIDDEN: u32 = 0x8000;
        if m.st_flags() & UF_HIDDEN != now.st_flags() & UF_HIDDEN {
            let flags = now.st_flags() & !UF_HIDDEN | m.st_flags() & UF_HIDDEN;
            let _ = set_flags(to, flags);
        }
    }
    Ok(())
}

#[cfg(not(unix))]
pub fn keep_attributes(_: &Path, _: &Path) -> Result<()> {
    Ok(())
}

/// The access list and extended attributes, as far as `to`'s disk takes them.
#[cfg(target_os = "macos")]
fn extended(from: &Path, to: &Path) {
    use std::os::unix::ffi::OsStrExt;
    let c = |p: &Path| std::ffi::CString::new(p.as_os_str().as_bytes());
    let (Ok(f), Ok(t)) = (c(from), c(to)) else {
        return;
    };
    // One at a time, so a disk without the one still gets the other.
    for what in [libc::COPYFILE_XATTR, libc::COPYFILE_ACL] {
        // SAFETY: two C strings that outlive the call, and no state.
        unsafe { libc::copyfile(f.as_ptr(), t.as_ptr(), std::ptr::null_mut(), what) };
    }
}

/// As above; on Linux an access list is an extended attribute. Those of the system's security
/// (SELinux's label, a program's capabilities) are the new file's own.
#[cfg(all(unix, not(target_os = "macos")))]
fn extended(from: &Path, to: &Path) {
    let Ok(names) = xattr::list_deref(from) else {
        return;
    };
    for n in names {
        let s = n.to_string_lossy();
        if (s.starts_with("user.") || s.starts_with("system.posix_acl_"))
            && let Ok(Some(v)) = xattr::get_deref(from, &n)
        {
            let _ = xattr::set_deref(to, &n, &v);
        }
    }
}

#[cfg(target_os = "macos")]
fn set_flags(path: &Path, flags: u32) -> Result<()> {
    use std::os::unix::ffi::OsStrExt;
    let p = std::ffi::CString::new(path.as_os_str().as_bytes())?;
    // SAFETY: a C string that outlives the call.
    match unsafe { libc::chflags(p.as_ptr(), flags) } {
        0 => Ok(()),
        _ => Err(std::io::Error::last_os_error()),
    }
}

/// Copies file `from`, contents and all it has, to `to`, where nothing is: its dates too, as
/// Finder and Explorer do. At no moment can more people read the copy than the original.
pub fn copy_whole(from: &Path, to: &Path) -> Result<()> {
    #[cfg(target_os = "macos")]
    {
        use std::os::macos::fs::MetadataExt;
        // The system's copy takes everything along: a clone on one APFS disk.
        std::fs::copy(from, to)?;
        // A locked file's copy couldn't be moved to its name.
        const LOCKED: u32 = 0x2 | 0x4;
        let flags = std::fs::metadata(to)?.st_flags();
        if flags & LOCKED != 0 {
            set_flags(to, flags & !LOCKED)?;
        }
        Ok(())
    }
    #[cfg(windows)]
    {
        // CopyFileEx: the dates, the attributes and the streams.
        std::fs::copy(from, to).map(|_| ())
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        let mut out = create_private(to)?;
        std::io::copy(&mut File::open(from)?, &mut out)?;
        keep_attributes(from, to)?;
        // By the handle, as a read-only file couldn't be opened again to set it.
        if let Ok(t) = std::fs::metadata(from).and_then(|m| m.modified()) {
            let _ = out.set_modified(t);
        }
        Ok(())
    }
}

/// Folder `to`, just made for a copy of `from` that's about to be filled: closed at once to those
/// `from` is closed to, but open to this user.
pub fn begin_folder(from: &Path, to: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let theirs = std::fs::metadata(from)?.permissions().mode() & 0o777;
        let ours = std::fs::metadata(to)?.permissions().mode() & 0o7777;
        let mode = ours & (theirs | !0o777) | 0o700;
        if mode != ours
            && let Err(e) = std::fs::set_permissions(to, std::fs::Permissions::from_mode(mode))
            && !not_there(&e)
        {
            return Err(e);
        }
    }
    #[cfg(not(unix))]
    let _ = (from, to);
    Ok(())
}

/// Folder `to`, now that what's in `from` was copied into it: what `from` has besides, and its
/// date.
pub fn finish_folder(from: &Path, to: &Path) -> Result<()> {
    // The date first: a folder nobody may write in can't be opened to set it on Windows.
    let date = std::fs::metadata(from).and_then(|m| m.modified());
    keep_attributes(from, to)?;
    if let Ok(t) = date {
        let _ = set_folder_date(to, t);
    }
    Ok(())
}

fn set_folder_date(path: &Path, t: std::time::SystemTime) -> Result<()> {
    let mut o = std::fs::OpenOptions::new();
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_WRITE_ATTRIBUTES, and FILE_FLAG_BACKUP_SEMANTICS, without which Windows opens no
        // folder.
        o.access_mode(0x100).custom_flags(0x0200_0000);
    }
    #[cfg(not(windows))]
    o.read(true);
    o.open(path)?.set_modified(t)
}

/// Puts `new` in the place of file `old`, the same file with new contents. On Windows the old
/// one's access list, streams and date created stay with it; elsewhere `keep_attributes` came
/// before.
pub fn swap_file(new: &Path, old: &Path) -> Result<()> {
    #[cfg(windows)]
    {
        use windows::Win32::Storage::FileSystem::{
            REPLACEFILE_IGNORE_ACL_ERRORS, REPLACEFILE_IGNORE_MERGE_ERRORS, ReplaceFileW,
        };
        use windows::core::HSTRING;
        // SAFETY: strings that outlive the call.
        let done = unsafe {
            ReplaceFileW(
                &HSTRING::from(old.as_os_str()),
                &HSTRING::from(new.as_os_str()),
                None,
                REPLACEFILE_IGNORE_MERGE_ERRORS | REPLACEFILE_IGNORE_ACL_ERRORS,
                None,
                None,
            )
        };
        if done.is_ok() {
            return Ok(());
        }
        // Not on this disk (a share, FAT): moved over it, as before.
    }
    std::fs::rename(new, old)
}
