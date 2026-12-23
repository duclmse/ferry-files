//! Renaming without replacing: `/fs/move` refuses a destination that's taken, and checking first
//! would leave a moment in which something arriving there is replaced. Where the system can,
//! the rename itself refuses (`RENAME_NOREPLACE` on Linux, `RENAME_EXCL` on macOS, `MoveFileExW`
//! without `MOVEFILE_REPLACE_EXISTING` on Windows); elsewhere the check just before is all there is.

use std::io;
use std::path::Path;

/// Renames `src` to `dst` unless something is at `dst`: `ErrorKind::AlreadyExists` then.
pub fn rename_new(src: &Path, dst: &Path) -> io::Result<()> {
    match os_rename_new(src, dst) {
        Some(r) => r,
        None => {
            if std::fs::symlink_metadata(dst).is_ok() {
                return Err(io::Error::from(io::ErrorKind::AlreadyExists));
            }
            std::fs::rename(src, dst)
        }
    }
}

/// The system's own rename that refuses a taken destination, or None where there's none (or the
/// file system doesn't take it).
#[cfg(all(target_os = "linux", target_env = "gnu"))]
fn os_rename_new(src: &Path, dst: &Path) -> Option<io::Result<()>> {
    use nix::errno::Errno;
    use nix::fcntl::{AT_FDCWD, RenameFlags, renameat2};
    match renameat2(AT_FDCWD, src, AT_FDCWD, dst, RenameFlags::RENAME_NOREPLACE) {
        Ok(()) => Some(Ok(())),
        Err(Errno::EINVAL | Errno::ENOSYS | Errno::EOPNOTSUPP) => None,
        Err(e) => Some(Err(e.into())),
    }
}

#[cfg(target_os = "macos")]
fn os_rename_new(src: &Path, dst: &Path) -> Option<io::Result<()>> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    let c = |p: &Path| CString::new(p.as_os_str().as_bytes());
    let (Ok(s), Ok(d)) = (c(src), c(dst)) else {
        return Some(Err(io::Error::from(io::ErrorKind::InvalidInput)));
    };
    // SAFETY: both are NUL-terminated strings that outlive the call.
    if unsafe { libc::renamex_np(s.as_ptr(), d.as_ptr(), libc::RENAME_EXCL) } == 0 {
        return Some(Ok(()));
    }
    let e = io::Error::last_os_error();
    match e.raw_os_error() {
        Some(libc::ENOTSUP | libc::EINVAL) => None,
        _ => Some(Err(e)),
    }
}

#[cfg(windows)]
fn os_rename_new(src: &Path, dst: &Path) -> Option<io::Result<()>> {
    use windows::Win32::Storage::FileSystem::{MOVE_FILE_FLAGS, MoveFileExW};
    use windows::core::HSTRING;
    // SAFETY: both are NUL-terminated wide strings that outlive the call.
    let r = unsafe {
        MoveFileExW(
            &HSTRING::from(src.as_os_str()),
            &HSTRING::from(dst.as_os_str()),
            MOVE_FILE_FLAGS(0),
        )
    };
    Some(r.map_err(|e| {
        // A Win32 error comes wrapped in an HRESULT (0x8007xxxx); io::Error knows the Win32 code.
        let code = e.code().0 as u32;
        if code & 0xFFFF_0000 == 0x8007_0000 {
            io::Error::from_raw_os_error((code & 0xFFFF) as i32)
        } else {
            io::Error::other(e.message())
        }
    }))
}

#[cfg(not(any(
    all(target_os = "linux", target_env = "gnu"),
    target_os = "macos",
    windows
)))]
fn os_rename_new(_src: &Path, _dst: &Path) -> Option<io::Result<()>> {
    None
}

/// Whether `dst` differs from `src` only in case and names the same file: a rename a case-blind
/// file system sees as onto a taken name, though it replaces nothing.
pub fn case_only(src: &Path, dst: &Path) -> bool {
    src != dst
        && src.to_string_lossy().to_lowercase() == dst.to_string_lossy().to_lowercase()
        && same_file::is_same_file(src, dst).unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rename_onto_a_taken_name_replaces_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let (a, b) = (dir.path().join("a"), dir.path().join("b"));
        std::fs::write(&a, "a").unwrap();
        std::fs::write(&b, "b").unwrap();
        let e = rename_new(&a, &b).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::AlreadyExists, "{e}");
        assert_eq!(std::fs::read_to_string(&b).unwrap(), "b");
        assert_eq!(std::fs::read_to_string(&a).unwrap(), "a");

        let c = dir.path().join("c");
        rename_new(&a, &c).unwrap();
        assert_eq!(std::fs::read_to_string(&c).unwrap(), "a");
        assert!(!a.exists());
    }

    #[test]
    fn a_link_to_nothing_is_taken_too() {
        #[cfg(unix)]
        {
            let dir = tempfile::tempdir().unwrap();
            let (a, link) = (dir.path().join("a"), dir.path().join("link"));
            std::fs::write(&a, "a").unwrap();
            std::os::unix::fs::symlink(dir.path().join("gone"), &link).unwrap();
            assert!(rename_new(&a, &link).is_err());
            assert!(
                std::fs::symlink_metadata(&link)
                    .unwrap()
                    .file_type()
                    .is_symlink()
            );
        }
    }
}
