//! Files packed in a ZIP, read for the preview. One stored as it is is read in place, a range at
//! a time (`stored_span`, `crate::device::reader::PartReader`); a compressed one is unpacked as it
//! is read, into a scratch file (`extracted`), so no size of it is held in memory. A picture is
//! read into memory instead (`read_inner`), with no scratch file.
//!
//! A RAR, 7z or tar (`packed::is_packed`, by its name) is read the same way through `packed`:
//! nothing in one is stored as it is, so each file is unpacked.

use crate::device::{Device, reader::RangeReader};
use crate::preview::{
    archive::{self, packed},
    password,
};
use ferry_zip::Zip;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// The piece of a stored file copied at a time.
const COPY: u64 = 4 * 1024 * 1024;
/// The piece of a compressed file unpacked at a time.
const UNPACK: usize = 256 * 1024;
/// The most room made for a file before it's unpacked into memory.
const ROOM: u64 = 16 << 20;

fn key(dev: &Device, path: &str, size: u64, name: &str) -> String {
    let changes = crate::inside::changes();
    format!("{}\n{path}\n{size}\n{name}\n{changes}", dev.key())
}

/// A ZIP whose directory is read, to be read again through any reader (`Zip::again`).
type Directory = Arc<Zip<()>>;

/// The ZIPs whose directories are kept.
const KEPT: usize = 4;

/// A reader of the archive at `path`: the file itself when it's one on the computer.
fn source<'a>(
    dev: &'a Device,
    path: &'a str,
    size: u64,
) -> Result<Box<dyn archive::ReadSeek + 'a>, String> {
    // One in another archive is read through the device.
    if dev.kind() == "pc" && !crate::inside::is_inside(path) {
        let f = std::fs::File::open(crate::platform::native(path))
            .map_err(|e| format!("Couldn't open {}: {e}", crate::device::basename(path)))?;
        return Ok(Box::new(f));
    }
    Ok(Box::new(RangeReader::of(dev, path, size)))
}

