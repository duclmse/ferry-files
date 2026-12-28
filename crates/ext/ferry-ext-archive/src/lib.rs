//! RAR, 7z and tar archives (plain, gzip, bzip2 or zstd), ISO disc images and files packed with gzip alone (`app.log.gz`),
//! for Ferry: what's in one (`list`), a file read out of it (`read`, `read_part`, `extract`), and the whole made a ZIP (`to_zip`).
//!
//! Each reads the archive through any `Read + Seek` (the `_in` functions), so a phone's or
//! server's archive is read a range at a time without being copied, with one exception: a RAR's
//! compressed files, unpacked from a file on the computer only (`unpack`, the path functions).
//! What reads where:
//!
//! - a 7z's names are in its header at the end: listing it reads the start and that header. A
//!   file is unpacked from its block (the whole block before it too, in a solid 7z).
//! - a tar's names are each before its file: listing it reads a header a file, and a file's bytes
//!   lie as they are (`Item::at`), read in place. A `.tar.gz`, `.tar.bz2` or `.tar.zst` is unpacked
//!   from its start, as it goes, up to what's wanted: never held whole, but all read.
//! - a disc image (`.iso`) keeps its folders in tables of their own (`iso`): only those are read
//!   to list it, and a file's bytes lie as they are.
//! - a `.gz` holds one file, named as it is without the `.gz`. Gzip doesn't say how big it is
//!   unpacked (only the last part's size, and that in 32 bits), so listing it unpacks it all, kept
//!   nowhere.
//! - a RAR's names are each before its file (`rar`): listed a header a file, and a file held as it
//!   is (`Item::at`) read in place. Others need the file on the computer.
//!
//! Names are given as Ferry's ZIP listing gives them: `/` between folders, none at the start,
//! and a folder's ending in `/`. An archive locked with a password is opened with the one given
//! for the call (`with_password`); without one, or with a wrong one, the message says so in
//! words `asks_password` knows.

mod convert;
mod iso;
mod pass;
pub mod rar;
mod unpack;

pub use convert::{rar_to_zip, to_zip, to_zip_in, zip_name};
pub use pass::{Next, Takes, each, each_in};
pub use rar::ReadSeek;

use sevenz_rust2::EntryDecision;
use std::cell::RefCell;
use std::fs::File;
use std::io::{Read, SeekFrom, Write};
use std::path::Path;

/// A file read out of a RAR is held in memory up to this size; a bigger one is unpacked into a
/// scratch file first, as its bytes are handed over as they come, not read as a stream.
const IN_MEMORY: u64 = 64 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Rar,
    SevenZ,
    Tar,
    TarGz,
    TarBz2,
    TarZst,
    /// A disc image: ISO 9660 or UDF.
    Iso,
    /// One file packed with gzip, not a tar.
    Gz,
}

impl Format {
    /// The format of a file by its name: `.rar` and `.cbr`, `.7z` and `.cb7`, `.tar` and `.cbt`,
    /// `.tar.gz` and `.tgz`, `.tar.bz2`, `.tbz2` and `.tbz`, `.tar.zst` and `.tzst`, `.iso`, any
    /// other `.gz`. None for any other.
    pub fn of(name: &str) -> Option<Format> {
        let n = name.to_ascii_lowercase();
        let ends = |xs: &[&str]| xs.iter().any(|x| n.ends_with(x));
        if ends(&[".tar.gz", ".tgz"]) {
            Some(Format::TarGz)
        } else if ends(&[".tar.bz2", ".tbz2", ".tbz"]) {
            Some(Format::TarBz2)
        } else if ends(&[".tar.zst", ".tzst"]) {
            Some(Format::TarZst)
        } else if ends(&[".tar", ".cbt"]) {
            Some(Format::Tar)
        } else if ends(&[".rar", ".cbr"]) {
            Some(Format::Rar)
        } else if ends(&[".7z", ".cb7"]) {
            Some(Format::SevenZ)
        } else if n.ends_with(".iso") {
            Some(Format::Iso)
        } else if n.ends_with(".gz") && n != ".gz" && !n.ends_with("/.gz") {
            Some(Format::Gz)
        } else {
            None
        }
    }

    /// The format's name in a message: "RAR", "7z", "tar", "ISO" or "gzip".
    pub fn label(self) -> &'static str {
        match self {
            Format::Rar => "RAR",
            Format::SevenZ => "7z",
            Format::Tar | Format::TarGz | Format::TarBz2 | Format::TarZst => "tar",
            Format::Iso => "ISO",
            Format::Gz => "gzip",
        }
    }
}

