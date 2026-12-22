//! The files a database is read from: `index.fsid` here, and file lists in [`efu`].
//!
//! `index.fsid` is read as docs/fs/reference/index-fsid-format.md describes it (version 5).
//!
//! fsd's own reader is in fs-daemon, which Ferry's crates don't depend on. Everything in the
//! file is checked before it's used, as the document lists, but for two entries having the same
//! path: that would take a set of every path, and here it only shows a row twice.
//!
//! Neither is held in memory: they're unpacked into a temporary file ([`disk`]), of which a query
//! reads the ranges it needs.

mod disk;
mod efu;
pub mod kept;

use disk::{Build, Disk, RECORD_BYTES};
pub use disk::{Find, Reader};
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Seek};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

const MAGIC: &[u8; 4] = b"FSID";
const VERSION: u16 = 5;
const HEADER: usize = 30;
pub const NO_PARENT: u32 = u32::MAX;
/// A size a list doesn't give.
pub const UNKNOWN_SIZE: u64 = u64::MAX;
/// How much of a file is read to tell what it is.
const START: usize = 4096;
/// The shortest an entry can be: a byte for each field.
const MIN_ENTRY: u64 = 13;

pub const DIR: u8 = 1;
pub const HIDDEN: u8 = 2;
pub const LINK: u8 = 4;
pub const CONTENT: u8 = 8;
const EXTRA: u8 = 16;
/// Removed, and kept only because other entries' paths go through it.
const DEAD: u8 = 32;

pub struct Entry {
    tail_off: u64,
    pub size: u64,
    /// Unix seconds, as `ctime`; 0 when it isn't known.
    pub mtime: i64,
    pub ctime: i64,
    tail_len: u32,
    parent: u32,
    name_off: u32,
    archive_len: u32,
    ext: u32,
    pub attrib: u32,
    pub generation: u32,
    pub flags: u8,
}

/// What an entry's path can't say.
struct Extra {
    name: Option<String>,
    archive: Option<String>,
}

pub struct Index {
    disk: Disk,
    count: u32,
    exts: Vec<String>,
    extra: HashMap<u32, Extra>,
    pub meta: Vec<(String, String)>,
    /// The file's own facts, by name.
    pub header: Vec<(&'static str, i64)>,
    /// Entries that aren't dead.
    pub live: u64,
    /// The file it was read from, as it was then: None for the tests' own.
    source: Option<kept::Source>,
    /// Its unpacked copy is kept in Ferry's cache.
    kept: AtomicBool,
}

fn damaged(why: &str) -> String {
    format!("The index is damaged, or still being copied: {why}.")
}

fn le_u64(b: &[u8]) -> u64 {
    b.iter().rev().fold(0, |v, b| v << 8 | u64::from(*b))
}

/// Reads postcard's encoding from the decompressed body.
struct Body<R> {
    r: R,
}

impl<R: BufRead> Body<R> {
    fn byte(&mut self) -> Result<u8, String> {
        let mut b = [0];
        self.r
            .read_exact(&mut b)
            .map_err(|_| damaged("it ends too soon"))?;
        Ok(b[0])
    }

    fn u64(&mut self) -> Result<u64, String> {
        let mut v = 0u64;
        for i in 0..10 {
            let b = self.byte()?;
            // The tenth byte has room for one bit.
            if i == 9 && b > 1 {
                break;
            }
            v |= u64::from(b & 0x7f) << (7 * i);
            if b & 0x80 == 0 {
                return Ok(v);
            }
        }
        Err(damaged("a number in it is too long"))
    }

    fn u32(&mut self) -> Result<u32, String> {
        u32::try_from(self.u64()?).map_err(|_| damaged("a number in it is too big"))
    }

    fn i64(&mut self) -> Result<i64, String> {
        let v = self.u64()?;
        Ok((v >> 1) as i64 ^ -((v & 1) as i64))
    }

