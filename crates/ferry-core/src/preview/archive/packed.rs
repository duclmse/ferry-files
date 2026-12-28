//! Archives other than ZIP (RAR, 7z and tar, plain or compressed, disc images, and a file in a `.gz`), read with `ferry-ext-archive`
//! (feature `archive`) so that the preview, the column view and scripts show and read them as
//! they do a ZIP (`zipped`), and made ZIPs (`to_zip`). Which is which goes by the archive's name
//! (`is_packed`).
//!
//! A phone's or server's archive is read where it is, a range at a time (`DeviceReader`): a 7z's
//! header at its end, a tar's or RAR's header before each file, and a file held as it is (a plain
//! tar's, a RAR's stored one) in place, as a ZIP's stored file is (`span`). A compressed tar is
//! unpacked from its start up to the file, and a `.gz` whole, to know its size. Only a RAR's compressed file needs the archive on the
//! computer, as `rarchive` reads nothing else: it's copied to this run's scratch folder, whole, and
//! the copy is used again while the file keeps its size. A few copies are kept; older ones go. A
//! RAR in parts is read whole only on the computer, where its other parts lie beside it.
//!
//! A program (`.exe`) may be a RAR that unpacks itself: the program that does it, then the RAR.
//! It's looked for (`start`) only when a program is opened as an archive, as most hold none, and
//! never run. What reads one says so by `reads`; `is_packed` stays false for it, so a program
//! isn't shown as a folder. `rarchive` gets a copy of the RAR's part alone.

use crate::device::Device;
use crate::preview::archive::Listing;
use std::path::Path;
use std::sync::atomic::AtomicBool;
#[cfg(feature = "archive")]
use {
    crate::device,
    crate::preview::archive::{LIST_MAX, Packed},
    std::path::PathBuf,
};

/// Copies kept of other devices' archives, besides the one in use.
#[cfg(feature = "archive")]
const KEPT: usize = 3;

#[cfg(not(feature = "archive"))]
const NOT_BUILT: &str = "This copy of Ferry was built without RAR, 7z, tar, ISO and gzip archives.";

/// Whether a file of this name is an archive read here: `.rar`, `.cbr`, `.7z`, `.cb7`, `.tar`,
/// `.cbt`, `.tar.gz`, `.tgz`, `.tar.bz2`, `.iso`, `.gz`… False for all when built without them.
pub fn is_packed(name: &str) -> bool {
    #[cfg(feature = "archive")]
    {
        ferry_ext_archive::Format::of(device::basename(name)).is_some()
    }
    #[cfg(not(feature = "archive"))]
    {
        let _ = name;
        false
    }
}

/// Whether a file of this name is a program that may have an archive in it.
pub fn is_program(name: &str) -> bool {
    name.len() > 4 && name.to_ascii_lowercase().ends_with(".exe")
}

/// Whether the files in an archive of this name can only be read: any but a ZIP's, and a
/// program's whatever it holds.
pub fn only_read(name: &str) -> bool {
    is_packed(name) || is_program(name)
}

/// Whether the archive at `path` on `dev` (`size` bytes) is read here rather than as a ZIP: by its
/// name, or for a program, by whether there's a RAR in it.
pub fn reads(dev: &Device, path: &str, size: u64) -> bool {
    is_packed(path) || is_program(path) && matches!(start(dev, path, size), Ok(Some(_)))
}

/// Where the RAR in the program at `path` starts, None when there's none. The last few answers are
/// kept, as each read of the archive asks.
pub fn start(dev: &Device, path: &str, size: u64) -> Result<Option<u64>, String> {
    #[cfg(feature = "archive")]
    {
        use std::sync::Mutex;
        static LAST: Mutex<Vec<(String, Option<u64>)>> = Mutex::new(Vec::new());
        let key = key(dev, path, size);
        let kept = |l: &[(String, Option<u64>)]| l.iter().find(|k| k.0 == key).map(|k| k.1);
        if let Some(at) = kept(&LAST.lock().unwrap_or_else(|e| e.into_inner())) {
            return Ok(at);
        }
        let bad = |e: std::io::Error| format!("Couldn't read {}: {e}", device::basename(path));
        let at = match on_computer(dev, path) {
            Some(file) => {
                std::fs::File::open(file).and_then(|mut f| ferry_ext_archive::rar::start(&mut f))
            }
            None => ferry_ext_archive::rar::start(&mut ranges(
                dev,
                path,
                size,
                ferry_ext_archive::Format::Rar,
            )),
        }
        .map_err(bad)?;
        let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
        if last.len() >= 8 {
            last.remove(0);
        }
        last.push((key, at));
        Ok(at)
    }
    #[cfg(not(feature = "archive"))]
    {
        let _ = (dev, path, size);
        Ok(None)
    }
}

/// What an answer about the archive at `path` is kept by.
#[cfg(feature = "archive")]
fn key(dev: &Device, path: &str, size: u64) -> String {
    // One of the computer's own may be replaced by another as big.
    let when = on_computer(dev, path).and_then(|f| std::fs::metadata(f).ok()?.modified().ok());
    format!(
        "{}\n{path}\n{size}\n{when:?}\n{}",
        dev.key(),
        crate::inside::changes()
    )
}

/// The RAR in the program at `path`, as a reader of it alone, and where it starts.
#[cfg(feature = "archive")]
type InProgram<'a> = (
    ferry_ext_archive::rar::From<Box<dyn ferry_ext_archive::ReadSeek + 'a>>,
    u64,
);