/// A file or folder in an archive.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub name: String,
    /// Unpacked.
    pub size: u64,
    /// Its size in the archive, when it has one of its own: a file compressed together with others
    /// (most 7z archives, a `.tar.gz`) has none.
    pub packed: Option<u64>,
    pub dir: bool,
    /// When it was last changed.
    pub changed: When,
    /// Where its `size` bytes lie as they are in the archive, when they do (a plain tar's files,
    /// a RAR's held without compression): read in place, a range at a time.
    pub at: Option<u64>,
}

impl Item {
    /// Whether reading it needs the archive as a file on the computer: a RAR's compressed file.
    pub fn needs_file(&self, format: Format) -> bool {
        format == Format::Rar && !self.dir && self.at.is_none()
    }
}

/// What's in an archive: the first items, up to the most asked for, and how many there are.
#[derive(Debug, PartialEq)]
pub struct Listing {
    pub items: Vec<Item>,
    pub total: u64,
}

/// A time as an archive keeps it, in seconds since 1970.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum When {
    #[default]
    Unknown,
    Utc(i64),
    /// What a clock showed, wherever that was: counted as if it were UTC.
    Local(i64),
}

impl When {
    /// A FAT date and time, the date in the high half (RAR 4).
    fn of_dos(v: u32) -> When {
        ferry_zip::unix_time(v as u16, (v >> 16) as u16).map_or(When::Unknown, When::Local)
    }

    /// Windows' time: 100 ns since 1601.
    fn of_windows(v: u64) -> When {
        When::Utc((v / 10_000_000) as i64 - 11_644_473_600)
    }
}

/// A name in an archive as Ferry writes it.
fn clean(name: &str, dir: bool) -> String {
    let n = name.replace('\\', "/");
    let mut n = n.as_str();
    while let Some(rest) = n.strip_prefix("./").or_else(|| n.strip_prefix('/')) {
        n = rest;
    }
    let n = n.trim_end_matches('/');
    if dir && !n.is_empty() {
        format!("{n}/")
    } else {
        n.to_string()
    }
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

thread_local! {
    /// The password for the archives opened in a `with_password` call on this thread.
    static PASSWORD: RefCell<Option<String>> = const { RefCell::new(None) };
}

/// Runs `f` with `password` for the RAR and 7z archives it opens (on this thread), so the
/// functions below needn't each take one. None opens them as before.
pub fn with_password<T>(password: Option<&str>, f: impl FnOnce() -> T) -> T {
    let before = PASSWORD.with(|p| p.replace(password.map(str::to_owned)));
    let out = f();
    PASSWORD.with(|p| *p.borrow_mut() = before);
    out
}

fn password() -> Option<String> {
    PASSWORD.with(|p| p.borrow().clone())
}

/// What a message says when an archive needs a password, or the one given is wrong.
pub fn asks_password(message: &str) -> bool {
    message.contains(LOCKED_WORDS) || message.contains(WRONG_WORDS)
}

const LOCKED_WORDS: &str = "locked with a password";
const WRONG_WORDS: &str = "password isn't right";

/// The message for `name` locked: the password is wanted, or the one given is wrong.
fn locked(name: &str) -> String {
    if password().is_some() {
        format!("The {WRONG_WORDS} for {name}.")
    } else {
        format!("{name} is {LOCKED_WORDS}.")
    }
}

/// The password given for the call, for sevenz.
fn seven_password() -> sevenz_rust2::Password {
    match password() {
        Some(p) => sevenz_rust2::Password::from(p.as_str()),
        None => sevenz_rust2::Password::empty(),
    }
}

/// The most memory a 7z's list of files may take to read, in KiB. A damaged one can ask for
/// gigabytes, and running out ends the app.
const SEVEN_LIST_KB: usize = 512 << 10;

/// The largest dictionary (or PPMd model) of a 7z's files that's unpacked: what 7-Zip's window
/// long offered at most. Its newer ones go to 4 GB, which few computers have to spare.
const SEVEN_DICTIONARY: u64 = 1536 << 20;

/// What's in a 7z, its list read within `SEVEN_LIST_KB`.
fn seven_list(r: &mut dyn ReadSeek, name: &str) -> Result<sevenz_rust2::Archive, String> {
    let mut r = r;
    sevenz_rust2::Archive::read_with_memory_limit(&mut r, &seven_password(), SEVEN_LIST_KB)
        .map_err(|e| seven_error(name, e))
}

/// A 7z to unpack files from. Its limits are checked here first, as the crate unpacks LZMA2 on
/// one thread when given one.
fn seven_reader<'a>(
    r: &'a mut dyn ReadSeek,
    name: &str,
) -> Result<sevenz_rust2::ArchiveReader<&'a mut dyn ReadSeek>, String> {
    let list = seven_list(r, name)?;
    let most = list.blocks.iter().flat_map(|b| &b.coders);
    let most = most
        .map(|c| dictionary(c.encoder_method_id(), c.properties()))
        .max()
        .unwrap_or(0);
    if most > SEVEN_DICTIONARY {
        return Err(format!(
            "{name} needs {} MB of memory to unpack, more than Ferry uses, or it's damaged.",
            most >> 20
        ));
    }
    sevenz_rust2::ArchiveReader::new(r, seven_password()).map_err(|e| seven_error(name, e))
}

