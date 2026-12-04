//! Files packed in a ZIP, read for the preview: one stored as it is is read in place, a range at
//! a time; a compressed one is unpacked (up to `UNPACK_MAX`) and kept for a minute after its last
//! use, as a viewer asks for it a piece at a time. A file can also be copied out to a scratch
//! folder, for a viewer that wants a file of its own.

use crate::device::Device;
use crate::idle::{drop_when_idle, Slot};
use crate::preview::archive;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// A compressed file in a ZIP is unpacked whole for the preview up to this size.
pub const UNPACK_MAX: u64 = 64 * 1024 * 1024;

/// How long the last unpacked file is kept.
const KEEP: Duration = Duration::from_secs(60);

/// The piece of a stored file copied at a time.
const COPY: u64 = 4 * 1024 * 1024;

/// Whether a file `size` bytes unpacked is too big to show from inside the ZIP: one that's
/// stored can be read in place at any size, one that's compressed has to be unpacked.
pub fn too_big(size: u64, stored: bool) -> bool {
    size > UNPACK_MAX && !stored
}

fn key(dev: &Device, path: &str, size: u64, name: &str) -> String {
    format!("{}:{}\n{path}\n{size}\n{name}", dev.kind(), dev.label())
}

fn msg(e: impl ToString) -> String {
    e.to_string()
}

/// The file `name` packed in the ZIP at `path` (`size` bytes), unpacked. The last one is kept for
/// a minute after its last use.
pub fn unpacked(dev: &Device, path: &str, size: u64, name: &str) -> Result<Arc<Vec<u8>>, String> {
    static LAST: Slot<(String, Arc<Vec<u8>>)> = Mutex::new(None);
    let key = key(dev, path, size, name);
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(((k, data), used)) = last.as_mut() {
        if *k == key {
            *used = Instant::now();
            return Ok(data.clone());
        }
    }
    let watched = last.is_some();
    *last = None;
    let data = Arc::new(archive::unpack(
        size,
        &mut |at, len| dev.read_range(path, at, len).map_err(msg),
        name,
        UNPACK_MAX,
    )?);
    *last = Some(((key, data.clone()), Instant::now()));
    if !watched {
        drop_when_idle(&LAST, KEEP, || {});
    }
    Ok(data)
}

/// Where the file `name` lies in the ZIP, as (offset, length), when it's stored as it is. The
/// last answer is kept, as a viewer asks a piece at a time.
pub fn stored_span(
    dev: &Device,
    path: &str,
    size: u64,
    name: &str,
) -> Result<Option<(u64, u64)>, String> {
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

/// Up to `len` bytes from `start` of the file `name` packed in the ZIP at `path` (`zip_size`
/// bytes): read in place when it's stored, else from the unpacked copy.
pub fn read_part(
    dev: &Device,
    path: &str,
    zip_size: u64,
    name: &str,
    start: u64,
    len: u64,
) -> Result<Vec<u8>, String> {
    if let Some((at, n)) = stored_span(dev, path, zip_size, name)? {
        return if start >= n {
            Ok(vec![])
        } else {
            dev.read_range(path, at + start, len.min(n - start))
                .map_err(msg)
        };
    }
    let data = unpacked(dev, path, zip_size, name)?;
    let from = (start as usize).min(data.len());
    let to = (start.saturating_add(len) as usize).min(data.len());
    Ok(data[from..to].to_vec())
}

/// The whole file, as `read_part` reads it.
pub fn read_all(dev: &Device, path: &str, zip_size: u64, name: &str) -> Result<Vec<u8>, String> {
    read_part(dev, path, zip_size, name, 0, u64::MAX)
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

/// The file `name` packed in the ZIP copied out into `dir`: a stored one a piece at a time, so
/// its size isn't held in memory, a compressed one up to `UNPACK_MAX`. A copy already in `dir` is
/// used again; the caller removes `dir` when it's done with the files.
pub fn extracted(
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
            None => out
                .write_all(&unpacked(dev, path, zip_size, name)?)
                .map_err(msg)?,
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
    fn only_a_compressed_file_can_be_too_big() {
        assert!(too_big(UNPACK_MAX + 1, false));
        assert!(!too_big(UNPACK_MAX, false));
        assert!(!too_big(u64::MAX, true));
    }

    #[test]
    fn scratch_files_are_told_apart_and_safe() {
        let a = scratch_name("k1", "d/x:y.txt");
        assert!(a.ends_with("-x_y.txt"), "{a}");
        assert_ne!(a, scratch_name("k2", "d/x:y.txt"));
        assert_eq!(a, scratch_name("k1", "d/x:y.txt"));
    }
}