#[cfg(feature = "archive")]
fn in_program<'a>(dev: &'a Device, path: &'a str, size: u64) -> Result<InProgram<'a>, String> {
    let name = device::basename(path);
    let at = start(dev, path, size)?.ok_or_else(|| format!("{name} has no RAR archive in it."))?;
    let bad = |e: std::io::Error| format!("Couldn't read {name}: {e}");
    let r: Box<dyn ferry_ext_archive::ReadSeek + 'a> = match on_computer(dev, path) {
        Some(file) => Box::new(std::io::BufReader::new(
            std::fs::File::open(file).map_err(bad)?,
        )),
        None => Box::new(ranges(dev, path, size, ferry_ext_archive::Format::Rar)),
    };
    Ok((ferry_ext_archive::rar::From::new(r, at).map_err(bad)?, at))
}

#[cfg(feature = "archive")]
fn format_of(path: &str) -> Result<ferry_ext_archive::Format, String> {
    let name = device::basename(path);
    if is_program(name) {
        return Ok(ferry_ext_archive::Format::Rar);
    }
    ferry_ext_archive::Format::of(name)
        .ok_or_else(|| format!("{name} isn't a RAR, 7z, tar, ISO or gzip archive."))
}

/// The scratch folder for other devices' archives: this run's own.
#[cfg(feature = "archive")]
fn copies_dir() -> PathBuf {
    std::env::temp_dir().join(format!("ferry-archives-{}", std::process::id()))
}

/// The archive at `path` (`size` bytes) as a file on the computer, copied there first when it's
/// on another device, or in a program (the RAR alone).
#[cfg(feature = "archive")]
fn local(dev: &Device, path: &str, size: u64) -> Result<PathBuf, String> {
    let program = is_program(path);
    if let Some(file) = on_computer(dev, path).filter(|_| !program) {
        return Ok(file);
    }
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    key(dev, path, size).hash(&mut h);
    // In a folder of its own under its own name, which is what messages about it say.
    let copies = copies_dir();
    let dir = copies.join(format!("{:016x}", h.finish()));
    let file = dir.join(crate::preview::archive::zipped::plain_name(path));
    if file.is_file() {
        return Ok(file);
    }
    forget_old(&copies);
    std::fs::create_dir_all(&dir).map_err(|e| format!("Couldn't make a copy: {e}"))?;
    // Copied under another name and moved, so a half-made copy is never taken for a whole one.
    let part = file.with_extension("part");
    let name = device::basename(path);
    if program {
        let (mut r, _) = in_program(dev, path, size)?;
        let copied = std::fs::File::create(&part).and_then(|mut to| std::io::copy(&mut r, &mut to));
        if let Err(e) = copied {
            let _ = std::fs::remove_file(&part);
            return Err(format!(
                "Couldn't copy the archive in {name} to read it: {e}"
            ));
        }
    } else {
        dev.read_to(path, &part, &mut |_| {}, &AtomicBool::new(false))
            .map_err(|e| format!("Couldn't copy {name} to read it: {e}"))?;
    }
    std::fs::rename(&part, &file).map_err(|e| format!("Couldn't make a copy: {e}"))?;
    Ok(file)
}

/// The oldest copies in `dir` go, all but the newest `KEPT`.
#[cfg(feature = "archive")]
fn forget_old(dir: &Path) {
    let Ok(read) = std::fs::read_dir(dir) else {
        return;
    };
    let mut copies: Vec<(std::time::SystemTime, PathBuf)> = read
        .filter_map(|e| e.ok())
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
        .collect();
    copies.sort_by_key(|c| std::cmp::Reverse(c.0));
    for (_, p) in copies.into_iter().skip(KEPT) {
        let _ = std::fs::remove_dir_all(p);
    }
}

/// The archive read by its path, when it's on the computer.
#[cfg(feature = "archive")]
fn on_computer(dev: &Device, path: &str) -> Option<PathBuf> {
    // One in another archive is read through the device.
    (dev.kind() == "pc" && !crate::inside::is_inside(path)).then(|| crate::platform::native(path))
}

/// A reader of the archive at `path` on another device, a range at a time. Headers read a file
/// at a time (a RAR's, a plain tar's) take smaller ranges than a stream unpacked as it goes.
#[cfg(feature = "archive")]
fn ranges<'a>(
    dev: &'a Device,
    path: &'a str,
    size: u64,
    format: ferry_ext_archive::Format,
) -> crate::device::reader::DeviceReader<'a> {
    use ferry_ext_archive::Format;
    let chunk = match format {
        Format::Rar | Format::Tar | Format::Iso => 64 * 1024,
        _ => crate::device::reader::CHUNK,
    };
    crate::device::reader::RangeReader::with_chunk(
        Box::new(move |at, len| {
            dev.read_range(path, at, len)
                .map_err(|e| std::io::Error::other(e.to_string()))
        }),
        size,
        chunk,
    )
}