/// The bytes a 7z method's settings ask for as its dictionary or model; 0 for a method without,
/// or with settings the crate refuses.
fn dictionary(method: &[u8], settings: &[u8]) -> u64 {
    use sevenz_rust2::EncoderMethod as M;
    match (method, settings) {
        (M::ID_LZMA | M::ID_PPMD, [_, a, b, c, d, ..]) => {
            u32::from_le_bytes([*a, *b, *c, *d]) as u64
        }
        (M::ID_LZMA2, [bits @ 0..=40, ..]) => (2 | (*bits as u64 & 1)) << (bits / 2 + 11),
        _ => 0,
    }
}

fn seven_error(name: &str, e: sevenz_rust2::Error) -> String {
    match e {
        sevenz_rust2::Error::PasswordRequired | sevenz_rust2::Error::MaybeBadPassword(_) => {
            locked(name)
        }
        sevenz_rust2::Error::BadSignature(_) => format!("{name} isn't a 7z archive."),
        e => format!("Couldn't read {name}: {e}."),
    }
}

/// What `f` gives, or that the archive is damaged where a crate reading it panics, as one for 7z
/// did.
fn unless_panics<T>(name: &str, f: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    // What `f` left half done isn't used after: the reader is sought again for the next read.
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f))
        .unwrap_or_else(|_| Err(format!("{name} is damaged and can't be read.")))
}

fn tar_error(name: &str, e: std::io::Error) -> String {
    format!("Couldn't read {name}: it isn't a tar archive, or it's damaged ({e}).")
}

fn gz_error(name: &str, e: std::io::Error) -> String {
    format!("Couldn't read {name}: it isn't a gzip file, or it's damaged ({e}).")
}

/// The name of the file in the `.gz` called `archive`: the same without `.gz`.
pub(crate) fn gz_name(archive: &str) -> String {
    let base = archive.rsplit(['/', '\\']).next().unwrap_or(archive);
    base[..base.len().saturating_sub(3)].to_string()
}

/// The file in the `.gz` `r` (named `archive`), unpacked as it's read, from its start.
pub(crate) fn gz_reader<'a>(
    r: &'a mut dyn ReadSeek,
    archive: &str,
) -> Result<flate2::read::MultiGzDecoder<&'a mut dyn ReadSeek>, String> {
    r.seek(SeekFrom::Start(0))
        .map_err(|e| format!("Couldn't read {archive}: {e}"))?;
    Ok(flate2::read::MultiGzDecoder::new(r))
}

/// How big the file in the `.gz` `r` is: counted by unpacking it.
fn gz_size(r: &mut dyn ReadSeek, archive: &str) -> Result<u64, String> {
    std::io::copy(&mut gz_reader(r, archive)?, &mut std::io::sink())
        .map_err(|e| gz_error(archive, e))
}

fn open(path: &Path) -> Result<std::io::BufReader<File>, String> {
    let f = File::open(path).map_err(|e| format!("Couldn't open {}: {e}", file_name(path)))?;
    Ok(std::io::BufReader::with_capacity(256 * 1024, f))
}

/// The tar inside `r`, unpacked as it's read when it's compressed.
fn tar_reader<'a>(r: impl Read + 'a, format: Format) -> std::io::Result<Box<dyn Read + 'a>> {
    Ok(match format {
        Format::TarGz => Box::new(flate2::read::MultiGzDecoder::new(r)),
        Format::TarBz2 => Box::new(bzip2::read::MultiBzDecoder::new(r)),
        Format::TarZst => Box::new(zstd::stream::read::Decoder::new(r)?),
        _ => Box::new(r),
    })
}

/// The length of `r`, and `r` back at its start.
fn length(r: &mut dyn ReadSeek) -> std::io::Result<u64> {
    let len = r.seek(SeekFrom::End(0))?;
    r.seek(SeekFrom::Start(0))?;
    Ok(len)
}