    fn string(&mut self) -> Result<String, String> {
        let len = self.u64()?;
        let mut b = Vec::new();
        // The length isn't trusted for the allocation: it grows as bytes come.
        (&mut self.r)
            .take(len)
            .read_to_end(&mut b)
            .map_err(|e| damaged(&e.to_string()))?;
        if b.len() as u64 != len {
            return Err(damaged("it ends too soon"));
        }
        String::from_utf8(b).map_err(|_| damaged("text in it isn't UTF-8"))
    }

    fn option<T>(
        &mut self,
        f: impl FnOnce(&mut Self) -> Result<T, String>,
    ) -> Result<Option<T>, String> {
        match self.byte()? {
            0 => Ok(None),
            1 => f(self).map(Some),
            _ => Err(damaged("a field is neither there nor missing")),
        }
    }
}

impl Index {
    /// Reads the file at `path`, or the copy of it kept in Ferry's cache.
    pub fn open(path: &Path) -> Result<Index, String> {
        Index::open_in(path, &kept::dir())
    }

    /// `open`, with copies kept in `dir`. A copy kept of an older version of the file is made
    /// again from this one.
    pub fn open_in(path: &Path, dir: &Path) -> Result<Index, String> {
        let cant = |e: std::io::Error| format!("Can't read {}: {e}", path.display());
        let file = File::open(path).map_err(cant)?;
        let source = kept::Source::of(path, &file).map_err(cant)?;
        if let Some(index) = kept::open(&source, dir)? {
            return Ok(index);
        }
        let had = kept::file_for(dir, &source.path).exists();
        let mut index = Index::unpack(path, file)?;
        index.source = Some(source);
        // A failure here costs only the next open's time.
        if had && index.keep_in(dir).is_err() {
            index.kept.store(false, Ordering::Relaxed);
        }
        Ok(index)
    }

    /// Whether its unpacked copy is kept in Ferry's cache; None when it can't be.
    pub fn is_kept(&self) -> Option<bool> {
        self.source.as_ref()?;
        Some(self.kept.load(Ordering::Relaxed))
    }

    /// Keeps its unpacked copy in `dir`, for the file's next open; returns its size.
    pub fn keep_in(&self, dir: &Path) -> Result<u64, String> {
        let source = self
            .source
            .as_ref()
            .ok_or("This index has no file to keep it for.")?;
        let len = kept::write(self, source, dir)?;
        self.kept.store(true, Ordering::Relaxed);
        Ok(len)
    }

    /// Deletes its copy from `dir`: the next open unpacks the file again.
    pub fn forget_in(&self, dir: &Path) -> Result<(), String> {
        if let Some(source) = &self.source {
            kept::forget(source, dir)?;
        }
        self.kept.store(false, Ordering::Relaxed);
        Ok(())
    }

    fn unpack(path: &Path, mut file: File) -> Result<Index, String> {
        let cant = |e: std::io::Error| format!("Can't read {}: {e}", path.display());
        let len = file.metadata().map_err(cant)?.len();
        let mut head = Vec::with_capacity(START);
        (&mut file)
            .take(START as u64)
            .read_to_end(&mut head)
            .map_err(cant)?;
        if !head.starts_with(MAGIC) {
            if !efu::looks_like(&head) {
                return Err(
                    "That file isn't a Ferry index (.fsid) or an Everything file list (.efu)."
                        .into(),
                );
            }
            file.read_to_end(&mut head).map_err(cant)?;
            return efu::read(head);
        }
        if head.len() < HEADER {
            return Err(damaged("it ends too soon"));
        }
        let version = u16::from_le_bytes([head[4], head[5]]);
        if version != VERSION {
            return Err(format!(
                "That index is version {version}, and this driver reads version {VERSION}. {}",
                if version > VERSION {
                    "Update the driver."
                } else {
                    "Let a newer Ferry save the index again."
                }
            ));
        }
        let checkpoint = le_u64(&head[6..14]);
        let raw_len = le_u64(&head[14..22]);
        let data_len = le_u64(&head[22..30]);
        if data_len > len.saturating_sub(HEADER as u64) {
            return Err(damaged("it ends too soon"));
        }
        file.seek(std::io::SeekFrom::Start(HEADER as u64))
            .map_err(cant)?;
        let body = zstd::Decoder::new(file.take(data_len)).map_err(|e| damaged(&e.to_string()))?;
        let mut index = Index::read(
            BufReader::with_capacity(1 << 18, body.take(raw_len)),
            raw_len,
        )?;
        index.header.splice(
            0..0,
            [
                ("version", i64::from(version)),
                ("usn_checkpoint", checkpoint as i64),
                ("file_bytes", len as i64),
                ("raw_bytes", raw_len as i64),
                ("compressed_bytes", data_len as i64),
            ],
        );
        Ok(index)
    }