/// What's in the archive, kept for the last one asked about: `span` asks it for each file read.
#[cfg(feature = "archive")]
fn listing(
    dev: &Device,
    path: &str,
    size: u64,
) -> Result<std::sync::Arc<ferry_ext_archive::Listing>, String> {
    use std::sync::{Arc, Mutex};
    type Kept = (String, Arc<ferry_ext_archive::Listing>);
    static LAST: Mutex<Option<Kept>> = Mutex::new(None);
    let key = key(dev, path, size);
    if let Some((k, l)) = LAST.lock().unwrap_or_else(|e| e.into_inner()).as_ref()
        && *k == key
    {
        return Ok(l.clone());
    }
    let format = format_of(path)?;
    let name = device::basename(path);
    let l = match on_computer(dev, path) {
        _ if is_program(name) => {
            let (mut r, at) = in_program(dev, path, size)?;
            match ferry_ext_archive::list_in(&mut r, name, format, LIST_MAX) {
                Ok(mut l) => {
                    // Read in place, a file lies as far in as it does in the program.
                    for i in &mut l.items {
                        i.at = i.at.and_then(|i| i.checked_add(at));
                    }
                    l
                }
                Err(_) => ferry_ext_archive::list(&local(dev, path, size)?, format, LIST_MAX)?,
            }
        }
        Some(file) => ferry_ext_archive::list(&file, format, LIST_MAX)?,
        None => {
            match ferry_ext_archive::list_in(
                &mut ranges(dev, path, size, format),
                name,
                format,
                LIST_MAX,
            ) {
                // Some RARs' headers alone don't give their names (when they're locked, say).
                Err(_) if format == ferry_ext_archive::Format::Rar => {
                    ferry_ext_archive::list(&local(dev, path, size)?, format, LIST_MAX)?
                }
                got => got?,
            }
        }
    };
    let l = Arc::new(l);
    *LAST.lock().unwrap_or_else(|e| e.into_inner()) = Some((key, l.clone()));
    Ok(l)
}

/// What's in the archive at `path` on `dev` (`size` bytes), as a ZIP's listing gives it. A
/// plain tar's files and a RAR's held as they are are `stored`: read in place (`span`).
pub fn list(dev: &Device, path: &str, size: u64) -> Result<Listing, String> {
    #[cfg(feature = "archive")]
    {
        let l = listing(dev, path, size)?;
        Ok(Listing {
            items: l
                .items
                .iter()
                .map(|i| Packed {
                    name: i.name.clone(),
                    size: i.size,
                    packed: i.packed,
                    dir: i.dir,
                    mtime: match i.changed {
                        ferry_ext_archive::When::Unknown => 0,
                        ferry_ext_archive::When::Utc(at) => at,
                        ferry_ext_archive::When::Local(at) => {
                            crate::preview::archive::from_local(at)
                        }
                    },
                    stored: i.at.is_some(),
                    crc: None,
                })
                .collect(),
            total: l.total,
        })
    }
    #[cfg(not(feature = "archive"))]
    {
        let _ = (dev, path, size);
        Err(NOT_BUILT.into())
    }
}

/// Where the file `name` lies in the archive as it is, as (offset, length), when it does: then
/// it's read in place, as a ZIP's stored file is. None for one compressed, or past the first
/// `LIST_MAX` in the archive.
pub fn span(dev: &Device, path: &str, size: u64, name: &str) -> Result<Option<(u64, u64)>, String> {
    #[cfg(feature = "archive")]
    {
        let want = name.trim_start_matches('/');
        Ok(listing(dev, path, size)?
            .items
            .iter()
            .find(|i| i.name == want && !i.dir)
            .and_then(|i| Some((i.at?, i.size))))
    }
    #[cfg(not(feature = "archive"))]
    {
        let _ = (dev, path, size, name);
        Ok(None)
    }
}

/// `by_file` with the archive on the computer, else `by_ranges` reading it where it is; a RAR's
/// compressed file is unpacked from a copy on the computer.
#[cfg(feature = "archive")]
fn reading<T>(
    dev: &Device,
    path: &str,
    size: u64,
    name: &str,
    by_file: impl FnOnce(&Path, ferry_ext_archive::Format) -> Result<T, String>,
    by_ranges: impl FnOnce(
        &mut dyn ferry_ext_archive::ReadSeek,
        &str,
        ferry_ext_archive::Format,
    ) -> Result<T, String>,
) -> Result<T, String> {
    let format = format_of(path)?;
    if is_program(path) {
        return by_file(&local(dev, path, size)?, format);
    }
    if let Some(file) = on_computer(dev, path) {
        return by_file(&file, format);
    }
    let rar = format == ferry_ext_archive::Format::Rar;
    if rar && !matches!(span(dev, path, size, name), Ok(Some(_))) {
        return by_file(&local(dev, path, size)?, format);
    }
    by_ranges(
        &mut ranges(dev, path, size, format),
        device::basename(path),
        format,
    )
}

/// The file `name` in the archive, read into memory. Refused when it's more than `max` bytes.
pub fn read(dev: &Device, path: &str, size: u64, name: &str, max: u64) -> Result<Vec<u8>, String> {
    #[cfg(feature = "archive")]
    {
        reading(
            dev,
            path,
            size,
            name,
            |file, format| ferry_ext_archive::read(file, format, name, max),
            |r, archive, format| ferry_ext_archive::read_in(r, archive, format, name, max),
        )
    }
    #[cfg(not(feature = "archive"))]
    {
        let _ = (dev, path, size, name, max);
        Err(NOT_BUILT.into())
    }
}