/// What's in the archive at `path`: the first `max` items, and how many there are in all.
pub fn list(path: &Path, format: Format, max: usize) -> Result<Listing, String> {
    let name = file_name(path);
    let got = list_in(&mut open(path)?, &name, format, max);
    match got {
        // Names locked with a password aren't in the headers alone.
        Err(_) if format == Format::Rar => {
            unless_panics(&name, || Ok(unpack::Rar::open(path)?.list(max)))
        }
        got => got,
    }
}

/// What's in the archive `r` (named `name`, for messages): the first `max` items, and how many
/// there are in all. Only what it takes to list is read (see the crate's notes).
pub fn list_in(
    r: &mut dyn ReadSeek,
    name: &str,
    format: Format,
    max: usize,
) -> Result<Listing, String> {
    unless_panics(name, || listed(r, name, format, max))
}

fn listed(r: &mut dyn ReadSeek, name: &str, format: Format, max: usize) -> Result<Listing, String> {
    let mut l = Listing {
        items: Vec::new(),
        total: 0,
    };
    let mut add = |item: Item| {
        if item.name.is_empty() {
            return;
        }
        l.total += 1;
        if l.items.len() < max {
            l.items.push(item);
        }
    };
    match format {
        Format::Rar => {
            let size = length(r).map_err(|e| format!("Couldn't read {name}: {e}"))?;
            rar::walk(r, size, &mut |h| {
                let dir = h.dir;
                add(Item {
                    name: clean(&h.name, dir),
                    size: h.size,
                    packed: h.packed,
                    dir,
                    changed: h.changed,
                    at: h.at,
                });
                true
            })
            .map_err(|e| format!("{name}: {e}"))?;
        }
        Format::SevenZ => {
            let z = seven_list(r, name)?;
            for (i, f) in z.files.iter().enumerate() {
                let dir = f.is_directory();
                add(Item {
                    name: clean(f.name(), dir),
                    size: f.size(),
                    packed: packed_7z(&z, i),
                    dir,
                    changed: if f.has_last_modified_date {
                        When::of_windows(f.last_modified_date().into())
                    } else {
                        When::Unknown
                    },
                    at: None,
                });
            }
        }
        Format::Tar | Format::TarGz | Format::TarBz2 | Format::TarZst => {
            tar_each(r, name, format, &mut |f, _| {
                add(Item {
                    name: f.name,
                    size: f.size,
                    packed: (format == Format::Tar).then_some(f.size),
                    dir: f.dir,
                    changed: f.changed,
                    // Where it lies in the tar: in a compressed one, that's in the unpacked tar.
                    at: (format == Format::Tar && !f.dir).then_some(f.at),
                });
                Ok(true)
            })?;
        }
        Format::Iso => {
            for f in iso::entries(r, name)? {
                let at = f.at();
                add(Item {
                    name: f.name,
                    size: f.size,
                    packed: Some(f.size),
                    dir: f.dir,
                    changed: f.changed,
                    at,
                });
            }
        }
        Format::Gz => add(Item {
            name: gz_name(name),
            size: gz_size(r, name)?,
            packed: length(r).ok(),
            dir: false,
            changed: When::Unknown,
            at: None,
        }),
    }
    Ok(l)
}

/// The size in the 7z of its file `i`, when it's alone in its block.
fn packed_7z(z: &sevenz_rust2::Archive, i: usize) -> Option<u64> {
    if !z.files[i].has_stream {
        return Some(0);
    }
    let of = &z.stream_map.file_block_index;
    let block = (*of.get(i)?)?;
    // A block's files follow each other, but for those with nothing in them.
    let with_data = |i: &usize| z.files[*i].has_stream;
    let before = (0..i).rev().find(with_data);
    let after = (i + 1..z.files.len()).find(with_data);
    let same = |j: Option<usize>| j.is_some_and(|j| of.get(j) == Some(&Some(block)));
    if same(before) || same(after) {
        return None;
    }
    let firsts = z.stream_map.block_first_pack_stream_index();
    let first = *firsts.get(block)?;
    let end = firsts.get(block + 1).copied();
    let sizes = z
        .pack_sizes()
        .get(first..end.unwrap_or(z.pack_sizes().len()))?;
    Some(sizes.iter().sum())
}

/// A file or folder in a tar.
struct TarFile {
    name: String,
    size: u64,
    dir: bool,
    changed: When,
    /// Where its bytes start in the (unpacked) tar.
    at: u64,
}

