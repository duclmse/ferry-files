//! Books, many at a time, read and written through a `Device`: the EPUBs under a folder, each
//! one's info for the library, checks, info changes and shrinking. The work on each book is in
//! `batch.rs`.

use super::{batch, epub};
use crate::device::{self, DevError, Device};
use crate::files::find::{find_in, Matches, Query};
use crate::msg;

/// Every EPUB under `dir`, nearest first. Slow: it walks the folder.
pub fn library(dev: &Device, dir: &str, hidden: bool) -> Matches {
    let mut m = find_in(
        dev,
        dir,
        &Query::text(".epub"),
        hidden,
        5000,
        std::time::Duration::from_secs(90),
    );
    m.entries
        .retain(|e| !e.dir && e.name.to_lowercase().ends_with(".epub"));
    m
}

/// A book's title, authors and so on, for the library. Remembered on the computer until the
/// file changes (`batch::cached`). Slow: it reads the book.
pub fn info(
    src: &str,
    dev: &Device,
    path: &str,
    size: u64,
    mtime: i64,
) -> Result<batch::Info, String> {
    if let Some(i) = batch::cached(src, path, size, mtime) {
        return Ok(i);
    }
    let info = batch::info_from(
        crate::device_reader::DeviceReader::of(dev, path, size),
        path,
    );
    batch::remember(src, path, size, mtime, &info);
    Ok(info)
}

/// What's wrong with a book. Slow.
pub fn check(dev: &Device, path: &str) -> Result<Vec<epub::Issue>, String> {
    let size = dev
        .stat(path)
        .map_err(msg)?
        .ok_or_else(|| format!("No such file: {path}"))?
        .size;
    Ok(batch::check_from(
        crate::device_reader::DeviceReader::of(dev, path, size),
        path,
    ))
}

/// Changes a book's info (see `batch::Change`) and writes it back, backing up the old file.
/// Gives whether it changed, and whether a backup was made. Slow.
pub fn change(dev: &Device, path: &str, change: &batch::Change) -> Result<(bool, bool), String> {
    let (data, version) = dev.read(path).map_err(msg)?;
    let Some(new) = batch::change(&data, path, change)? else {
        return Ok((false, false));
    };
    let r = dev.write(path, &new, Some(&version), false).map_err(msg)?;
    Ok((true, r.backup.is_some()))
}

/// Makes a smaller copy of a book next to it, named "… (smaller).epub"; the book itself is left
/// alone. Gives what it saved, and the copy (None when it wouldn't be smaller). Slow.
pub fn shrink(
    dev: &Device,
    path: &str,
    max_side: u32,
    quality: u8,
) -> Result<(batch::Shrunk, Option<String>), String> {
    let (data, _) = dev.read(path).map_err(msg)?;
    let (bytes, shrunk) = batch::shrink(&data, path, max_side.max(200), quality.clamp(30, 95))?;
    if shrunk.after >= shrunk.before {
        return Ok((shrunk, None));
    }
    let to = device::join(
        &device::dirname(path),
        &batch::smaller_name(device::basename(path)),
    );
    dev.write(&to, &bytes, None, true).map_err(|e| match e {
        DevError::Conflict(_) => format!(
            "{} is already there. Delete or rename it first.",
            device::basename(&to)
        ),
        e => e.to_string(),
    })?;
    Ok((shrunk, Some(to)))
}