/// Up to `len` bytes from `start` of the file `name` in the archive, and how big the file is
/// unpacked. Refused when the bytes asked for are more than `max`.
pub fn read_part(
    dev: &Device,
    path: &str,
    size: u64,
    name: &str,
    start: u64,
    len: u64,
    max: u64,
) -> Result<(Vec<u8>, u64), String> {
    #[cfg(feature = "archive")]
    {
        if let Ok(Some((at, n))) = span(dev, path, size, name) {
            let want = len.min(n.saturating_sub(start));
            if want > max {
                return Err(format!(
                    "{name}: that's more than the {} MB read at once.",
                    max / 1024 / 1024
                ));
            }
            let data = dev
                .read_range(path, at + start.min(n), want)
                .map_err(|e| e.to_string())?;
            return Ok((data, n));
        }
        reading(
            dev,
            path,
            size,
            name,
            |file, format| ferry_ext_archive::read_part(file, format, name, start, len, max),
            |r, archive, format| {
                ferry_ext_archive::read_part_in(r, archive, format, name, start, len, max)
            },
        )
    }
    #[cfg(not(feature = "archive"))]
    {
        let _ = (dev, path, size, name, start, len, max);
        Err(NOT_BUILT.into())
    }
}

/// The file `name` in the archive unpacked into the file `to` on the computer. How many bytes
/// were written; nothing is left at `to` when it fails.
pub fn extract(dev: &Device, path: &str, size: u64, name: &str, to: &Path) -> Result<u64, String> {
    #[cfg(feature = "archive")]
    {
        reading(
            dev,
            path,
            size,
            name,
            |file, format| ferry_ext_archive::extract(file, format, name, to),
            |r, archive, format| ferry_ext_archive::extract_in(r, archive, format, name, to),
        )
    }
    #[cfg(not(feature = "archive"))]
    {
        let _ = (dev, path, size, name, to);
        Err(NOT_BUILT.into())
    }
}

/// Takes the files of an archive that `each` goes through.
#[cfg_attr(not(feature = "archive"), allow(dead_code))]
pub(crate) trait Takes {
    /// Whether to unpack the file `name` of `size` bytes; None to end there.
    fn next(&mut self, name: &str, size: u64) -> Result<Option<bool>, String>;
    fn data(&mut self, bytes: &[u8]) -> Result<(), String>;
    /// The file taken is whole.
    fn done(&mut self) -> Result<(), String>;
}

/// Whether several files of the archive are better unpacked with `each`: any whose files are
/// compressed together, or that `extract` would go through from its start for each.
pub(crate) fn in_one_go(dev: &Device, path: &str, size: u64) -> bool {
    #[cfg(feature = "archive")]
    {
        use ferry_ext_archive::Format;
        match format_of(path) {
            Ok(Format::SevenZ | Format::TarGz | Format::TarBz2 | Format::TarZst) => true,
            // One on another device is copied here first, which one held as it is doesn't need.
            Ok(Format::Rar) => crate::preview::password::with(dev, path, || {
                listing(dev, path, size)
                    .is_ok_and(|l| l.items.iter().any(|i| !i.dir && i.at.is_none()))
            }),
            _ => false,
        }
    }
    #[cfg(not(feature = "archive"))]
    {
        let _ = (dev, path, size);
        false
    }
}

/// The archive's files given to `to` as they're unpacked, going through it once.
pub(crate) fn each(
    dev: &Device,
    path: &str,
    size: u64,
    to: &mut (impl Takes + ?Sized),
) -> Result<(), String> {
    #[cfg(feature = "archive")]
    {
        use ferry_ext_archive::{Format, Next};
        struct To<'a, T: ?Sized>(&'a mut T);
        impl<T: Takes + ?Sized> ferry_ext_archive::Takes for To<'_, T> {
            fn next(&mut self, name: &str, size: u64) -> Result<Next, String> {
                Ok(match self.0.next(name, size)? {
                    Some(true) => Next::Take,
                    Some(false) => Next::Skip,
                    None => Next::Stop,
                })
            }
            fn data(&mut self, bytes: &[u8]) -> Result<(), String> {
                self.0.data(bytes)
            }
            fn done(&mut self) -> Result<(), String> {
                self.0.done()
            }
        }
        let mut to = To(to);
        crate::preview::password::with(dev, path, || {
            let format = format_of(path)?;
            if format == Format::Rar {
                return ferry_ext_archive::each(&local(dev, path, size)?, format, &mut to);
            }
            if let Some(file) = on_computer(dev, path) {
                return ferry_ext_archive::each(&file, format, &mut to);
            }
            ferry_ext_archive::each_in(
                &mut ranges(dev, path, size, format),
                device::basename(path),
                format,
                &mut to,
            )
        })
    }
    #[cfg(not(feature = "archive"))]
    {
        let _ = (dev, path, size, to);
        Err(NOT_BUILT.into())
    }
}

/// The name of the ZIP made of the archive `name`: `x.rar` makes `x.zip`, a comic book's
/// `x.cbr` makes `x.cbz`.
pub fn zip_name(name: &str) -> String {
    #[cfg(feature = "archive")]
    {
        ferry_ext_archive::zip_name(name)
    }
    #[cfg(not(feature = "archive"))]
    {
        format!("{name}.zip")
    }
}