/// Each file and folder in the tar `r` (links and devices left out), given to `each` with a
/// reader of its bytes until it returns false. A plain tar's headers are read a file at a time,
/// what's between skipped; a compressed one is unpacked as it goes.
fn tar_each(
    r: &mut dyn ReadSeek,
    archive: &str,
    format: Format,
    each: &mut dyn FnMut(TarFile, &mut dyn Read) -> Result<bool, String>,
) -> Result<(), String> {
    fn go<R: Read>(
        entries: tar::Entries<'_, R>,
        archive: &str,
        each: &mut dyn FnMut(TarFile, &mut dyn Read) -> Result<bool, String>,
    ) -> Result<(), String> {
        for e in entries {
            let mut e = e.map_err(|e| tar_error(archive, e))?;
            let kind = e.header().entry_type();
            if !kind.is_dir() && !kind.is_file() {
                continue;
            }
            let dir = kind.is_dir();
            let name = clean(
                &e.path()
                    .map_err(|e| tar_error(archive, e))?
                    .to_string_lossy(),
                dir,
            );
            if name.is_empty() {
                continue;
            }
            let f = TarFile {
                name,
                size: e.size(),
                dir,
                changed: e
                    .header()
                    .mtime()
                    .map_or(When::Unknown, |v| When::Utc(v as i64)),
                at: e.raw_file_position(),
            };
            if !each(f, &mut e)? {
                break;
            }
        }
        Ok(())
    }
    r.seek(SeekFrom::Start(0))
        .map_err(|e| format!("Couldn't read {archive}: {e}"))?;
    if format == Format::Tar {
        let mut a = tar::Archive::new(r);
        let entries = a.entries_with_seek().map_err(|e| tar_error(archive, e))?;
        go(entries, archive, each)
    } else {
        let mut a = tar::Archive::new(tar_reader(r, format).map_err(|e| tar_error(archive, e))?);
        let entries = a.entries().map_err(|e| tar_error(archive, e))?;
        go(entries, archive, each)
    }
}

fn not_in(want: &str, format: Format) -> String {
    format!("{want} isn't in the {} archive.", format.label())
}

fn a_folder(want: &str) -> String {
    format!("{want} is a folder in the archive, not a file.")
}

