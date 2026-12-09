//! A folder's entries with their details in one pass (macOS's getattrlistbulk).

use super::*;

/// An item of a folder with its details, as `listed` gives it.
#[derive(Debug, PartialEq)]
pub struct Listed {
    pub name: String,
    pub dir: bool,
    /// 0 for a folder.
    pub size: u64,
    /// Seconds since 1970, 0 before it.
    pub mtime: i64,
    /// Marked hidden by the system (UF_HIDDEN).
    pub hidden: bool,
    /// Its details are to be asked for again by name: a link (these are the link's own, and the
    /// listing follows it), or an item the system couldn't describe.
    pub again: bool,
}

/// The items of folder `dir` with their details, many at a time, where the system can give them
/// that way: on macOS with `getattrlistbulk`, which took 120–140 ms for a folder of 100,000
/// against 230–330 ms for a `stat` of each. None elsewhere, or when the call fails (a file system
/// without it): then list the folder the usual way, which also says what went wrong.
#[cfg(target_os = "macos")]
pub fn listed(dir: &Path) -> Option<Vec<Listed>> {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(dir.as_os_str().as_bytes()).ok()?;
    let fd = unsafe {
        libc::open(
            c.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        return None;
    }
    struct Close(i32);
    impl Drop for Close {
        fn drop(&mut self) {
            unsafe { libc::close(self.0) };
        }
    }
    let _close = Close(fd);
    // sys/attr.h's; the libc crate doesn't have it.
    const ATTR_CMN_ERROR: u32 = 0x2000_0000;
    let mut want: libc::attrlist = unsafe { std::mem::zeroed() };
    want.bitmapcount = libc::ATTR_BIT_MAP_COUNT;
    want.commonattr = libc::ATTR_CMN_RETURNED_ATTRS
        | ATTR_CMN_ERROR
        | libc::ATTR_CMN_NAME
        | libc::ATTR_CMN_OBJTYPE
        | libc::ATTR_CMN_MODTIME
        | libc::ATTR_CMN_FLAGS;
    want.fileattr = libc::ATTR_FILE_DATALENGTH;
    let mut buf = vec![0u8; 256 << 10];
    let mut out = vec![];
    loop {
        let n = unsafe {
            libc::getattrlistbulk(
                fd,
                &mut want as *mut libc::attrlist as *mut libc::c_void,
                buf.as_mut_ptr() as *mut libc::c_void,
                buf.len(),
                0,
            )
        };
        if n < 0 {
            return None;
        }
        if n == 0 {
            return Some(out);
        }
        let mut at = 0;
        for _ in 0..n {
            let len = u32::from_ne_bytes(buf.get(at..at + 4)?.try_into().ok()?) as usize;
            out.push(listed_one(buf.get(at..at + len)?)?);
            at += len;
        }
    }
}

#[cfg(not(target_os = "macos"))]
pub fn listed(_dir: &Path) -> Option<Vec<Listed>> {
    None
}

/// One item of `getattrlistbulk`'s answer, laid out as its manual says: its length, the
/// attributes returned, then each in turn (the error first), skipping those not returned.
#[cfg(any(target_os = "macos", test))]
pub(super) fn listed_one(e: &[u8]) -> Option<Listed> {
    const ATTR_CMN_ERROR: u32 = 0x2000_0000;
    const ATTR_CMN_NAME: u32 = 0x1;
    const ATTR_CMN_OBJTYPE: u32 = 0x8;
    const ATTR_CMN_MODTIME: u32 = 0x400;
    const ATTR_CMN_FLAGS: u32 = 0x4_0000;
    const ATTR_FILE_DATALENGTH: u32 = 0x200;
    const UF_HIDDEN: u32 = 0x8000;
    const VDIR: u32 = 2;
    const VLNK: u32 = 5;
    let u32_at = |o: usize| Some(u32::from_ne_bytes(e.get(o..o + 4)?.try_into().ok()?));
    let i64_at = |o: usize| Some(i64::from_ne_bytes(e.get(o..o + 8)?.try_into().ok()?));
    // The attribute_set_t returned: common, volume, folder, file and fork attributes.
    let common = u32_at(4)?;
    let file = u32_at(16)?;
    let mut o = 24;
    let mut again = false;
    if common & ATTR_CMN_ERROR != 0 {
        again = u32_at(o)? != 0;
        o += 4;
    }
    if common & ATTR_CMN_NAME == 0 {
        return None;
    }
    // An attrreference_t: where the name is from here, and its length with the closing NUL.
    let start =
        o.checked_add_signed(i32::from_ne_bytes(e.get(o..o + 4)?.try_into().ok()?) as isize)?;
    let len = u32_at(o + 4)? as usize;
    let name = String::from_utf8_lossy(e.get(start..start + len.checked_sub(1)?)?).into_owned();
    o += 8;
    let mut kind = 0;
    if common & ATTR_CMN_OBJTYPE != 0 {
        kind = u32_at(o)?;
        o += 4;
    } else {
        again = true;
    }
    let mut mtime = 0;
    if common & ATTR_CMN_MODTIME != 0 {
        // A timespec: seconds, then nanoseconds.
        mtime = i64_at(o)?.max(0);
        o += 16;
    }
    let mut hidden = false;
    if common & ATTR_CMN_FLAGS != 0 {
        hidden = u32_at(o)? & UF_HIDDEN != 0;
        o += 4;
    }
    let dir = kind == VDIR;
    let size = match file & ATTR_FILE_DATALENGTH {
        0 => 0,
        _ if dir => 0,
        _ => i64_at(o)?.max(0) as u64,
    };
    Some(Listed {
        name,
        dir,
        size,
        mtime,
        hidden,
        again: again || kind == VLNK,
    })
}
