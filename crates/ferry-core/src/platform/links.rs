//! Where a symbolic link, macOS alias or Windows shortcut leads.

use super::*;

/// Where a link on the computer leads, as an app path: a symlink's real path, a macOS alias's
/// target or a Windows shortcut's (.lnk). None for anything else, or a link to something gone.
pub fn link_target(path: &str) -> Option<String> {
    let p = native(path);
    let meta = std::fs::symlink_metadata(&p).ok()?;
    let to = if meta.file_type().is_symlink() {
        std::fs::canonicalize(&p).ok()?
    } else if meta.is_file() {
        alias_target(&p)?
    } else {
        return None;
    };
    to.exists().then(|| app_path(&to))
}

/// A macOS alias's target, through the bookmark it holds. Resolved without asking the user or
/// mounting a server: an alias to a disk not there is left alone.
#[cfg(target_os = "macos")]
pub(super) fn alias_target(p: &Path) -> Option<PathBuf> {
    use std::ffi::c_void;
    use std::os::unix::ffi::{OsStrExt, OsStringExt};
    type Ref = *const c_void;
    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFURLCreateFromFileSystemRepresentation(
            alloc: Ref,
            buf: *const u8,
            len: isize,
            is_dir: u8,
        ) -> Ref;
        fn CFURLCreateBookmarkDataFromFile(alloc: Ref, url: Ref, err: *mut Ref) -> Ref;
        fn CFURLCreateByResolvingBookmarkData(
            alloc: Ref,
            data: Ref,
            options: usize,
            relative_to: Ref,
            keys: Ref,
            stale: *mut u8,
            err: *mut Ref,
        ) -> Ref;
        fn CFURLGetFileSystemRepresentation(url: Ref, resolve: u8, buf: *mut u8, max: isize) -> u8;
        fn CFRelease(r: Ref);
    }
    const WITHOUT_UI: usize = 1 << 8;
    const WITHOUT_MOUNTING: usize = 1 << 9;
    let bytes = p.as_os_str().as_bytes();
    // SAFETY: each CF object made here is released once; the buffers outlive the calls reading
    // or writing them, with their lengths given.
    unsafe {
        let url = CFURLCreateFromFileSystemRepresentation(
            std::ptr::null(),
            bytes.as_ptr(),
            bytes.len() as isize,
            0,
        );
        if url.is_null() {
            return None;
        }
        // Null for a file that isn't an alias.
        let data = CFURLCreateBookmarkDataFromFile(std::ptr::null(), url, std::ptr::null_mut());
        CFRelease(url);
        if data.is_null() {
            return None;
        }
        let target = CFURLCreateByResolvingBookmarkData(
            std::ptr::null(),
            data,
            WITHOUT_UI | WITHOUT_MOUNTING,
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        );
        CFRelease(data);
        if target.is_null() {
            return None;
        }
        let mut buf = vec![0u8; 4096];
        let ok = CFURLGetFileSystemRepresentation(target, 1, buf.as_mut_ptr(), buf.len() as isize);
        CFRelease(target);
        if ok == 0 {
            return None;
        }
        let end = buf.iter().position(|&b| b == 0)?;
        buf.truncate(end);
        Some(PathBuf::from(std::ffi::OsString::from_vec(buf)))
    }
}

/// A Windows shortcut's (.lnk) target, through the shell's IShellLink.
#[cfg(windows)]
pub(super) fn alias_target(p: &Path) -> Option<PathBuf> {
    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, IPersistFile,
        STGM_READ,
    };
    use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
    use windows::core::{HSTRING, Interface};
    let lnk = p.extension().is_some_and(|x| x.eq_ignore_ascii_case("lnk"));
    if !lnk {
        return None;
    }
    // SAFETY: COM calls on this thread, set up first; the buffer outlives GetPath, which is
    // given its length.
    unsafe {
        // Fails harmlessly when the thread already has COM set up another way.
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        let file: IPersistFile = link.cast().ok()?;
        file.Load(&HSTRING::from(p.as_os_str()), STGM_READ).ok()?;
        let mut buf = [0u16; 32768];
        link.GetPath(&mut buf, std::ptr::null_mut(), 0).ok()?;
        let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        // A shortcut to something that isn't a file (a Control Panel item) has no path.
        (end > 0).then(|| PathBuf::from(String::from_utf16_lossy(&buf[..end])))
    }
}

#[cfg(not(any(target_os = "macos", windows)))]
pub(super) fn alias_target(_: &Path) -> Option<PathBuf> {
    None
}