/// A scratch file's path, for a RAR's file unpacked whole: this run's own, and not used before.
fn scratch() -> std::path::PathBuf {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    std::env::temp_dir().join(format!(
        "ferry-ext-archive-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ))
}

type Check<'a> = &'a mut dyn FnMut(u64) -> Result<(), String>;
type With<'a, T> = &'a mut dyn FnMut(u64, &mut dyn Read) -> Result<T, String>;

/// The file `name` in the archive at `path`, given to `with` as its unpacked size and a reader of
/// it, once `check` has passed its size.
fn with_entry<T>(
    path: &Path,
    format: Format,
    name: &str,
    check: Check,
    with: With<T>,
) -> Result<T, String> {
    if format != Format::Rar {
        return with_entry_in(
            &mut open(path)?,
            &file_name(path),
            format,
            name,
            check,
            with,
        );
    }
    let archive = file_name(path);
    unless_panics(&archive, || {
        let want = clean(name, false);
        let rar = unpack::Rar::open(path)?;
        let size = rar.size(&want)?;
        check(size)?;
        if size <= IN_MEMORY {
            let mut data = Vec::new();
            rar.file(&want, &mut data)?;
            return with(size, &mut data.as_slice());
        }
        let tmp = Scratch(scratch());
        let bad = |e: std::io::Error| format!("Couldn't unpack {want}: {e}");
        let mut f = File::create_new(&tmp.0).map_err(bad)?;
        rar.file(&want, &mut f)?;
        with(size, &mut File::open(&tmp.0).map_err(bad)?)
    })
}

/// A scratch file, deleted when it's done with, a panic included.
struct Scratch(std::path::PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// As `with_entry`, from the archive `r` (named `archive`). A RAR's file is read only when it's
/// held as it is (`Item::needs_file`).
fn with_entry_in<T>(
    r: &mut dyn ReadSeek,
    archive: &str,
    format: Format,
    name: &str,
    check: Check,
    with: With<T>,
) -> Result<T, String> {
    unless_panics(archive, || entry_in(r, archive, format, name, check, with))
}

fn entry_in<T>(
    r: &mut dyn ReadSeek,
    archive: &str,
    format: Format,
    name: &str,
    check: Check,
    with: With<T>,
) -> Result<T, String> {
    let want = clean(name, false);
    match format {
        Format::Rar => {
            let size = length(r).map_err(|e| format!("Couldn't read {archive}: {e}"))?;
            let mut found = None;
            rar::walk(r, size, &mut |h| {
                if clean(&h.name, false) == want {
                    found = Some(h);
                    return false;
                }
                true
            })
            .map_err(|e| format!("{archive}: {e}"))?;
            let h = found.ok_or_else(|| not_in(&want, format))?;
            if h.dir {
                return Err(a_folder(&want));
            }
            let at = h.at.ok_or_else(|| {
                format!(
                    "{want} is compressed in the RAR: it's unpacked from a copy on the computer."
                )
            })?;
            check(h.size)?;
            r.seek(SeekFrom::Start(at))
                .map_err(|e| format!("Couldn't read {archive}: {e}"))?;
            with(h.size, &mut r.take(h.size))
        }
        Format::SevenZ => {
            let mut z = seven_reader(r, archive)?;
            let mut out = None;
            z.for_each_entries_with_decision(|e, rd| {
                if clean(e.name(), false) != want {
                    return Ok(EntryDecision::Continue);
                }
                out = Some(if e.is_directory() {
                    Err(a_folder(&want))
                } else {
                    check(e.size()).and_then(|_| with(e.size(), rd))
                });
                Ok(EntryDecision::Stop)
            })
            .map_err(|e| seven_error(archive, e))?;
            out.unwrap_or_else(|| Err(not_in(&want, format)))
        }
        Format::Tar | Format::TarGz | Format::TarBz2 | Format::TarZst => {
            let mut out = None;
            tar_each(r, archive, format, &mut |f, rd| {
                if f.name.trim_end_matches('/') != want {
                    return Ok(true);
                }
                out = Some(if f.dir {
                    Err(a_folder(&want))
                } else {
                    check(f.size).and_then(|_| with(f.size, rd))
                });
                Ok(false)
            })?;
            out.unwrap_or_else(|| Err(not_in(&want, format)))
        }
        Format::Iso => {
            let all = iso::entries(r, archive)?;
            let f = all
                .iter()
                .find(|f| f.name.trim_end_matches('/') == want)
                .ok_or_else(|| not_in(&want, format))?;
            if f.dir {
                return Err(a_folder(&want));
            }
            check(f.size)?;
            with(f.size, &mut f.reader(r)?)
        }
        Format::Gz => {
            if want != gz_name(archive) {
                return Err(not_in(&want, format));
            }
            let size = gz_size(r, archive)?;
            check(size)?;
            with(size, &mut gz_reader(r, archive)?)
        }
    }
}

fn mb(n: u64) -> u64 {
    n.div_ceil(1024 * 1024)
}

fn read_checks(max: u64) -> impl FnMut(u64) -> Result<(), String> {
    move |size| {
        if size > max {
            return Err(format!("Too big to show ({} MB unpacked).", mb(size)));
        }
        Ok(())
    }
}

fn read_all(name: &str) -> impl FnMut(u64, &mut dyn Read) -> Result<Vec<u8>, String> + '_ {
    move |size, r| {
        let mut out = Vec::with_capacity(size as usize);
        r.take(size)
            .read_to_end(&mut out)
            .map_err(|e| format!("Couldn't unpack {name}: {e}"))?;
        Ok(out)
    }
}

/// The file `name` in the archive, read into memory. Refused when it's more than `max` bytes.
pub fn read(path: &Path, format: Format, name: &str, max: u64) -> Result<Vec<u8>, String> {
    with_entry(
        path,
        format,
        name,
        &mut read_checks(max),
        &mut read_all(name),
    )
}

/// As `read`, from the archive `r` (named `archive`); not a RAR's compressed file.
pub fn read_in(
    r: &mut dyn ReadSeek,
    archive: &str,
    format: Format,
    name: &str,
    max: u64,
) -> Result<Vec<u8>, String> {
    with_entry_in(
        r,
        archive,
        format,
        name,
        &mut read_checks(max),
        &mut read_all(name),
    )
}

fn part_checks(
    name: &str,
    start: u64,
    len: u64,
    max: u64,
) -> impl FnMut(u64) -> Result<(), String> + '_ {
    move |size| {
        let want = len.min(size.saturating_sub(start));
        if want > max {
            return Err(format!(
                "{name}: that's {} MB, more than the {} MB read at once.",
                mb(want),
                max / 1024 / 1024
            ));
        }
        Ok(())
    }
}

fn read_some(
    name: &str,
    start: u64,
    len: u64,
) -> impl FnMut(u64, &mut dyn Read) -> Result<(Vec<u8>, u64), String> + '_ {
    move |size, r| {
        let want = len.min(size.saturating_sub(start));
        let bad = |e: std::io::Error| format!("Couldn't unpack {name}: {e}");
        std::io::copy(&mut (&mut *r).take(start), &mut std::io::sink()).map_err(bad)?;
        let mut out = Vec::with_capacity(want as usize);
        r.take(want).read_to_end(&mut out).map_err(bad)?;
        Ok((out, size))
    }
}

