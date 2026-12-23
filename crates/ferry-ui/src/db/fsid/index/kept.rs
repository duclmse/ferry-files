//! The unpacked copy of an index, kept in Ferry's cache when asked, so the next open of the same
//! file reads it where it is instead of unpacking it again.
//!
//! The copy is the [`Disk`] as it was written, then a trailer with what the index holds in memory
//! (extensions, extra names, meta, header), then a footer: where the trailer starts, this
//! format's number and a magic. The trailer names the file it came from with its size and
//! modified time, and a copy that doesn't match the file is unpacked again and replaced. One copy
//! per path: a file's name in the cache is its path's hash.

use super::disk::Disk;
use super::{Body, Extra, Index, RECORD_BYTES, damaged, le_u64};
use std::collections::HashMap;
use std::fs::File;
use std::io::{self, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::UNIX_EPOCH;

const MAGIC: &[u8; 8] = b"FSIDKEPT";
/// Changes when what's kept changes, so older copies are unpacked again.
const FORMAT: u32 = 2;
const FOOTER: u64 = 20;

/// Names the header may have, as `Index::header` holds them.
const HEADER_NAMES: [&str; 9] = [
    "version",
    "usn_checkpoint",
    "file_bytes",
    "raw_bytes",
    "compressed_bytes",
    "entries",
    "removed_entries",
    "crawl_generation",
    super::SKIPPED,
];

/// The file an index was read from, as it was then.
#[derive(Clone, PartialEq, Debug)]
pub struct Source {
    pub path: String,
    pub len: u64,
    /// Nanoseconds since 1970.
    pub mtime: i64,
}

impl Source {
    pub fn of(path: &Path, file: &File) -> io::Result<Source> {
        let m = file.metadata()?;
        let mtime = m.modified()?;
        let mtime = match mtime.duration_since(UNIX_EPOCH) {
            Ok(d) => d.as_nanos() as i64,
            Err(e) => -(e.duration().as_nanos() as i64),
        };
        // The same file by another name is kept twice, but it's never mistaken for another.
        let path = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        Ok(Source {
            path: path.to_string_lossy().into_owned(),
            len: m.len(),
            mtime,
        })
    }
}

/// Ferry's folder for kept copies.
pub fn dir() -> PathBuf {
    dirs::cache_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("ferry-files")
        .join("indexes")
}

/// Where the copy of the file at `path` is kept in `dir`.
pub fn file_for(dir: &Path, path: &str) -> PathBuf {
    // FNV-1a: the same in every build, which std's hasher doesn't promise.
    let hash = path.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3)
    });
    dir.join(format!("{hash:016x}.unpacked"))
}

fn cant(e: io::Error) -> String {
    format!("Can't keep the unpacked copy in Ferry's cache: {e}")
}