/// `name`, or when `taken` says it is, "x (2).zip", "x (3).zip"…
pub(crate) fn untaken(
    name: &str,
    taken: impl Fn(&str) -> Result<bool, String>,
) -> Result<String, String> {
    if !taken(name)? {
        return Ok(name.to_string());
    }
    let (stem, ext) = match name.rfind('.') {
        Some(at) if at > 0 => (&name[..at], &name[at..]),
        _ => (name, ""),
    };
    for n in 2..1000 {
        let next = format!("{stem} ({n}){ext}");
        if !taken(&next)? {
            return Ok(next);
        }
    }
    Err(format!("Every name like {name} is taken in the folder."))
}

/// The archive at `path` on `dev` (`size` bytes) made a ZIP beside it, written through
/// `Device::write_from` and never over a file already there (`x (2).zip` then). The ZIP's path,
/// and how many files are in it. Stops between files once `stop` is set. `far` is told how far it
/// is, from 0 to 1: by the bytes read of the archive, or a RAR's files done.
pub fn to_zip(
    dev: &Device,
    path: &str,
    size: u64,
    stop: &AtomicBool,
    far: &dyn Fn(f64),
) -> Result<(String, u64), String> {
    let tmp = crate::files::pack::pack_tmp("to-zip");
    let made = zip_at(dev, path, size, &tmp, stop, far).and_then(|n| {
        let name = zip_name(crate::device::basename(path));
        Ok((crate::files::put_beside(dev, path, &name, &tmp)?, n))
    });
    let _ = std::fs::remove_file(&tmp);
    made
}

/// The archive at `path` made a ZIP at `to` on the computer, as `to_zip` does: how many files
/// are in it. Nothing is left at `to` when it fails.
pub(crate) fn zip_at(
    dev: &Device,
    path: &str,
    size: u64,
    to: &Path,
    stop: &AtomicBool,
    far: &dyn Fn(f64),
) -> Result<u64, String> {
    crate::preview::password::with(dev, path, || zip_at_now(dev, path, size, to, stop, far))
}

/// Tells `far` how much of `size` bytes was read through it.
#[cfg(feature = "archive")]
struct Counted<'a, R> {
    r: R,
    read: u64,
    size: u64,
    far: &'a dyn Fn(f64),
}

#[cfg(feature = "archive")]
impl<R: std::io::Read> std::io::Read for Counted<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.r.read(buf)?;
        self.read += n as u64;
        (self.far)((self.read as f64 / self.size.max(1) as f64).min(1.0));
        Ok(n)
    }
}

#[cfg(feature = "archive")]
impl<R: std::io::Seek> std::io::Seek for Counted<'_, R> {
    fn seek(&mut self, to: std::io::SeekFrom) -> std::io::Result<u64> {
        self.r.seek(to)
    }
}