    /// Reads a body of `raw_len` bytes, unpacking it as it comes.
    fn read(r: impl BufRead, raw_len: u64) -> Result<Index, String> {
        let mut b = Body { r };
        let mut out = Build::new()?;
        let arena_len = b.u64()?;
        if arena_len > raw_len {
            return Err(damaged("its paths are longer than it is"));
        }
        let mut left = arena_len;
        while left > 0 {
            let got = b.r.fill_buf().map_err(|e| damaged(&e.to_string()))?;
            let n = got.len().min(usize::try_from(left).unwrap_or(usize::MAX));
            if n == 0 {
                return Err(damaged("it ends too soon"));
            }
            out.tails(&got[..n])?;
            b.r.consume(n);
            left -= n as u64;
        }
        let count = b.u64()?;
        // Bounds what a damaged count can make us reserve, too.
        if count > (raw_len - arena_len) / MIN_ENTRY || count >= u64::from(NO_PARENT) {
            return Err(damaged("it says it has more entries than it can hold"));
        }
        let count = count as u32;
        out.entries(count)?;
        let (mut live, mut most_ext) = (0, 0);
        // The entries that may have a row in `extra`: few, if any.
        let mut with_extra = HashSet::new();
        for i in 0..count {
            let e = entry(&mut b, i)?;
            let tail = out
                .tail(&e)?
                .ok_or_else(|| damaged("an entry's path isn't in it"))?;
            if !tail.is_char_boundary(e.name_off as usize) {
                return Err(damaged("an entry's name isn't in its path"));
            }
            live += u64::from(e.flags & DEAD == 0);
            most_ext = most_ext.max(e.ext);
            if e.flags & EXTRA != 0 {
                with_extra.insert(i);
            }
            out.entry(i, &e)?;
        }
        let mut exts = vec![];
        for _ in 0..b.u64()? {
            exts.push(b.string()?);
        }
        if most_ext as usize > exts.len() {
            return Err(damaged("an entry's extension isn't in it"));
        }
        let mut extra = HashMap::new();
        for _ in 0..b.u64()? {
            let i = b.u32()?;
            b.option(Body::i64)?; // The record's id.
            b.option(Body::string)?; // Its document in the full-text index.
            let x = Extra {
                name: b.option(Body::string)?,
                archive: b.option(Body::string)?,
            };
            if i >= count {
                return Err(damaged("it describes an entry it doesn't have"));
            }
            if with_extra.contains(&i) && (x.name.is_some() || x.archive.is_some()) {
                extra.insert(i, x);
            }
        }
        let mut meta = vec![];
        for _ in 0..b.u64()? {
            meta.push((b.string()?, b.string()?));
        }
        let crawls = b.i64()?;
        Ok(Index {
            header: vec![
                ("entries", live as i64),
                ("removed_entries", (u64::from(count) - live) as i64),
                ("crawl_generation", crawls),
            ],
            disk: out.finish()?,
            count,
            exts,
            extra,
            meta,
            live,
            source: None,
            kept: AtomicBool::new(false),
        })
    }