/// Runs `f` on the ZIP at `path` (`size` bytes). Its directory is read once for all the files
/// read from it, and kept for the last few ZIPs.
fn with_zip<T>(
    dev: &Device,
    path: &str,
    size: u64,
    f: impl FnOnce(&mut Zip<Box<dyn archive::ReadSeek + '_>>) -> Result<T, String>,
) -> Result<T, String> {
    static DIRS: Mutex<Vec<(String, Directory)>> = Mutex::new(Vec::new());
    let on_disk = dev.kind() == "pc" && !crate::inside::is_inside(path);
    // One of the computer's own may be replaced by another as big.
    let when = on_disk
        .then(|| {
            std::fs::metadata(crate::platform::native(path))
                .ok()?
                .modified()
                .ok()
        })
        .flatten();
    let key = format!("{}\n{when:?}", key(dev, path, size, ""));
    let src = source(dev, path, size)?;
    let found = {
        let mut dirs = DIRS.lock().unwrap_or_else(|e| e.into_inner());
        dirs.iter().position(|d| d.0 == key).map(|i| {
            let d = dirs.remove(i);
            let dir = d.1.clone();
            dirs.push(d);
            dir
        })
    };
    if let Some(dir) = found {
        return f(&mut dir.again(src));
    }
    let mut zip = archive::opened(src)?;
    let mut dirs = DIRS.lock().unwrap_or_else(|e| e.into_inner());
    dirs.retain(|d| d.0 != key);
    dirs.push((key, Arc::new(zip.again(()))));
    let over = dirs.len().saturating_sub(KEPT);
    dirs.drain(..over);
    drop(dirs);
    f(&mut zip)
}

/// The ZIP at `path` on this computer opened to keep reading from; None when it isn't one.
pub(crate) fn held(dev: &Device, path: &str, size: u64) -> Option<Zip<std::fs::File>> {
    if packed::reads(dev, path, size) {
        return None;
    }
    let file = std::fs::File::open(crate::platform::native(path)).ok()?;
    with_zip(dev, path, size, |zip| Ok(zip.again(file))).ok()
}

/// The file `name` of the ZIP at `path` unpacked into `out` as it's read, and checked. `read` is
/// told the size of each piece, and `stop` ends it between two.
fn unpack_into(
    dev: &Device,
    path: &str,
    size: u64,
    name: &str,
    out: &mut dyn Write,
    read: &mut dyn FnMut(u64),
    stop: &AtomicBool,
) -> Result<(), String> {
    with_zip(dev, path, size, |zip| {
        let i = archive::find(zip, name)?;
        let mut f = archive::reader(zip, i, name)?;
        let mut piece = vec![0; UNPACK];
        loop {
            if stop.load(Ordering::Relaxed) {
                return Err("Stopped.".into());
            }
            // Its end is where the data is checked.
            let n = f
                .read(&mut piece)
                .map_err(|e| archive::zip_error(name, e))?;
            if n == 0 {
                return Ok(());
            }
            out.write_all(&piece[..n]).map_err(msg)?;
            read(n as u64);
        }
    })
}

/// The file `name` of the ZIP at `path` unpacked into memory, and checked; None when it's more
/// than `max` bytes.
fn unpacked(
    dev: &Device,
    path: &str,
    size: u64,
    name: &str,
    max: u64,
) -> Result<Option<Vec<u8>>, String> {
    with_zip(dev, path, size, |zip| {
        let i = archive::find(zip, name)?;
        let mut f = archive::reader(zip, i, name)?;
        if f.size() > max {
            return Ok(None);
        }
        // A damaged directory can say any size.
        let mut out = Vec::with_capacity(f.size().min(ROOM) as usize);
        f.read_to_end(&mut out)
            .map_err(|e| archive::zip_error(name, e))?;
        Ok(Some(out))
    })
}

/// The whole file `name` of the archive at `path`, its checksum checked, one stored as it is
/// too (`read_inner` shows that one as it lies). None when the archive isn't a ZIP.
pub(crate) fn whole(
    dev: &Device,
    path: &str,
    size: u64,
    name: &str,
) -> Result<Option<Vec<u8>>, String> {
    if packed::reads(dev, path, size) {
        return Ok(None);
    }
    password::with(dev, path, || unpacked(dev, path, size, name, u64::MAX))
}

/// The file `name` of the ZIP at `path` unpacked into the file `to`, made or replaced,
/// with no scratch copy; `read` and `stop` as `Device::read_to` has them. False, with nothing
/// done, when the archive isn't a ZIP.
pub(crate) fn unpacked_to(
    dev: &Device,
    path: &str,
    size: u64,
    name: &str,
    to: &Path,
    read: &mut dyn FnMut(u64),
    stop: &AtomicBool,
) -> Result<bool, String> {
    if packed::reads(dev, path, size) {
        return Ok(false);
    }
    password::with(dev, path, || {
        let mut out = std::fs::File::create(to).map_err(|e| format!("{}: {e}", to.display()))?;
        unpack_into(dev, path, size, name, &mut out, read, stop)
    })?;
    Ok(true)
}

fn msg(e: impl ToString) -> String {
    e.to_string()
}

/// What's in the ZIP (or RAR, 7z or tar) at `path`, `size` bytes: only the end of a ZIP and its
/// directory are read.
pub fn list(dev: &Device, path: &str, size: u64) -> Result<archive::Listing, String> {
    password::with(dev, path, || {
        if packed::reads(dev, path, size) {
            return packed::list(dev, path, size);
        }
        archive::list(size, &mut |at, len| {
            dev.read_range(path, at, len).map_err(msg)
        })
    })
}

/// Where the file `name` lies in the ZIP, as (offset, length), when it's stored as it is. The
/// last answer is kept, as a viewer asks a piece at a time.
pub fn stored_span(
    dev: &Device,
    path: &str,
    size: u64,
    name: &str,
) -> Result<Option<(u64, u64)>, String> {
    if packed::reads(dev, path, size) {
        return password::with(dev, path, || packed::span(dev, path, size, name));
    }
    /// The key asked about and its answer.
    type Answer = (String, Option<(u64, u64)>);
    static LAST: Mutex<Option<Answer>> = Mutex::new(None);
    let key = key(dev, path, size, name);
    if let Some((k, span)) = LAST.lock().unwrap_or_else(|e| e.into_inner()).as_ref()
        && *k == key
    {
        return Ok(*span);
    }
    let span = with_zip(dev, path, size, |zip| archive::span_in(zip, name))?;
    *LAST.lock().unwrap_or_else(|e| e.into_inner()) = Some((key, span));
    Ok(span)
}

/// The file `name` packed in the ZIP, read into memory: a stored one from where it lies, a
/// compressed one unpacked as it's read. Refused when it's more than `max` bytes.
pub fn read_inner(
    dev: &Device,
    path: &str,
    zip_size: u64,
    name: &str,
    max: u64,
) -> Result<Vec<u8>, String> {
    password::with(dev, path, || read_inner_now(dev, path, zip_size, name, max))
}

fn read_inner_now(
    dev: &Device,
    path: &str,
    zip_size: u64,
    name: &str,
    max: u64,
) -> Result<Vec<u8>, String> {
    let too_big = || format!("{name} is too big to show from inside the archive.");
    match stored_span(dev, path, zip_size, name)? {
        Some((_, n)) if n > max => Err(too_big()),
        Some((at, n)) => {
            let data = dev.read_range(path, at, n).map_err(msg)?;
            if (data.len() as u64) < n {
                return Err("The archive ends sooner than it says.".into());
            }
            Ok(data)
        }
        None if packed::reads(dev, path, zip_size) => packed::read(dev, path, zip_size, name, max),
        None => unpacked(dev, path, zip_size, name, max)?.ok_or_else(too_big),
    }
}

/// The scratch file name for a file in a ZIP: the key's hash, then its own name (so a viewer
/// that tells files apart by path does).
pub fn scratch_name(key: &str, name: &str) -> String {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    key.hash(&mut h);
    format!("{:016x}-{}", h.finish(), plain_name(name))
}

/// The last name in the path `name`, with what a path can't hold made a `_`.
pub(crate) fn plain_name(name: &str) -> String {
    let short = name.rsplit('/').next().unwrap_or(name);
    short
        .chars()
        .map(|c| {
            if matches!(c, '\\' | ':' | '/') {
                '_'
            } else {
                c
            }
        })
        .collect()
}

/// The file `name` packed in the ZIP copied out into `dir`: a stored one a piece at a time, a
/// compressed one unpacked as it's read, so neither is held in memory whole. A copy already in
/// `dir` is used again; the caller removes `dir` when it's done with the files.
pub fn extracted(
    dev: &Device,
    path: &str,
    zip_size: u64,
    name: &str,
    dir: &Path,
) -> Result<PathBuf, String> {
    password::with(dev, path, || extracted_now(dev, path, zip_size, name, dir))
}

fn extracted_now(
    dev: &Device,
    path: &str,
    zip_size: u64,
    name: &str,
    dir: &Path,
) -> Result<PathBuf, String> {
    let key = key(dev, path, zip_size, name);
    std::fs::create_dir_all(dir).map_err(msg)?;
    let file = dir.join(scratch_name(&key, name));
    if file.is_file() {
        return Ok(file);
    }
    // Written under another name and moved, so a half-made copy is never taken for a whole one.
    let part = file.with_extension("part");
    let made = (|| {
        let mut out = std::fs::File::create(&part).map_err(msg)?;
        match stored_span(dev, path, zip_size, name)? {
            Some((at, n)) => {
                let mut done = 0;
                while done < n {
                    let piece = dev
                        .read_range(path, at + done, COPY.min(n - done))
                        .map_err(msg)?;
                    if piece.is_empty() {
                        return Err("The archive ends sooner than it says.".to_string());
                    }
                    out.write_all(&piece).map_err(msg)?;
                    done += piece.len() as u64;
                }
            }
            None if packed::reads(dev, path, zip_size) => {
                drop(out);
                packed::extract(dev, path, zip_size, name, &part)?;
                return std::fs::rename(&part, &file).map_err(msg);
            }
            None => {
                let go = AtomicBool::new(false);
                unpack_into(dev, path, zip_size, name, &mut out, &mut |_| {}, &go)?;
            }
        }
        out.flush().map_err(msg)?;
        std::fs::rename(&part, &file).map_err(msg)
    })();
    if let Err(e) = made {
        let _ = std::fs::remove_file(&part);
        return Err(e);
    }
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scratch_files_are_told_apart_and_safe() {
        let a = scratch_name("k1", "d/x:y.txt");
        assert!(a.ends_with("-x_y.txt"), "{a}");
        assert_ne!(a, scratch_name("k2", "d/x:y.txt"));
        assert_eq!(a, scratch_name("k1", "d/x:y.txt"));
    }

    /// A locked file asks for the password, says when the one given is wrong, and is read with
    /// the right one, whichever way it's locked.
    #[test]
    fn a_locked_zip_is_read_with_its_password() {
        let dir = std::env::temp_dir().join(format!("ferry-locked-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let made = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../ferry-zip/tests/data");
        for name in ["zipcrypto.zip", "aes128.zip", "aes256.zip"] {
            let zip_path = dir.join(name);
            std::fs::copy(made.join(name), &zip_path).unwrap();
            let dev = Device::new(Box::new(crate::local::Local));
            let p = crate::platform::app_path(&zip_path);
            let size = std::fs::metadata(&zip_path).unwrap().len();
            let read = || read_inner(&dev, &p, size, "short.txt", 1 << 20);
            let e = read().unwrap_err();
            assert!(password::asks(&e) && !password::wrong(&e), "{name}: {e}");
            password::remember(&dev, &p, "nope");
            let e = read().unwrap_err();
            assert!(password::wrong(&e), "{name}: {e}");
            password::remember(&dev, &p, "sesame");
            let got = read();
            let out = extracted(&dev, &p, size, "docs/words.txt", &dir.join("out"));
            password::forget(&dev, &p);
            assert_eq!(got.unwrap(), b"inside", "{name}");
            let words = std::fs::read_to_string(out.unwrap()).unwrap();
            assert_eq!(words.lines().count(), 400, "{name}");
            assert!(words.starts_with("line 0 of the words\n"), "{name}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn stored_and_compressed_files_are_copied_out_whole() {
        let dir = std::env::temp_dir().join(format!("ferry-zipped-{}", std::process::id()));
        let out = dir.join("out");
        std::fs::create_dir_all(&dir).unwrap();
        // Bigger than a piece copied at a time, and not all alike, so deflate has work to do.
        let big: Vec<u8> = (0..(COPY as usize + 123_457))
            .map(|i| (i * 31 % 253) as u8)
            .collect();
        let zip_path = dir.join("a.zip");
        let zip = ferry_zip::write([("s/big.bin", &big[..], false), ("d/big.bin", &big, true)]);
        std::fs::write(&zip_path, zip.unwrap()).unwrap();
        let dev = Device::new(Box::new(crate::local::Local));
        let p = crate::platform::app_path(&zip_path);
        let size = std::fs::metadata(&zip_path).unwrap().len();
        assert!(stored_span(&dev, &p, size, "s/big.bin").unwrap().is_some());
        assert!(stored_span(&dev, &p, size, "d/big.bin").unwrap().is_none());
        for name in ["s/big.bin", "d/big.bin"] {
            let f = extracted(&dev, &p, size, name, &out).unwrap();
            assert!(std::fs::read(&f).unwrap() == big, "{name}");
        }
        let missing = extracted(&dev, &p, size, "nope.bin", &out);
        assert!(missing.is_err());
        // Read into memory too, whole, and refused over the cap.
        for name in ["s/big.bin", "d/big.bin"] {
            assert!(
                read_inner(&dev, &p, size, name, 1 << 30).unwrap() == big,
                "{name}"
            );
            assert!(read_inner(&dev, &p, size, name, 1000).is_err(), "{name}");
        }
        // Nothing half-made is left behind.
        let left: Vec<_> = std::fs::read_dir(&out)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.path().extension().is_some_and(|x| x == "part"))
            .collect();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(left.is_empty());
    }
}
