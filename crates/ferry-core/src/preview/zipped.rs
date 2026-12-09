//! Files packed in a ZIP, read for the preview. One stored as it is is read in place, a range at
//! a time (`stored_span`, `crate::device_reader::PartReader`); a compressed one is unpacked as it
//! is read, into a scratch file (`extracted`), so no size of it is held in memory. A picture is
//! read into memory instead (`read_inner`), with no scratch file.
//!
//! A RAR, 7z or tar (`packed::is_packed`, by its name) is read the same way through `packed`:
//! nothing in one is stored as it is, so each file is unpacked.

use crate::device::Device;
use crate::preview::{archive, packed, password};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// The piece of a stored file copied at a time.
const COPY: u64 = 4 * 1024 * 1024;

fn key(dev: &Device, path: &str, size: u64, name: &str) -> String {
    format!("{}:{}\n{path}\n{size}\n{name}", dev.kind(), dev.label())
}

fn msg(e: impl ToString) -> String {
    e.to_string()
}

/// What's in the ZIP (or RAR, 7z or tar) at `path`, `size` bytes: only the end of a ZIP and its
/// directory are read.
pub fn list(dev: &Device, path: &str, size: u64) -> Result<archive::Listing, String> {
    password::with(dev, path, || {
        if packed::is_packed(path) {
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
    if packed::is_packed(path) {
        return password::with(dev, path, || packed::span(dev, path, size, name));
    }
    /// The key asked about and its answer.
    type Answer = (String, Option<(u64, u64)>);
    static LAST: Mutex<Option<Answer>> = Mutex::new(None);
    let key = key(dev, path, size, name);
    if let Some((k, span)) = LAST.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        if *k == key {
            return Ok(*span);
        }
    }
    let span = archive::stored_span(
        size,
        &mut |at, len| dev.read_range(path, at, len).map_err(msg),
        name,
    )?;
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
                return Err("The ZIP ends sooner than it says.".into());
            }
            Ok(data)
        }
        None if packed::is_packed(path) => packed::read(dev, path, zip_size, name, max),
        None => archive::unpack(
            zip_size,
            &mut |at, len| dev.read_range(path, at, len).map_err(msg),
            name,
            max,
        ),
    }
}

/// The scratch file name for a file in a ZIP: the key's hash, then its own name (so a viewer
/// that tells files apart by path does), with what a path can't hold made a `_`.
pub fn scratch_name(key: &str, name: &str) -> String {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    key.hash(&mut h);
    let short = name.rsplit('/').next().unwrap_or(name);
    let short: String = short
        .chars()
        .map(|c| {
            if matches!(c, '\\' | ':' | '/') {
                '_'
            } else {
                c
            }
        })
        .collect();
    format!("{:016x}-{short}", h.finish())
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
        use std::io::Write;
        match stored_span(dev, path, zip_size, name)? {
            Some((at, n)) => {
                let mut done = 0;
                while done < n {
                    let piece = dev
                        .read_range(path, at + done, COPY.min(n - done))
                        .map_err(msg)?;
                    if piece.is_empty() {
                        return Err("The ZIP ends sooner than it says.".to_string());
                    }
                    out.write_all(&piece).map_err(msg)?;
                    done += piece.len() as u64;
                }
            }
            None if packed::is_packed(path) => {
                drop(out);
                packed::extract(dev, path, zip_size, name, &part)?;
                return std::fs::rename(&part, &file).map_err(msg);
            }
            None => {
                archive::unpack_to(
                    zip_size,
                    &mut |at, len| dev.read_range(path, at, len).map_err(msg),
                    name,
                    &mut out,
                )?;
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
    /// the right one.
    #[test]
    fn a_locked_zip_is_read_with_its_password() {
        use std::io::Write;
        let dir = std::env::temp_dir().join(format!("ferry-locked-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let zip_path = dir.join("locked.zip");
        {
            let f = std::fs::File::create(&zip_path).unwrap();
            let mut z = zip::ZipWriter::new(f);
            let opts = zip::write::SimpleFileOptions::default()
                .with_aes_encryption(zip::AesMode::Aes256, "sesame");
            z.start_file("a.txt", opts).unwrap();
            z.write_all(b"inside").unwrap();
            z.finish().unwrap();
        }
        let dev = Device::new(Box::new(crate::local::Local));
        let p = crate::platform::app_path(&zip_path);
        let size = std::fs::metadata(&zip_path).unwrap().len();
        let read = || read_inner(&dev, &p, size, "a.txt", 1 << 20);
        let e = read().unwrap_err();
        assert!(password::asks(&e) && !password::wrong(&e), "{e}");
        password::remember(&dev, &p, "nope");
        let e = read().unwrap_err();
        assert!(password::wrong(&e), "{e}");
        password::remember(&dev, &p, "sesame");
        let got = read();
        password::forget(&dev, &p);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(got.unwrap(), b"inside");
    }

    #[test]
    fn stored_and_compressed_files_are_copied_out_whole() {
        use std::io::Write;
        let dir = std::env::temp_dir().join(format!("ferry-zipped-{}", std::process::id()));
        let out = dir.join("out");
        std::fs::create_dir_all(&dir).unwrap();
        // Bigger than a piece copied at a time, and not all alike, so deflate has work to do.
        let big: Vec<u8> = (0..(COPY as usize + 123_457))
            .map(|i| (i * 31 % 253) as u8)
            .collect();
        let zip_path = dir.join("a.zip");
        {
            let f = std::fs::File::create(&zip_path).unwrap();
            let mut z = zip::ZipWriter::new(f);
            let stored = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Stored);
            let deflated = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Deflated);
            z.start_file("s/big.bin", stored).unwrap();
            z.write_all(&big).unwrap();
            z.start_file("d/big.bin", deflated).unwrap();
            z.write_all(&big).unwrap();
            z.finish().unwrap();
        }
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