    /// Entries, removed ones too: they're numbered from 0 to here.
    pub fn len(&self) -> usize {
        self.count as usize
    }

    /// The entry numbered `i`, unless it was removed.
    pub fn get(&self, r: &mut Reader, i: u32) -> Result<Option<Entry>, String> {
        Ok(Some(r.entry(&self.disk, i)?).filter(|e| e.flags & DEAD == 0))
    }

    pub fn path(&self, r: &mut Reader, e: &Entry) -> Result<String, String> {
        r.path(&self.disk, e)
    }

    pub fn name(&self, r: &mut Reader, i: u32, e: &Entry) -> Result<String, String> {
        if let Some(name) = self.extra.get(&i).and_then(|x| x.name.as_ref()) {
            return Ok(name.clone());
        }
        let tail = r.tail(&self.disk, e)?;
        // Checked when unpacked, but a kept copy may have changed since.
        tail.get(e.name_off as usize..)
            .map(str::to_string)
            .ok_or_else(|| damaged("an entry's name isn't in its path"))
    }

    pub fn extension(&self, e: &Entry) -> Option<&str> {
        let i = (e.ext as usize).checked_sub(1)?;
        self.exts.get(i).map(String::as_str)
    }

    /// The archive the entry at `path` is inside.
    pub fn archive<'a>(&'a self, i: u32, e: &Entry, path: &'a str) -> Option<&'a str> {
        if e.archive_len > 0 {
            return path.get(..e.archive_len as usize);
        }
        self.extra.get(&i)?.archive.as_deref()
    }

    /// The numbers of the entries `find` is after for `path`, perhaps with others; None when
    /// they're so many that all may as well be read.
    pub fn find(&self, r: &mut Reader, path: &str, find: Find) -> Result<Option<Vec<u32>>, String> {
        // As fsd has it (`SUBTREE_SHARE`): links lead all over the file.
        let cap = match find {
            Find::Start { .. } => self.len() / 8 + 1000,
            Find::In | Find::At => usize::MAX,
        };
        r.walk(&self.disk, path, find, cap)
    }
}

/// The folder `path` is in, or the archive when it's at the top of one; None for a root.
pub fn folder(path: &str) -> Option<&str> {
    let cut = path.rfind(['/', '\\'])?;
    if cut + 1 == path.len() {
        return None;
    }
    let up = &path[..cut];
    if let Some(archive) = up.strip_suffix('!') {
        return Some(archive);
    }
    // "/a" is in "/", and "C:\a" in "C:\".
    if up.is_empty() || up.ends_with(':') {
        return Some(&path[..=cut]);
    }
    Some(up)
}

fn entry(b: &mut Body<impl BufRead>, number: u32) -> Result<Entry, String> {
    let tail_off = b.u64()?;
    let tail_len = b.u32()?;
    let parent = b.u32()?;
    let name_off = b.u32()?;
    let archive_len = b.u32()?;
    let ext = b.u32()?;
    let size = b.u64()?;
    let mtime = b.i64()?;
    let ctime = b.i64()?;
    b.i64()?; // When it was indexed: fsd doesn't keep it, and writes 0.
    let e = Entry {
        tail_off,
        tail_len,
        parent,
        name_off,
        archive_len,
        ext,
        size,
        mtime,
        ctime,
        attrib: b.u32()?,
        flags: b.byte()?,
        generation: b.u32()?,
    };
    if parent != NO_PARENT && parent >= number {
        return Err(damaged("an entry comes before the folder it's in"));
    }
    Ok(e)
}

#[cfg(test)]
pub use efu::tests::sample as list_sample;

#[cfg(test)]
pub mod tests {
    use super::*;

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

    /// Tail, parent, where its name starts, archive_len, ext, size, mtime, flags.
    type Row<'a> = (&'a str, u32, u32, u32, u32, u64, i64, u8);