/// Up to `len` bytes from `start` of the file `name` in the archive, and how big the file is
/// unpacked. Refused when the bytes asked for are more than `max`.
pub fn read_part(
    path: &Path,
    format: Format,
    name: &str,
    start: u64,
    len: u64,
    max: u64,
) -> Result<(Vec<u8>, u64), String> {
    with_entry(
        path,
        format,
        name,
        &mut part_checks(name, start, len, max),
        &mut read_some(name, start, len),
    )
}

/// As `read_part`, from the archive `r` (named `archive`); not a RAR's compressed file.
#[allow(clippy::too_many_arguments)]
pub fn read_part_in(
    r: &mut dyn ReadSeek,
    archive: &str,
    format: Format,
    name: &str,
    start: u64,
    len: u64,
    max: u64,
) -> Result<(Vec<u8>, u64), String> {
    with_entry_in(
        r,
        archive,
        format,
        name,
        &mut part_checks(name, start, len, max),
        &mut read_some(name, start, len),
    )
}

fn write_to<'a>(
    name: &'a str,
    to: &'a Path,
) -> impl FnMut(u64, &mut dyn Read) -> Result<u64, String> + 'a {
    move |_, r| {
        let bad = |e: std::io::Error| format!("Couldn't unpack {name}: {e}");
        let mut out = std::io::BufWriter::new(File::create(to).map_err(bad)?);
        let n = std::io::copy(r, &mut out).map_err(bad)?;
        out.flush().map_err(bad)?;
        Ok(n)
    }
}

/// The file `name` in the `.gz` `r` unpacked into `to`, read once: its size isn't needed first.
fn gz_extract(r: &mut dyn ReadSeek, archive: &str, name: &str, to: &Path) -> Result<u64, String> {
    let want = clean(name, false);
    if want != gz_name(archive) {
        return Err(not_in(&want, Format::Gz));
    }
    write_to(name, to)(0, &mut gz_reader(r, archive)?)
}

/// The file `name` in the archive unpacked into the file `to`, made or replaced. How many bytes
/// were written. Nothing is left at `to` when it fails.
pub fn extract(path: &Path, format: Format, name: &str, to: &Path) -> Result<u64, String> {
    let made = if format == Format::Rar {
        unless_panics(&file_name(path), || {
            let want = clean(name, false);
            let rar = unpack::Rar::open(path)?;
            let size = rar.size(&want)?;
            let bad = |e: std::io::Error| format!("Couldn't unpack {want}: {e}");
            let mut out = File::create(to).map_err(bad)?;
            rar.file(&want, &mut out)?;
            Ok(size)
        })
    } else if format == Format::Gz {
        open(path).and_then(|mut f| gz_extract(&mut f, &file_name(path), name, to))
    } else {
        with_entry(path, format, name, &mut |_| Ok(()), &mut write_to(name, to))
    };
    if made.is_err() {
        let _ = std::fs::remove_file(to);
    }
    made
}