fn zip_at_now(
    dev: &Device,
    path: &str,
    size: u64,
    to: &Path,
    stop: &AtomicBool,
    far: &dyn Fn(f64),
) -> Result<u64, String> {
    #[cfg(feature = "archive")]
    {
        let format = format_of(path)?;
        let name = device::basename(path);
        if format == ferry_ext_archive::Format::Rar {
            let file = local(dev, path, size)?;
            // The RAR reader opens the file itself, so this goes by the files done.
            let total: u64 =
                listing(dev, path, size).map_or(0, |l| l.items.iter().map(|i| i.size).sum());
            let done = std::cell::Cell::new(0u64);
            ferry_ext_archive::rar_to_zip(&file, to, stop, &|bytes| {
                done.set(done.get() + bytes);
                far((done.get() as f64 / total.max(1) as f64).min(1.0));
            })
        } else if let Some(file) = on_computer(dev, path) {
            let r = std::fs::File::open(&file).map_err(|e| format!("Couldn't read {name}: {e}"))?;
            let read = 0;
            let mut r =
                std::io::BufReader::with_capacity(256 * 1024, Counted { r, read, size, far });
            ferry_ext_archive::to_zip_in(&mut r, name, format, to, stop)
        } else {
            let r = ranges(dev, path, size, format);
            let read = 0;
            let mut r = Counted { r, read, size, far };
            ferry_ext_archive::to_zip_in(&mut r, name, format, to, stop)
        }
    }
    #[cfg(not(feature = "archive"))]
    {
        let _ = (dev, path, size, to, stop, far);
        Err(NOT_BUILT.into())
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[test]
    fn a_zip_never_goes_over_a_file_there() {
        let taken = ["x.zip", "x (2).zip", "noext"];
        let is = |n: &str| Ok(taken.contains(&n));
        assert_eq!(untaken("y.zip", is).unwrap(), "y.zip");
        assert_eq!(untaken("x.zip", is).unwrap(), "x (3).zip");
        assert_eq!(untaken("noext", is).unwrap(), "noext (2)");
    }

    #[cfg(feature = "archive")]
    #[test]
    fn a_tar_is_listed_read_and_made_a_zip_beside_it() {
        use std::io::Write;
        let dir = std::env::temp_dir().join(format!("ferry-packed-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let tar_path = dir.join("a.tar");
        {
            let tar = tar_of(&[("hi.txt", b"hello")]);
            std::fs::File::create(&tar_path)
                .unwrap()
                .write_all(&tar)
                .unwrap();
        }
        // A file already named as the ZIP would be stays as it is.
        std::fs::write(dir.join("a.zip"), b"mine").unwrap();
        let dev = Device::new(Box::new(crate::local::Local));
        let p = crate::platform::app_path(&tar_path);
        let size = std::fs::metadata(&tar_path).unwrap().len();
        assert!(is_packed(&p));
        assert!(!is_packed("x.zip"));

        let l = list(&dev, &p, size).unwrap();
        assert_eq!(l.items.len(), 1);
        assert_eq!(l.items[0].name, "hi.txt");
        // A plain tar's file lies as it is: read in place.
        assert!(l.items[0].stored);
        assert_eq!(read(&dev, &p, size, "hi.txt", 100).unwrap(), b"hello");
        assert_eq!(
            read_part(&dev, &p, size, "hi.txt", 1, 3, 100).unwrap(),
            (b"ell".to_vec(), 5)
        );
        let out = dir.join("out.txt");
        assert_eq!(extract(&dev, &p, size, "hi.txt", &out).unwrap(), 5);
        assert_eq!(std::fs::read(&out).unwrap(), b"hello");

        // The ZIP's own reads take it too, by its name.
        use crate::preview::archive::zipped;
        assert_eq!(zipped::list(&dev, &p, size).unwrap().total, 1);
        assert_eq!(
            zipped::stored_span(&dev, &p, size, "hi.txt").unwrap(),
            Some((512, 5))
        );
        assert_eq!(
            zipped::read_inner(&dev, &p, size, "hi.txt", 100).unwrap(),
            b"hello"
        );
        let f = zipped::extracted(&dev, &p, size, "hi.txt", &dir.join("x")).unwrap();
        assert_eq!(std::fs::read(f).unwrap(), b"hello");

        let (made, n) = {
            let far = std::cell::RefCell::new(vec![]);
            let got = to_zip(&dev, &p, size, &AtomicBool::new(false), &|f| {
                far.borrow_mut().push(f)
            });
            let far = far.into_inner();
            assert!(
                far.is_sorted() && far.last().is_some_and(|f| *f > 0.0),
                "{far:?}"
            );
            got.unwrap()
        };
        assert!(made.ends_with("/a (2).zip"), "{made}");
        assert_eq!(n, 1);
        assert_eq!(std::fs::read(dir.join("a.zip")).unwrap(), b"mine");
        let z = std::fs::File::open(dir.join("a (2).zip")).unwrap();
        assert!(ferry_zip::Zip::open(z).unwrap().find("hi.txt").is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(feature = "archive")]
    #[test]
    fn a_gz_opens_as_a_folder_of_its_file() {
        // "hello gzip\n", as gzip writes it.
        const GZ: &[u8] = &[
            31, 139, 8, 0, 0, 0, 0, 0, 0, 255, 203, 72, 205, 201, 201, 87, 72, 175, 202, 44, 224,
            2, 0, 57, 124, 99, 86, 11, 0, 0, 0,
        ];
        let dir = std::env::temp_dir().join(format!("ferry-packed-gz-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("app.log.gz");
        std::fs::write(&file, GZ).unwrap();
        let p = crate::platform::app_path(&file);
        for dev in [
            Device::new(Box::new(crate::local::Local)),
            Device::new(Box::new(Far)),
        ] {
            let inside = dev.listdir(&crate::inside::folder_of(&p)).unwrap();
            assert_eq!(inside.len(), 1);
            assert_eq!((inside[0].name.as_str(), inside[0].size), ("app.log", 11));
            let at = &inside[0].path;
            assert_eq!(dev.read_range(at, 6, 100).unwrap(), b"gzip\n");
            assert_eq!(dev.read(at).unwrap().0, b"hello gzip\n");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A sample RAR of ferry-ext-archive's.
    #[cfg(feature = "archive")]
    fn sample(name: &str) -> Vec<u8> {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../ext/ferry-ext-archive/tests/data");
        std::fs::read(dir.join(name)).unwrap()
    }

    /// A program with a RAR after it reads as that RAR does, on the computer and elsewhere, and
    /// is left as it was.
    #[cfg(feature = "archive")]
    #[test]
    fn a_rar_that_unpacks_itself_is_read_as_the_rar() {
        use crate::preview::archive::zipped;
        let dir = tempfile::tempdir().unwrap();
        let stub = [&b"MZ"[..], &[0x90; 300_000]].concat();
        let made = rar_of(&[("docs/a.txt", b"stored as it is")]);
        for (n, rar) in [
            made,
            sample("version.rar"),
            sample("packed/v15.rar"),
            sample("packed/v20.rar"),
            sample("packed/ppmd-solid.rar"),
        ]
        .into_iter()
        .enumerate()
        {
            let plain = dir.path().join(format!("{n}.rar"));
            std::fs::write(&plain, &rar).unwrap();
            let program = dir.path().join(format!("setup{n}.exe"));
            let bytes = [&stub[..], &rar].concat();
            std::fs::write(&program, &bytes).unwrap();
            let plain = crate::platform::app_path(&plain);
            let path = crate::platform::app_path(&program);
            let (plain_size, size) = (rar.len() as u64, bytes.len() as u64);
            for dev in [
                Device::new(Box::new(crate::local::Local)),
                Device::new(Box::new(Far)),
            ] {
                assert!(reads(&dev, &path, size));
                assert_eq!(
                    crate::inside::opens_as(&dev, &path).unwrap(),
                    format!("{path}!")
                );
                let want = zipped::list(&dev, &plain, plain_size).unwrap();
                let got = zipped::list(&dev, &path, size).unwrap();
                let names = |l: &Listing| -> Vec<String> {
                    l.items.iter().map(|i| i.name.clone()).collect()
                };
                assert_eq!(names(&got), names(&want), "{path}");
                for i in want.items.iter().filter(|i| !i.name.ends_with('/')) {
                    let a = zipped::read_inner(&dev, &plain, plain_size, &i.name, 1 << 26);
                    let b = zipped::read_inner(&dev, &path, size, &i.name, 1 << 26);
                    assert!(a.is_ok() && a == b, "{path}: {}", i.name);
                }
                // As the panes read it.
                let top = dev.listdir(&format!("{path}!")).unwrap();
                assert!(!top.is_empty());
            }
            assert_eq!(std::fs::read(&program).unwrap(), bytes);
        }
        // A stored file is read where it lies in the program.
        let dev = Device::new(Box::new(crate::local::Local));
        let path = crate::platform::app_path(&dir.path().join("setup0.exe"));
        let size = std::fs::metadata(dir.path().join("setup0.exe"))
            .unwrap()
            .len();
        let (at, len) = zipped::stored_span(&dev, &path, size, "docs/a.txt")
            .unwrap()
            .unwrap();
        assert!(at > stub.len() as u64 && len == 15);
    }

    #[cfg(feature = "archive")]
    #[test]
    fn a_program_that_isnt_a_whole_rar_says_why() {
        let dir = tempfile::tempdir().unwrap();
        let dev = Device::new(Box::new(crate::local::Local));
        let put = |name: &str, bytes: &[u8]| {
            let file = dir.path().join(name);
            std::fs::write(&file, bytes).unwrap();
            (crate::platform::app_path(&file), bytes.len() as u64)
        };
        // No archive in it, and one that isn't a program.
        let (path, size) = put("plain.exe", &[0x90; 5000]);
        assert!(!reads(&dev, &path, size));
        assert_eq!(
            crate::inside::opens_as(&dev, &path).unwrap_err(),
            "There's no RAR or ZIP archive in plain.exe."
        );
        let (path, _) = put("a.bin", &sample("version.rar"));
        assert!(crate::inside::opens_as(&dev, &path).is_err());
        // A ZIP that unpacks itself opens too.
        let zip = ferry_zip::write([("a.txt", &b"zipped"[..], true)]).unwrap();
        let (path, size) = put("zip.exe", &[&[0x90; 5000][..], &zip].concat());
        assert!(!reads(&dev, &path, size));
        let to = crate::inside::opens_as(&dev, &path).unwrap();
        assert_eq!(dev.read(&format!("{to}/a.txt")).unwrap().0, b"zipped");
        // One whose names are locked opens to be asked for its password, by its own name.
        let locked = [&b"MZ"[..], &sample("packed/enc-headers.rar")].concat();
        let (path, size) = put("locked.exe", &locked);
        assert!(crate::inside::opens_as(&dev, &path).is_ok());
        let e = list(&dev, &path, size).unwrap_err();
        assert!(ferry_ext_archive::asks_password(&e), "{e}");
        assert!(
            e.contains("locked.exe") && !e.contains("ferry-archives"),
            "{e}"
        );
        // The first of a set: its other parts aren't looked for beside the copy.
        let part = [&b"MZ"[..], &sample("packed/vol.part1.rar")].concat();
        let (path, size) = put("vol.part1.exe", &part);
        let l = list(&dev, &path, size).unwrap();
        let cut = l.items.iter().filter(|i| !i.name.ends_with('/'));
        let e = cut
            .filter_map(|i| read(&dev, &path, size, &i.name, 1 << 26).err())
            .next()
            .expect("a file goes on in the next part");
        assert!(
            e.contains("can't follow") && !e.contains("beside it"),
            "{e}"
        );
    }

    /// The computer's files as if on another device, counting the bytes read from them.
    #[cfg(feature = "archive")]
    struct Far;

    #[cfg(feature = "archive")]
    static FAR_READ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

    #[cfg(feature = "archive")]
    impl crate::device::Transport for Far {
        fn kind(&self) -> &'static str {
            "test-far"
        }
        fn label(&self) -> String {
            "Far".into()
        }
        fn default_dir(&self) -> String {
            "/".into()
        }
        fn quick_dirs(&self) -> Vec<(String, String)> {
            vec![]
        }
        fn listdir(&self, path: &str) -> crate::device::Result<Vec<crate::device::Entry>> {
            crate::local::Local.listdir(path)
        }
        fn stat(&self, path: &str) -> crate::device::Result<Option<crate::device::Entry>> {
            crate::local::Local.stat(path)
        }
        fn read(&self, path: &str) -> crate::device::Result<(Vec<u8>, String)> {
            let got = crate::local::Local.read(path)?;
            FAR_READ.fetch_add(got.0.len() as u64, std::sync::atomic::Ordering::SeqCst);
            Ok(got)
        }
        fn read_range(&self, path: &str, start: u64, len: u64) -> crate::device::Result<Vec<u8>> {
            let got = crate::local::Local.read_range(path, start, len)?;
            FAR_READ.fetch_add(got.len() as u64, std::sync::atomic::Ordering::SeqCst);
            Ok(got)
        }
        fn version(&self, path: &str) -> crate::device::Result<Option<String>> {
            crate::local::Local.version(path)
        }
        fn replace(&self, path: &str, data: &[u8], exists: bool) -> crate::device::Result<String> {
            crate::local::Local.replace(path, data, exists)
        }
        fn delete(&self, path: &str, is_dir: bool) -> crate::device::Result<()> {
            crate::local::Local.delete(path, is_dir)
        }
        fn make_dir(&self, path: &str) -> crate::device::Result<()> {
            crate::local::Local.make_dir(path)
        }
        fn rename(&self, path: &str, new_name: &str) -> crate::device::Result<()> {
            crate::local::Local.rename(path, new_name)
        }
    }

    #[cfg(feature = "archive")]
    #[test]
    fn another_devices_tar_is_read_where_it_is_a_range_at_a_time() {
        use std::sync::atomic::Ordering;
        let dir = std::env::temp_dir().join(format!("ferry-packed-far-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // A big file first, that listing and reading the small one after it skip.
        let big: Vec<u8> = (0..3_000_000u32).map(|i| (i % 251) as u8).collect();
        let tar_path = dir.join("far.tar");
        std::fs::write(
            &tar_path,
            tar_of(&[("big.bin", &big), ("hi.txt", b"hello")]),
        )
        .unwrap();
        let dev = Device::new(Box::new(Far));
        let p = crate::platform::app_path(&tar_path);
        let size = std::fs::metadata(&tar_path).unwrap().len();

        FAR_READ.store(0, Ordering::SeqCst);
        let l = list(&dev, &p, size).unwrap();
        assert_eq!(l.total, 2);
        assert!(l.items.iter().all(|i| i.stored));
        assert_eq!(read(&dev, &p, size, "hi.txt", 100).unwrap(), b"hello");
        assert_eq!(
            read_part(&dev, &p, size, "big.bin", 1000, 4, 100).unwrap(),
            (big[1000..1004].to_vec(), big.len() as u64)
        );
        let read = FAR_READ.load(Ordering::SeqCst);
        assert!(read < 600_000, "read {read} of {size} bytes");
        // Nothing was copied to the computer.
        let copied = std::fs::read_dir(copies_dir())
            .map(|d| d.flatten().any(|e| e.path().join("far.tar").exists()))
            .unwrap_or(false);
        assert!(!copied);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A tar of the files `files`, made by hand: ferry-core has no tar writer.
    #[cfg(feature = "archive")]
    pub(crate) fn tar_of(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut tar = Vec::new();
        for (name, data) in files {
            let mut h = vec![0u8; 512];
            h[..name.len()].copy_from_slice(name.as_bytes());
            h[100..107].copy_from_slice(b"0000644");
            h[124..135].copy_from_slice(format!("{:011o}", data.len()).as_bytes());
            h[136..147].copy_from_slice(b"00000000000");
            h[156] = b'0';
            h[257..262].copy_from_slice(b"ustar");
            h[263..265].copy_from_slice(b"00");
            h[148..156].copy_from_slice(b"        ");
            let sum: u32 = h.iter().map(|&b| b as u32).sum();
            h[148..155].copy_from_slice(format!("{sum:06o} ").as_bytes());
            tar.extend(h);
            let mut body = data.to_vec();
            body.resize(data.len().div_ceil(512) * 512, 0);
            tar.extend(body);
        }
        tar.extend([0u8; 1024]);
        tar
    }

    /// A RAR 5 of the files `files`, stored (not compressed), made by hand from RARLAB's
    /// description of the format: nothing here can write RAR.
    #[cfg(feature = "archive")]
    pub(crate) fn rar_of(files: &[(&str, &[u8])]) -> Vec<u8> {
        fn crc32(data: &[u8]) -> u32 {
            let mut c = !0u32;
            for &b in data {
                c ^= u32::from(b);
                for _ in 0..8 {
                    c = if c & 1 == 1 {
                        (c >> 1) ^ 0xEDB8_8320
                    } else {
                        c >> 1
                    };
                }
            }
            !c
        }
        fn vint(out: &mut Vec<u8>, mut n: u64) {
            loop {
                let b = (n & 0x7F) as u8;
                n >>= 7;
                if n == 0 {
                    out.push(b);
                    return;
                }
                out.push(b | 0x80);
            }
        }
        // A block: its CRC32 of what follows it, its size, then the fields from its type on.
        fn block(out: &mut Vec<u8>, fields: &[u8]) {
            let mut sized = vec![];
            vint(&mut sized, fields.len() as u64);
            sized.extend(fields);
            out.extend(crc32(&sized).to_le_bytes());
            out.extend(sized);
        }
        let mut rar = b"Rar!\x1A\x07\x01\x00".to_vec();
        // The main header: type 1, no flags, no archive flags.
        block(&mut rar, &[1, 0, 0]);
        for (name, data) in files {
            let mut f = vec![];
            vint(&mut f, 2); // a file
            vint(&mut f, 0x0002); // with data after it
            vint(&mut f, data.len() as u64);
            vint(&mut f, 0x0004); // its CRC32 given
            vint(&mut f, data.len() as u64);
            vint(&mut f, 0o100644); // Unix attributes
            f.extend(crc32(data).to_le_bytes());
            vint(&mut f, 0); // version 0, stored
            vint(&mut f, 1); // made on Unix
            vint(&mut f, name.len() as u64);
            f.extend(name.as_bytes());
            block(&mut rar, &f);
            rar.extend(*data);
        }
        // The end: type 5, no flags, the last volume.
        block(&mut rar, &[5, 0, 0]);
        rar
    }
}