    const ROWS: [Row; 7] = [
        ("/data", NO_PARENT, 1, 0, 0, 0, 1_765_856_793, DIR),
        ("/a.txt", 0, 1, 0, 1, 10, 1_765_856_793, 0),
        ("/gone", 0, 1, 0, 0, 0, 0, DEAD),
        ("/é.txt", 2, 1, 0, 1, 30, -1, HIDDEN),
        ("/b.zip", 0, 1, 0, 2, 5_000_000_000, 0, CONTENT),
        ("!/in/c.txt", 4, 5, 11, 1, 7, 0, 0),
        ("/link", 0, 1, 0, 0, 0, 0, LINK | EXTRA),
    ];

    fn body(rows: &[Row]) -> Vec<u8> {
        let mut b = vec![];
        string(&mut b, &rows.iter().map(|r| r.0).collect::<String>());
        varint(&mut b, rows.len() as u64);
        let mut off = 0;
        for r in rows {
            varint(&mut b, off);
            off += r.0.len() as u64;
            for v in [
                r.0.len() as u64,
                r.1.into(),
                r.2.into(),
                r.3.into(),
                r.4.into(),
                r.5,
            ] {
                varint(&mut b, v);
            }
            for v in [r.6, r.6, 0] {
                zigzag(&mut b, v);
            }
            varint(&mut b, 0);
            b.push(r.7);
            varint(&mut b, 3);
        }
        varint(&mut b, 2);
        string(&mut b, "txt");
        string(&mut b, "zip");
        // One extra row, with a name that isn't the path's.
        varint(&mut b, 1);
        varint(&mut b, rows.len() as u64 - 1);
        b.extend([0, 0, 1]);
        string(&mut b, "Shown name");
        b.push(0);
        varint(&mut b, 1);
        string(&mut b, "last_crawl_time");
        string(&mut b, "9");
        zigzag(&mut b, 3);
        b
    }

    fn file(version: u16, body: &[u8]) -> Vec<u8> {
        let data = zstd::encode_all(body, 1).unwrap();
        let mut f = MAGIC.to_vec();
        f.extend(version.to_le_bytes());
        f.extend(0u64.to_le_bytes());
        f.extend((body.len() as u64).to_le_bytes());
        f.extend((data.len() as u64).to_le_bytes());
        f.extend(data);
        f
    }

    pub fn open(bytes: &[u8]) -> Result<Index, String> {
        let t = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(t.path(), bytes).unwrap();
        // Never Ferry's own cache.
        Index::open_in(t.path(), &tempfile::tempdir().unwrap().path().join("kept"))
    }

    /// Everything a query can see of `x`.
    fn seen(x: &Index) -> Vec<String> {
        let r = &mut Reader::new();
        let mut out: Vec<String> = (0..x.count)
            .map(|i| match x.get(r, i).unwrap() {
                None => "removed".into(),
                Some(e) => {
                    let path = x.path(r, &e).unwrap();
                    format!(
                        "{path} {} {:?} {:?} {} {} {} {}",
                        x.name(r, i, &e).unwrap(),
                        x.extension(&e),
                        x.archive(i, &e, &path),
                        e.size,
                        e.mtime,
                        e.attrib,
                        e.flags
                    )
                }
            })
            .collect();
        out.push(format!("{:?} {:?} {}", x.meta, x.header, x.live));
        for (path, find) in [
            ("/data", Find::In),
            ("/data/b.zip", Find::Start { nocase: true }),
        ] {
            out.push(format!("{:?}", x.find(r, path, find).unwrap()));
        }
        out
    }

