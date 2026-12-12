//! `folder_size` on a Mac: each folder read with `getattrlistbulk`, which returns its entries'
//! names, kinds and sizes in batches, instead of a call for each entry.

use rayon::prelude::*;
use std::cell::RefCell;
use std::ffi::{CString, OsStr};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

/// Not in `libc`: an entry that couldn't be read says why in this attribute.
const ATTR_CMN_ERROR: u32 = 0x2000_0000;
/// A folder, as `ATTR_CMN_OBJTYPE` says (`VDIR`).
const VDIR: u32 = 2;
/// Each call's buffer: room for some hundreds of entries.
const BUF: usize = 128 * 1024;

thread_local! {
    static BUFFER: RefCell<Vec<u8>> = RefCell::new(vec![0; BUF]);
}

/// How many files `dir` holds, at any depth, and their bytes; its subfolders on every core.
/// No more folders are read once `stop` is set.
pub(super) fn folder_size(dir: &Path, stop: &AtomicBool) -> (u64, u64) {
    if stop.load(Ordering::Relaxed) {
        return (0, 0);
    }
    let (dirs, files, bytes) = read(dir);
    let (f, b) = dirs
        .par_iter()
        .map(|d| folder_size(d, stop))
        .reduce(|| (0, 0), |a, b| (a.0 + b.0, a.1 + b.1));
    (files + f, bytes + b)
}

/// One folder: its subfolders, and how many other entries it has and their bytes. Nothing for
/// one that can't be opened.
fn read(dir: &Path) -> (Vec<PathBuf>, u64, u64) {
    let Ok(c) = CString::new(dir.as_os_str().as_bytes()) else {
        return (Vec::new(), 0, 0);
    };
    // SAFETY: a path ending in a NUL; the descriptor is closed below.
    let fd = unsafe {
        libc::open(
            c.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        return (Vec::new(), 0, 0);
    }
    // SAFETY: all zeroes is an empty attribute list, filled in next.
    let mut want: libc::attrlist = unsafe { std::mem::zeroed() };
    want.bitmapcount = libc::ATTR_BIT_MAP_COUNT;
    want.commonattr = libc::ATTR_CMN_RETURNED_ATTRS
        | libc::ATTR_CMN_NAME
        | ATTR_CMN_ERROR
        | libc::ATTR_CMN_OBJTYPE;
    want.fileattr = libc::ATTR_FILE_DATALENGTH;
    let mut found = (Vec::new(), 0, 0);
    BUFFER.with(|b| {
        let mut buf = b.borrow_mut();
        loop {
            // SAFETY: `want` and `buf` live through the call, which writes at most `buf.len()`
            // bytes.
            let n = unsafe {
                libc::getattrlistbulk(
                    fd,
                    (&mut want as *mut libc::attrlist).cast(),
                    buf.as_mut_ptr().cast(),
                    buf.len(),
                    0,
                )
            };
            if n <= 0 || !entries(&buf, n as usize, dir, &mut found) {
                break;
            }
        }
    });
    // SAFETY: opened above, closed once.
    unsafe { libc::close(fd) };
    found
}

/// Adds `n` entries from `buf` to `found`; false if they don't read as entries.
fn entries(buf: &[u8], n: usize, dir: &Path, found: &mut (Vec<PathBuf>, u64, u64)) -> bool {
    let mut at = 0;
    for _ in 0..n {
        let Some(e) = entry(buf.get(at..).unwrap_or_default()) else {
            return false;
        };
        if e.error == 0 {
            if e.kind == VDIR {
                found.0.push(dir.join(OsStr::from_bytes(e.name)));
            } else {
                found.1 += 1;
                found.2 += e.size;
            }
        }
        at += e.len;
    }
    true
}

/// One entry as `getattrlistbulk` lays it out.
struct Entry<'a> {
    len: usize,
    error: u32,
    name: &'a [u8],
    kind: u32,
    size: u64,
}

/// The entry at the start of `b`: its length, then which attributes came, then those of them
/// asked for, in this order. `None` if it runs past `b`.
fn entry(b: &[u8]) -> Option<Entry<'_>> {
    let u32_at = |at: usize| {
        b.get(at..at + 4)
            .map(|x| u32::from_ne_bytes(x.try_into().unwrap()))
    };
    let len = u32_at(0)? as usize;
    if len < 4 || len > b.len() {
        return None;
    }
    let b = &b[..len];
    let u32_at = |at: usize| {
        b.get(at..at + 4)
            .map(|x| u32::from_ne_bytes(x.try_into().unwrap()))
    };
    // attribute_set_t: common, volume, folder, file and fork attributes.
    let (common, file) = (u32_at(4)?, u32_at(16)?);
    let mut at = 4 + std::mem::size_of::<libc::attribute_set_t>();
    let mut e = Entry {
        len,
        error: 0,
        name: b"",
        kind: 0,
        size: 0,
    };
    if common & ATTR_CMN_ERROR != 0 {
        e.error = u32_at(at)?;
        at += 4;
    }
    if common & libc::ATTR_CMN_NAME != 0 {
        // attrreference_t: where the name is from here, and its length with its NUL.
        let from = at
            .checked_add_signed(i32::from_ne_bytes(b.get(at..at + 4)?.try_into().ok()?) as isize)?;
        let n = u32_at(at + 4)? as usize;
        e.name = b.get(from..from + n.checked_sub(1)?)?;
        at += std::mem::size_of::<libc::attrreference_t>();
    }
    if common & libc::ATTR_CMN_OBJTYPE != 0 {
        e.kind = u32_at(at)?;
        at += 4;
    }
    if file & libc::ATTR_FILE_DATALENGTH != 0 {
        e.size = u64::from_ne_bytes(b.get(at..at + 8)?.try_into().ok()?);
    }
    Some(e)
}

#[cfg(test)]
mod tests {
    #[test]
    fn it_counts_as_a_look_at_each_entry_does() {
        let dir = tempfile::tempdir().unwrap();
        let deep = dir.path().join("a/b/c");
        std::fs::create_dir_all(&deep).unwrap();
        std::fs::create_dir(dir.path().join("empty")).unwrap();
        std::fs::write(dir.path().join("top.txt"), b"12345").unwrap();
        std::fs::write(deep.join("low.txt"), vec![7; 70_000]).unwrap();
        // Enough entries in one folder for more than one buffer.
        let many = dir.path().join("many");
        std::fs::create_dir(&many).unwrap();
        for i in 0..3000 {
            std::fs::write(
                many.join(format!("a rather long name for file {i}.txt")),
                b"x",
            )
            .unwrap();
        }
        std::os::unix::fs::symlink(dir.path().join("a"), dir.path().join("link")).unwrap();
        let go = std::sync::atomic::AtomicBool::new(false);
        let bulk = super::folder_size(dir.path(), &go);
        assert_eq!(bulk, super::super::walk_size(dir.path(), &go));
        assert_eq!(bulk.0, 3 + 3000);
        assert_eq!(super::folder_size(&dir.path().join("missing"), &go), (0, 0));
    }
}