/// As `extract`, from the archive `r` (named `archive`); not a RAR's compressed file.
pub fn extract_in(
    r: &mut dyn ReadSeek,
    archive: &str,
    format: Format,
    name: &str,
    to: &Path,
) -> Result<u64, String> {
    let made = if format == Format::Gz {
        gz_extract(r, archive, name, to)
    } else {
        with_entry_in(
            r,
            archive,
            format,
            name,
            &mut |_| Ok(()),
            &mut write_to(name, to),
        )
    };
    if made.is_err() {
        let _ = std::fs::remove_file(to);
    }
    made
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Found by fuzzing: 197 bytes whose list of files asks for a 2 GB model to be unpacked.
    #[test]
    fn a_7z_asking_for_gigabytes_is_refused() {
        let file = include_bytes!("../tests/damaged/huge_model.7z");
        let e = list_in(&mut std::io::Cursor::new(file), "a.7z", Format::SevenZ, 50).unwrap_err();
        assert!(e.starts_with("Couldn't read a.7z"), "{e}");
    }

    #[test]
    fn a_7z_dictionary_is_read_from_its_settings() {
        use sevenz_rust2::EncoderMethod as M;
        assert_eq!(dictionary(M::ID_LZMA, &[93, 0, 0, 0, 0x10]), 256 << 20);
        assert_eq!(dictionary(M::ID_PPMD, &[6, 0, 0, 0, 0x80]), 2 << 30);
        assert_eq!(dictionary(M::ID_LZMA2, &[24]), 16 << 20);
        assert_eq!(dictionary(M::ID_LZMA2, &[25]), 24 << 20);
        assert_eq!(dictionary(M::ID_LZMA2, &[40]), 4 << 30);
        assert_eq!(dictionary(M::ID_LZMA2, &[]), 0);
        assert_eq!(dictionary(M::ID_DEFLATE, &[1, 2, 3, 4, 5]), 0);
    }

    #[test]
    fn formats_by_name() {
        assert_eq!(Format::of("a/B.RAR"), Some(Format::Rar));
        assert_eq!(Format::of("comic.cbr"), Some(Format::Rar));
        assert_eq!(Format::of("x.part1.rar"), Some(Format::Rar));
        assert_eq!(Format::of("x.7z"), Some(Format::SevenZ));
        assert_eq!(Format::of("x.cb7"), Some(Format::SevenZ));
        assert_eq!(Format::of("x.tar"), Some(Format::Tar));
        assert_eq!(Format::of("x.tar.gz"), Some(Format::TarGz));
        assert_eq!(Format::of("x.tgz"), Some(Format::TarGz));
        assert_eq!(Format::of("x.tar.bz2"), Some(Format::TarBz2));
        assert_eq!(Format::of("x.tar.zst"), Some(Format::TarZst));
        assert_eq!(Format::of("x.TZST"), Some(Format::TarZst));
        assert_eq!(Format::of("x.zst"), None);
        assert_eq!(Format::of("Disc.ISO"), Some(Format::Iso));
        assert_eq!(Format::of("x.gz"), Some(Format::Gz));
        assert_eq!(Format::of("App.log.GZ"), Some(Format::Gz));
        assert_eq!(Format::of(".gz"), None);
        assert_eq!(Format::of("a/.gz"), None);
        assert_eq!(Format::of("x.zip"), None);
        assert_eq!(Format::of("rar"), None);
    }

    /// `data` as a gzip file's bytes.
    fn gz(data: &[u8]) -> Vec<u8> {
        let mut w = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        w.write_all(data).unwrap();
        w.finish().unwrap()
    }

    #[test]
    fn a_gz_is_an_archive_of_its_one_file() {
        let dir = std::env::temp_dir().join(format!("ferry-ext-gz-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("app.log.gz");
        // Two parts one after the other, as appending to a .gz makes: one file, of both.
        std::fs::write(&path, [gz(b"hello "), gz(b"world")].concat()).unwrap();
        let f = Format::Gz;
        let l = list(&path, f, 10).unwrap();
        assert_eq!(l.total, 1);
        assert_eq!((l.items[0].name.as_str(), l.items[0].size), ("app.log", 11));
        let len = std::fs::metadata(&path).unwrap().len();
        assert_eq!(l.items[0].packed, Some(len));
        assert_eq!(read(&path, f, "app.log", 11).unwrap(), b"hello world");
        assert!(
            read(&path, f, "app.log", 10)
                .unwrap_err()
                .contains("Too big")
        );
        assert!(
            read(&path, f, "other", 99)
                .unwrap_err()
                .contains("isn't in")
        );
        assert_eq!(
            read_part(&path, f, "app.log", 4, 4, 99).unwrap(),
            (b"o wo".to_vec(), 11)
        );
        let out = dir.join("out");
        assert_eq!(extract(&path, f, "app.log", &out).unwrap(), 11);
        assert_eq!(std::fs::read(&out).unwrap(), b"hello world");

        let zip = dir.join(zip_name("app.log.gz"));
        let stop = std::sync::atomic::AtomicBool::new(false);
        assert_eq!(to_zip(&path, f, &zip, &stop).unwrap(), 1);
        let mut z = ferry_zip::Zip::open(File::open(&zip).unwrap()).unwrap();
        let got = z.read_name("app.log", 100).unwrap().unwrap();
        assert_eq!(got, b"hello world");

        // Cut short, or not gzip at all: said, and nothing half-unpacked left.
        let whole = gz(&vec![7; 100_000]);
        for bad in [&whole[..whole.len() - 9], b"plain text, not gzip"] {
            std::fs::write(&path, bad).unwrap();
            assert!(list(&path, f, 10).unwrap_err().contains("app.log.gz"));
            assert!(extract(&path, f, "app.log", &out).is_err());
            assert!(!out.exists());
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn names_are_written_as_a_zip_listing_writes_them() {
        assert_eq!(clean("a\\b.txt", false), "a/b.txt");
        assert_eq!(clean("./a/b", true), "a/b/");
        assert_eq!(clean("/a/", true), "a/");
        assert_eq!(clean("./", true), "");
    }
}