    #[test]
    fn an_unpacked_copy_kept_opens_as_the_file_did() {
        let dir = tempfile::tempdir().unwrap();
        let (path, cache) = (dir.path().join("index.fsid"), dir.path().join("cache"));
        std::fs::write(&path, file(VERSION, &body(&ROWS))).unwrap();
        let first = Index::open_in(&path, &cache).unwrap();
        assert_eq!(first.is_kept(), Some(false));
        let len = first.keep_in(&cache).unwrap();
        assert_eq!(first.is_kept(), Some(true));
        let kept = std::fs::read_dir(&cache)
            .unwrap()
            .map(|e| e.unwrap().path())
            .collect::<Vec<_>>();
        assert_eq!(kept.len(), 1, "no part file left");
        assert_eq!(std::fs::metadata(&kept[0]).unwrap().len(), len);
        // The file isn't read again: a copy that weren't used would fail here.
        let again = Index::open_in(&path, &cache).unwrap();
        assert_eq!(again.is_kept(), Some(true));
        assert_eq!(seen(&again), seen(&first));
        assert_eq!(std::fs::read(&kept[0]).unwrap().len() as u64, len);

        // A changed file is unpacked again, and its copy made again, being kept.
        let fewer = &ROWS[..4];
        std::fs::write(&path, file(VERSION, &body(fewer))).unwrap();
        let later = std::time::SystemTime::now() + std::time::Duration::from_secs(5);
        File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(later)
            .unwrap();
        let changed = Index::open_in(&path, &cache).unwrap();
        assert_eq!(changed.len(), 4);
        assert_eq!(changed.is_kept(), Some(true));
        let reread = Index::open_in(&path, &cache).unwrap();
        assert_eq!(seen(&reread), seen(&changed));

        // A damaged copy is made again too.
        let bytes = std::fs::read(&kept[0]).unwrap();
        std::fs::write(&kept[0], &bytes[..bytes.len() - 30]).unwrap();
        let mended = Index::open_in(&path, &cache).unwrap();
        assert_eq!(seen(&mended), seen(&changed));
        assert_eq!(std::fs::read(&kept[0]).unwrap(), bytes);

        changed.forget_in(&cache).unwrap();
        assert_eq!(changed.is_kept(), Some(false));
        assert!(!kept[0].exists());
        assert_eq!(
            Index::open_in(&path, &cache).unwrap().is_kept(),
            Some(false)
        );
        // Deleting what's gone is no error.
        changed.forget_in(&cache).unwrap();
    }

    #[test]
    fn a_list_is_kept_too() {
        let dir = tempfile::tempdir().unwrap();
        let (path, cache) = (dir.path().join("old.efu"), dir.path().join("cache"));
        std::fs::write(
            &path,
            "Filename,Size,Date Modified,Date Created,Attributes\r\n\"D:\\a\\b.txt\",5,,,32\r\n",
        )
        .unwrap();
        let first = Index::open_in(&path, &cache).unwrap();
        first.keep_in(&cache).unwrap();
        let again = Index::open_in(&path, &cache).unwrap();
        assert_eq!(again.is_kept(), Some(true));
        assert_eq!(seen(&again), seen(&first));
    }

    pub fn sample() -> Index {
        open(&file(VERSION, &body(&ROWS))).unwrap()
    }

    #[test]
    fn paths_are_put_together_and_removed_entries_left_out() {
        let (x, r) = (sample(), &mut Reader::new());
        let paths: Vec<String> = (0..x.count)
            .filter_map(|i| x.get(r, i).unwrap().map(|e| x.path(r, &e).unwrap()))
            .collect();
        assert_eq!(
            paths,
            [
                "/data",
                "/data/a.txt",
                "/data/gone/é.txt",
                "/data/b.zip",
                "/data/b.zip!/in/c.txt",
                "/data/link"
            ]
        );
        assert_eq!((x.len(), x.live), (7, 6));
        let e = x.get(r, 5).unwrap().unwrap();
        assert_eq!(x.name(r, 5, &e).unwrap(), "c.txt");
        let path = x.path(r, &e).unwrap();
        assert_eq!(x.archive(5, &e, &path), Some("/data/b.zip"));
        let e = x.get(r, 6).unwrap().unwrap();
        assert_eq!(x.name(r, 6, &e).unwrap(), "Shown name");
        assert_eq!(x.meta, [("last_crawl_time".to_string(), "9".to_string())]);
        assert!(x.header.contains(&("crawl_generation", 3)));
    }