fn varint(out: &mut Vec<u8>, mut v: u64) {
    while v >= 0x80 {
        out.push(v as u8 | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

fn zigzag(out: &mut Vec<u8>, v: i64) {
    varint(out, ((v << 1) ^ (v >> 63)) as u64);
}

fn string(out: &mut Vec<u8>, s: &str) {
    varint(out, s.len() as u64);
    out.extend(s.as_bytes());
}

fn option(out: &mut Vec<u8>, s: &Option<String>) {
    match s {
        None => out.push(0),
        Some(s) => {
            out.push(1);
            string(out, s);
        }
    }
}

/// Writes `index`'s copy into `dir`, in place of any kept before for its file; returns its size.
pub fn write(index: &Index, source: &Source, dir: &Path) -> Result<u64, String> {
    std::fs::create_dir_all(dir).map_err(cant)?;
    let to = file_for(dir, &source.path);
    let part = to.with_extension("part");
    let wrote = (|| {
        let mut w = BufWriter::with_capacity(1 << 20, File::create(&part)?);
        let at = index.disk.copy_to(&mut w)?;
        let mut t = vec![];
        string(&mut t, &source.path);
        varint(&mut t, source.len);
        zigzag(&mut t, source.mtime);
        varint(&mut t, index.disk.arena());
        varint(&mut t, u64::from(index.count));
        varint(&mut t, index.live);
        varint(&mut t, index.exts.len() as u64);
        for e in &index.exts {
            string(&mut t, e);
        }
        // In number order, so a copy of the same index is the same bytes.
        let mut extra: Vec<_> = index.extra.iter().collect();
        extra.sort_unstable_by_key(|x| *x.0);
        varint(&mut t, extra.len() as u64);
        for (i, x) in extra {
            varint(&mut t, u64::from(*i));
            option(&mut t, &x.name);
            option(&mut t, &x.archive);
        }
        varint(&mut t, index.meta.len() as u64);
        for (k, v) in &index.meta {
            string(&mut t, k);
            string(&mut t, v);
        }
        varint(&mut t, index.header.len() as u64);
        for (k, v) in &index.header {
            string(&mut t, k);
            zigzag(&mut t, *v);
        }
        t.extend(at.to_le_bytes());
        t.extend(FORMAT.to_le_bytes());
        t.extend(MAGIC);
        w.write_all(&t)?;
        let f = w.into_inner().map_err(|e| e.into_error())?;
        let len = f.metadata()?.len();
        drop(f);
        std::fs::rename(&part, &to)?;
        Ok(len)
    })();
    if wrote.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    wrote.map_err(cant)
}

/// Deletes the copy kept for `source`, if there is one.
pub fn forget(source: &Source, dir: &Path) -> Result<(), String> {
    match std::fs::remove_file(file_for(dir, &source.path)) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(format!(
            "Can't delete the unpacked copy in Ferry's cache: {e}"
        )),
        _ => Ok(()),
    }
}

/// The index kept for `source` in `dir`; None when there's none, or it's of another version of
/// the file (or damaged), so it's unpacked again.
pub fn open(source: &Source, dir: &Path) -> Result<Option<Index>, String> {
    let Ok(mut file) = File::open(file_for(dir, &source.path)) else {
        return Ok(None);
    };
    Ok(read(&mut file, source)
        .ok()
        .flatten()
        .map(|k| k.into_index(file)))
}

/// What's read of a kept copy, before it's an `Index`.
struct Kept {
    arena: u64,
    count: u32,
    live: u64,
    exts: Vec<String>,
    extra: HashMap<u32, Extra>,
    meta: Vec<(String, String)>,
    header: Vec<(&'static str, i64)>,
    source: Source,
}

impl Kept {
    fn into_index(self, file: File) -> Index {
        Index {
            disk: Disk::kept(file, self.arena, self.count),
            count: self.count,
            exts: self.exts,
            extra: self.extra,
            meta: self.meta,
            header: self.header,
            live: self.live,
            source: Some(self.source),
            kept: AtomicBool::new(true),
        }
    }
}

fn read(file: &mut File, want: &Source) -> Result<Option<Kept>, String> {
    let io = |e: io::Error| damaged(&e.to_string());
    let len = file.metadata().map_err(io)?.len();
    if len < FOOTER {
        return Ok(None);
    }
    let mut foot = [0; FOOTER as usize];
    file.seek(SeekFrom::Start(len - FOOTER)).map_err(io)?;
    file.read_exact(&mut foot).map_err(io)?;
    let at = le_u64(&foot[..8]);
    if &foot[12..] != MAGIC
        || u32::from_le_bytes([foot[8], foot[9], foot[10], foot[11]]) != FORMAT
        || at > len - FOOTER
    {
        return Ok(None);
    }
    let mut trailer = vec![];
    file.seek(SeekFrom::Start(at)).map_err(io)?;
    file.take(len - FOOTER - at)
        .read_to_end(&mut trailer)
        .map_err(io)?;
    let mut b = Body { r: &trailer[..] };
    let source = Source {
        path: b.string()?,
        len: b.u64()?,
        mtime: b.i64()?,
    };
    if source != *want {
        return Ok(None);
    }
    let arena = b.u64()?;
    let count = b.u32()?;
    // The disk's three parts end where the trailer starts, or the copy is damaged.
    let disk_len = u64::from(count)
        .checked_mul(RECORD_BYTES + 4)
        .and_then(|n| n.checked_add(arena)?.checked_add(4));
    if disk_len != Some(at) {
        return Ok(None);
    }
    let live = b.u64()?;
    let mut exts = vec![];
    for _ in 0..b.u64()? {
        exts.push(b.string()?);
    }
    let mut extra = HashMap::new();
    for _ in 0..b.u64()? {
        let i = b.u32()?;
        extra.insert(
            i,
            Extra {
                name: b.option(Body::string)?,
                archive: b.option(Body::string)?,
            },
        );
    }
    let mut meta = vec![];
    for _ in 0..b.u64()? {
        meta.push((b.string()?, b.string()?));
    }
    let mut header = vec![];
    for _ in 0..b.u64()? {
        let name = b.string()?;
        let Some(name) = HEADER_NAMES.iter().find(|n| **n == name) else {
            return Ok(None);
        };
        header.push((*name, b.i64()?));
    }
    Ok(Some(Kept {
        arena,
        count,
        live,
        exts,
        extra,
        meta,
        header,
        source,
    }))
}