    #[test]
    fn a_walk_finds_what_reading_every_path_does() {
        let (x, r) = (sample(), &mut Reader::new());
        let all: Vec<(u32, String)> = (0..x.count)
            .map(|i| {
                let e = r.entry(&x.disk, i).unwrap();
                (i, x.path(r, &e).unwrap())
            })
            .collect();
        let want = |f: &dyn Fn(&str) -> bool| -> Vec<u32> {
            all.iter().filter(|(_, p)| f(p)).map(|(i, _)| *i).collect()
        };
        // Every path and every start of one, and some that aren't there.
        let mut asked: Vec<&str> = vec!["", "x", "/dat/", "/data/b.zip!/in/c.txt/more", "/DATA/A"];
        for (_, p) in &all {
            asked.extend((0..=p.len()).filter_map(|n| p.get(..n)));
        }
        for a in asked {
            let mut find = |f| x.find(r, a, f).unwrap().unwrap();
            assert_eq!(find(Find::At), want(&|p| p == a), "at {a}");
            assert_eq!(
                find(Find::Start { nocase: false }),
                want(&|p| p.starts_with(a)),
                "from {a}"
            );
            let lower = a.to_ascii_lowercase();
            assert_eq!(
                find(Find::Start { nocase: true }),
                want(&|p| p.to_ascii_lowercase().starts_with(&lower)),
                "from {a} in any case"
            );
            let found = find(Find::In);
            for i in want(&|p| folder(p) == Some(a)) {
                assert!(found.contains(&i), "{i} in {a}");
            }
        }
    }

    #[test]
    fn folders_of_paths() {
        assert_eq!(folder("/data/a"), Some("/data"));
        assert_eq!(folder("/data"), Some("/"));
        assert_eq!(folder("/"), None);
        assert_eq!(folder("C:\\x"), Some("C:\\"));
        assert_eq!(folder("/a.zip!/b"), Some("/a.zip"));
        assert_eq!(folder("/a.zip!/d/b"), Some("/a.zip!/d"));
    }

    #[test]
    fn other_files_and_versions_are_refused() {
        let why = |b: &[u8]| open(b).err().unwrap();
        assert!(why(b"SQLite format 3\0").contains("isn't a Ferry index"));
        assert!(why(b"").contains("isn't a Ferry index"));
        assert!(why(&file(6, &body(&ROWS))).contains("version 6"));
        assert!(why(&file(VERSION, &body(&ROWS))[..HEADER - 2]).contains("ends too soon"));
    }

    #[test]
    fn damage_is_an_error_not_a_crash() {
        let whole = body(&ROWS);
        for cut in 0..whole.len() {
            assert!(open(&file(VERSION, &whole[..cut])).is_err(), "cut at {cut}");
        }
        // Any byte changed may read as something else, but never panics, paths included.
        for at in 0..whole.len() {
            for to in [0, 0x7f, 0xff] {
                let mut b = whole.clone();
                b[at] = to;
                if let Ok(x) = open(&file(VERSION, &b)) {
                    let r = &mut Reader::new();
                    for i in 0..x.count {
                        let Some(e) = x.get(r, i).unwrap() else {
                            continue;
                        };
                        let p = x.path(r, &e).unwrap();
                        let _ = (x.extension(&e), x.archive(i, &e, &p), folder(&p));
                        x.name(r, i, &e).unwrap();
                        x.find(r, &p, Find::In).unwrap();
                    }
                }
            }
        }
        let mut own = ROWS;
        own[1].1 = 1;
        assert!(open(&file(VERSION, &body(&own))).is_err());
        let mut lie = vec![0];
        varint(&mut lie, u64::MAX / 2);
        assert!(open(&file(VERSION, &lie)).is_err());
    }
}
