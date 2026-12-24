//! An Everything file list made an index: a version 6 `index.fsid`, as
//! docs/fs/reference/index-fsid-format.md has it and fsd's own `blocks.rs` writes it.
//!
//! The entries are what fsd makes of a list's rows (`file_lists.rs` there), but that a row without
//! attributes is a folder when others are in it. A folder that's only named by the paths in it
//! gets no entry, as the list has none.

use super::disk::{RECORD_BYTES, pack};
use super::{
    DIR, Entry, HIDDEN, IN_PLACE, IN_PLACE_HEADER, LINK, MAGIC, NO_PARENT, efu, efu::trimmed,
};
use ferry_core::device::{Device, basename};
use fs_protocol::{attrib, efu as list};
use std::collections::HashMap;
use std::fs::File;
use std::io::{self, BufWriter, Read, Seek, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

/// fsd's sizes: a records block holds whole records.
const BLOCK: usize = 16 << 10;
const LEVEL: i32 = 3;
/// The end of a list of children.
const NONE: u32 = u32::MAX;

/// What was made.
pub struct Made {
    /// The index's path on the device.
    pub path: String,
    pub entries: u64,
    /// The list's rows left out, as they can't be read.
    pub skipped: u64,
}

/// The name of the index made of the list `name`: `x.efu` makes `x.fsid`.
fn index_name(name: &str) -> String {
    format!(
        "{}.fsid",
        name.rsplit_once('.').map_or(name, |(stem, _)| stem)
    )
}

/// The list at `path` on `dev` made an index beside it, never over a file already there. `far` is
/// told how far it is, from 0 to 1.
pub fn to_fsid(
    dev: &Device,
    path: &str,
    size: u64,
    stop: &AtomicBool,
    far: &dyn Fn(f64),
) -> Result<Made, String> {
    let dir = tempfile::tempdir().map_err(|e| format!("Can't make a temporary folder: {e}"))?;
    let (from, to) = (dir.path().join("list.efu"), dir.path().join("list.fsid"));
    // Reading is taken for the first half, writing for the rest.
    let mut read = |n: u64| far((n as f64 / size.max(1) as f64).min(1.) / 2.);
    dev.read_to(path, &from, &mut read, stop)
        .map_err(|e| format!("Couldn't read {}: {e}", basename(path)))?;
    let (entries, skipped) = convert(&from, &to, stop, &|f| far(0.5 + f / 2.))?;
    let path = ferry_core::files::put_beside(dev, path, &index_name(basename(path)), &to)?;
    Ok(Made {
        path,
        entries,
        skipped,
    })
}

/// Writes the list `from` as the index `to`: how many entries it has, and the rows left out.
fn convert(
    from: &Path,
    to: &Path,
    stop: &AtomicBool,
    far: &dyn Fn(f64),
) -> Result<(u64, u64), String> {
    let mut bytes = vec![];
    File::open(from)
        .and_then(|mut f| f.read_to_end(&mut bytes))
        .map_err(|e| format!("Couldn't read that file list: {e}"))?;
    if !efu::looks_like(&bytes[..bytes.len().min(super::START)]) {
        return Err("That file isn't an Everything file list (.efu).".into());
    }
    let list = efu::list(bytes)?;
    let index = Rows::of(&list.entries);
    let count = index.order.len() as u64;
    let file = File::create(to).map_err(cant)?;
    index.write(file, stop, far)?;
    Ok((count, list.skipped as u64))
}

fn cant(e: io::Error) -> String {
    format!("Can't write the index in the temporary folder: {e}")
}

/// A list's rows as an index's entries, not yet numbered.
struct Rows<'a> {
    rows: Vec<Row<'a>>,
    /// The rows as they're numbered: a folder's together, then what's in each in turn, so that
    /// parents come first and a folder is read in one run of blocks.
    order: Vec<u32>,
}

struct Row<'a> {
    path: &'a str,
    e: &'a list::Entry,
    parent: u32,
    /// Where its tail starts in its path: after its parent's.
    cut: usize,
    /// Others are in it as in a folder.
    holds: bool,
}

impl<'a> Rows<'a> {
    fn of(entries: &'a [list::Entry]) -> Self {
        let mut rows: Vec<Row> = Vec::with_capacity(entries.len());
        let mut at: HashMap<&str, u32> = HashMap::with_capacity(entries.len());
        for e in entries {
            let path = trimmed(&e.path);
            // An index has a path once: the last row says what it is.
            if let Some(i) = at.get(path) {
                rows[*i as usize].e = e;
                continue;
            }
            at.insert(path, rows.len() as u32);
            rows.push(Row {
                path,
                e,
                parent: NO_PARENT,
                cut: 0,
                holds: false,
            });
        }
        let mut kids: Vec<Vec<u32>> = vec![vec![]; rows.len()];
        let mut top = vec![];
        for i in 0..rows.len() {
            let found = parent_of(rows[i].path, &at);
            let Some((p, cut)) = found else {
                top.push(i as u32);
                continue;
            };
            (rows[i].parent, rows[i].cut) = (p, cut);
            rows[p as usize].holds |= !rows[i].path[cut..].starts_with('!');
            kids[p as usize].push(i as u32);
        }
        // Each step in is to a longer path, so this ends, with every row once.
        let mut order = Vec::with_capacity(rows.len());
        let mut left: Vec<u32> = top.iter().rev().copied().collect();
        order.append(&mut top);
        while let Some(i) = left.pop() {
            let kids = std::mem::take(&mut kids[i as usize]);
            left.extend(kids.iter().rev());
            order.extend(kids);
        }
        Rows { rows, order }
    }

    fn write(&self, mut file: File, stop: &AtomicBool, far: &dyn Fn(f64)) -> Result<(), String> {
        let n = self.order.len();
        let mut number = vec![NONE; n];
        for (new, old) in (0..).zip(&self.order) {
            number[*old as usize] = new;
        }
        let rows = || self.order.iter().map(|i| &self.rows[*i as usize]);
        let parent = |r: &Row| match r.parent {
            NO_PARENT => NO_PARENT,
            p => number[p as usize],
        };
        // Backwards, so each folder's children are listed in order.
        let (mut first, mut next) = (vec![NONE; n + 1], vec![NONE; n]);
        for (i, r) in rows().enumerate().rev() {
            let up = match parent(r) {
                NO_PARENT => n,
                p => p as usize,
            };
            next[i] = std::mem::replace(&mut first[up], i as u32);
        }
        let steps = (2 * n).max(1) as f64;
        let step = |i: usize| -> Result<(), String> {
            if i.is_multiple_of(4096) {
                if stop.load(Ordering::Relaxed) {
                    return Err("Stopped.".into());
                }
                far(i as f64 / steps);
            }
            Ok(())
        };

        let mut out = Blocks::new(&mut file)?;
        out.part(BLOCK, 1);
        for (i, r) in rows().enumerate() {
            step(i)?;
            out.push(&r.path.as_bytes()[r.cut..])?;
        }
        out.end()?;

        out.part(BLOCK - BLOCK % RECORD_BYTES as usize, RECORD_BYTES as usize);
        let (mut exts, mut ext_ids) = (vec![], HashMap::new());
        let mut tail_off = 0;
        for (i, r) in rows().enumerate() {
            step(n + i)?;
            let mut e = r.entry(tail_off, parent(r))?;
            if e.flags & DIR == 0
                && let Some(x) = extension(&r.path[r.cut + e.name_off as usize..])
            {
                e.ext = *ext_ids.entry(x).or_insert_with_key(|x| {
                    exts.push(x.clone());
                    exts.len() as u32
                });
            }
            tail_off += u64::from(e.tail_len);
            out.push(&pack(&e, next[i]))?;
        }
        out.end()?;

        out.part(BLOCK, 4);
        for f in &first {
            out.push(&f.to_le_bytes())?;
        }
        out.end()?;

        let mut small = vec![];
        put(&mut small, exts.len() as u64);
        for x in &exts {
            put(&mut small, x.len() as u64);
            small.extend(x.as_bytes());
        }
        // No `extra` rows, no `meta`, and no crawl.
        small.extend([0, 0, 0]);
        out.part(small.len(), 1);
        out.push(&small)?;
        out.end()?;

        let (table_at, table_len) = out.finish()?;
        let mut head = vec![];
        head.extend(MAGIC);
        head.extend(IN_PLACE.to_le_bytes());
        head.extend([0; 2]);
        for v in [0, n as u64, n as u64, table_at, table_len] {
            head.extend(v.to_le_bytes());
        }
        head.resize(IN_PLACE_HEADER, 0);
        file.rewind()
            .and_then(|()| file.write_all(&head))
            .map_err(cant)
    }
}

/// The row `path` is in, and where its tail starts: as fsd's `parent_of`, which has nothing
/// extend "/".
fn parent_of(path: &str, at: &HashMap<&str, u32>) -> Option<(u32, usize)> {
    let cut = path.rfind(['/', '\\']).filter(|c| *c > 0)?;
    let head = &path[..cut];
    if let Some(p) = at.get(head) {
        return Some((*p, cut));
    }
    // An archive's top-level member is in the archive.
    let archive = head.strip_suffix('!')?;
    Some((*at.get(archive)?, archive.len()))
}

/// As the crawler stores it: in lowercase, and none for a dot-file.
fn extension(name: &str) -> Option<String> {
    let (stem, ext) = name.rsplit_once('.')?;
    (!stem.is_empty()).then(|| ext.to_lowercase())
}

impl Row<'_> {
    /// Its entry, but for its extension.
    fn entry(&self, tail_off: u64, parent: u32) -> Result<Entry, String> {
        let tail = &self.path[self.cut..];
        let name_off = match tail.rfind(['/', '\\']) {
            Some(i) if i + 1 < tail.len() => i + 1,
            _ => 0,
        };
        let windows = self.e.attributes.unwrap_or(0);
        let dir = self.e.is_dir() || self.e.attributes.is_none() && self.holds;
        let mut attrib = attrib::from_windows(windows);
        let mut flags = 0;
        if dir {
            flags |= DIR;
            attrib |= attrib::DIRECTORY;
        }
        if attrib & attrib::HIDDEN != 0 || tail[name_off..].starts_with('.') {
            flags |= HIDDEN;
        }
        if attrib & attrib::REPARSE_POINT != 0 {
            flags |= LINK;
        }
        let too_long = |_| "A path in that file list is too long.".to_string();
        Ok(Entry {
            tail_off,
            size: self.e.size.filter(|_| !dir).unwrap_or(0),
            mtime: self.e.mtime.unwrap_or(0).max(0),
            ctime: self.e.ctime.unwrap_or(0).max(0),
            tail_len: u32::try_from(tail.len()).map_err(too_long)?,
            parent,
            name_off: name_off as u32,
            archive_len: 0,
            ext: 0,
            attrib,
            generation: 0,
            flags,
        })
    }
}

fn put(out: &mut Vec<u8>, mut v: u64) {
    while v >= 0x80 {
        out.push(v as u8 | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

/// The file's parts as they go out, one after the other, each in blocks compressed alone.
struct Blocks<'a> {
    w: BufWriter<&'a mut File>,
    zstd: zstd::bulk::Compressor<'static>,
    at: u64,
    table: Vec<u8>,
    parts: u64,
    /// The part being written.
    block: usize,
    width: usize,
    raw: Vec<u8>,
    raw_len: u64,
    lens: Vec<u64>,
}

impl<'a> Blocks<'a> {
    fn new(file: &'a mut File) -> Result<Self, String> {
        let mut w = BufWriter::with_capacity(1 << 18, file);
        w.write_all(&[0; IN_PLACE_HEADER]).map_err(cant)?;
        Ok(Blocks {
            w,
            zstd: zstd::bulk::Compressor::new(LEVEL).map_err(cant)?,
            at: IN_PLACE_HEADER as u64,
            // How many parts the table has.
            table: vec![4],
            parts: 0,
            block: 0,
            width: 1,
            raw: vec![],
            raw_len: 0,
            lens: vec![],
        })
    }

    /// The next part, of blocks of `block` bytes, `width` of them a value.
    fn part(&mut self, block: usize, width: usize) {
        (self.block, self.width) = (block, width);
    }

    fn push(&mut self, mut b: &[u8]) -> Result<(), String> {
        self.raw_len += b.len() as u64;
        while !b.is_empty() {
            let (now, rest) = b.split_at(b.len().min(self.block - self.raw.len()));
            self.raw.extend_from_slice(now);
            b = rest;
            if self.raw.len() == self.block {
                self.flush()?;
            }
        }
        Ok(())
    }

    fn flush(&mut self) -> Result<(), String> {
        // Byte 0 of every value, then byte 1 of every value: they compress like columns.
        let values = self.raw.len() / self.width;
        let mut mixed = vec![0; self.raw.len()];
        for (v, value) in self.raw.chunks_exact(self.width).enumerate() {
            for (j, b) in value.iter().enumerate() {
                mixed[j * values + v] = *b;
            }
        }
        let packed = self.zstd.compress(&mixed).map_err(cant)?;
        self.w.write_all(&packed).map_err(cant)?;
        self.at += packed.len() as u64;
        self.lens.push(packed.len() as u64);
        self.raw.clear();
        Ok(())
    }

    /// Ends the part, and adds it to the table.
    fn end(&mut self) -> Result<(), String> {
        if !self.raw.is_empty() {
            self.flush()?;
        }
        let lens = std::mem::take(&mut self.lens);
        for v in [
            self.parts,
            std::mem::take(&mut self.raw_len),
            self.block as u64,
            self.width as u64,
            lens.len() as u64,
        ]
        .into_iter()
        .chain(lens)
        {
            put(&mut self.table, v);
        }
        self.parts += 1;
        Ok(())
    }

    /// Writes the table after the parts: where it starts and how long it is.
    fn finish(mut self) -> Result<(u64, u64), String> {
        let done = self.w.write_all(&self.table).and_then(|()| self.w.flush());
        done.map_err(cant)?;
        Ok((self.at, self.table.len() as u64))
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Index, Reader};
    use super::*;

    const LIST: &str = "\u{feff}Filename,Size,Date Modified,Date Created,Attributes\r\n\
\"D:\\Photos\\beach, 2024.JPG\",2048,133400000000000000,133300000000000000,32\r\n\
\"D:\\Photos\\\",,133400000000000000,,16\r\n\
\"D:\\Photos\\bad.png\",lots,,,\r\n\
\"D:\\Photos\\old.zip!/in.txt\",3,,,\r\n\
\"D:\\Photos\\old.zip\",9,,,2\r\n\
\"/home/é/.profile\",7,,,\r\n\
\"/home/é\",,,,\r\n\
\"/\",,,,\r\n\
\"D:\\Photos\\old.zip\",10,,,2\r\n";

    fn local() -> Device {
        Device::new(Box::new(ferry_core::local::Local))
    }

    /// Path, name, extension, size, attributes and flags of each entry.
    type Said = (String, String, Option<String>, u64, u32, u8);

    fn said(x: &Index) -> Vec<Said> {
        let r = &mut Reader::new();
        (0..x.count)
            .map(|i| {
                let e = x.get(r, i).unwrap().unwrap();
                let ext = e.ext.checked_sub(1).map(|n| x.exts[n as usize].clone());
                let (path, name) = (x.path(r, &e).unwrap(), x.name(r, i, &e).unwrap());
                (path, name, ext, e.size, e.attrib, e.flags)
            })
            .collect()
    }

    #[test]
    fn a_list_becomes_an_index_beside_it() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("my disks.EFU");
        std::fs::write(&file, LIST).unwrap();
        let path = ferry_core::platform::app_path(&file);
        let make = || {
            let far = std::cell::Cell::new(0.);
            let made = to_fsid(&local(), &path, 1, &AtomicBool::new(false), &|f| {
                assert!(f >= far.get() && f <= 1.);
                far.set(f);
            })
            .unwrap();
            assert_eq!((made.entries, made.skipped), (7, 1));
            basename(&made.path).to_string()
        };
        assert_eq!(make(), "my disks.fsid");
        assert_eq!(make(), "my disks (2).fsid", "never over a file there");
        assert_eq!(std::fs::read(&file).unwrap(), LIST.as_bytes());

        let x = Index::open_in(&dir.path().join("my disks.fsid"), dir.path()).unwrap();
        assert!(!x.is_list());
        assert_eq!(x.live, 7);
        let row = |p: &str, n: &str, x: Option<&str>, size, a, f| -> Said {
            (p.into(), n.into(), x.map(Into::into), size, a, f)
        };
        // What's at the top, then each folder's. The last row of a path is the one kept.
        assert_eq!(
            said(&x),
            [
                row(r"D:\Photos", "Photos", None, 0, attrib::DIRECTORY, DIR),
                row("/home/é", "é", None, 0, attrib::DIRECTORY, DIR),
                row("/", "/", None, 0, 0, 0),
                row(
                    r"D:\Photos\beach, 2024.JPG",
                    "beach, 2024.JPG",
                    Some("jpg"),
                    2048,
                    attrib::ARCHIVE,
                    0
                ),
                row(
                    r"D:\Photos\old.zip",
                    "old.zip",
                    Some("zip"),
                    10,
                    attrib::HIDDEN,
                    HIDDEN
                ),
                row(r"D:\Photos\old.zip!/in.txt", "in.txt", Some("txt"), 3, 0, 0),
                row("/home/é/.profile", ".profile", None, 7, 0, HIDDEN),
            ]
        );
    }

    #[test]
    fn what_isnt_a_list_or_is_stopped_makes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let try_with = |text: &str, stop| {
            let file = dir.path().join("a.efu");
            std::fs::write(&file, text).unwrap();
            let path = ferry_core::platform::app_path(&file);
            to_fsid(&local(), &path, 1, &AtomicBool::new(stop), &|_| {}).map(|m| m.entries)
        };
        assert!(try_with("Name,Size\nx,1\n", false).is_err());
        assert!(try_with(LIST, true).is_err());
        assert!(!dir.path().join("a.fsid").exists());
        // An empty list is an empty index.
        assert_eq!(try_with("Filename\n", false), Ok(0));
        let x = Index::open_in(&dir.path().join("a.fsid"), dir.path()).unwrap();
        assert_eq!(x.live, 0);
    }

    /// Many blocks of each part. With FERRY_KEEP_FSID a path, the index is left there, for fsd's
    /// `a_real_index_saves_as_version_6` to load (FSD_TEST_FSID).
    #[test]
    fn a_long_list_reads_back_the_same() {
        let mut text = String::from(list::HEADER);
        let count: u32 = 20_000;
        let path = |i: u32| format!("/data/f{}/g{}/file {i}.t{}", i % 7, i % 301, i % 5);
        for i in 0..count {
            let e = list::Entry {
                path: path(i),
                size: Some(u64::from(i) << 20),
                mtime: Some(1_700_000_000 + i64::from(i)),
                ctime: None,
                attributes: Some(32),
            };
            list::write_entry(&mut text, &e);
        }
        for i in 0..7 {
            text.push_str(&format!("/data/f{i},,,,16\r\n"));
            for g in 0..301 {
                text.push_str(&format!("/data/f{i}/g{g},,,,16\r\n"));
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let (from, to) = (dir.path().join("a.efu"), dir.path().join("a.fsid"));
        std::fs::write(&from, text).unwrap();
        let (entries, skipped) = convert(&from, &to, &AtomicBool::new(false), &|_| {}).unwrap();
        assert_eq!((entries, skipped), (u64::from(count) + 7 * 302, 0));
        let x = Index::open_in(&to, dir.path()).unwrap();
        let r = &mut Reader::new();
        let mut files = vec![];
        for i in 0..x.count {
            let e = x.get(r, i).unwrap().unwrap();
            assert!(e.parent == NO_PARENT || e.parent < i);
            if e.flags & DIR == 0 {
                files.push((e.size >> 20, e.mtime, x.path(r, &e).unwrap()));
            }
        }
        files.sort();
        assert_eq!(files.len(), count as usize);
        for (i, f) in (0..count).zip(files) {
            assert_eq!(f, (i.into(), 1_700_000_000 + i64::from(i), path(i)));
        }
        if let Some(keep) = std::env::var_os("FERRY_KEEP_FSID") {
            std::fs::copy(&to, keep).unwrap();
        }
    }

    /// How long a real list takes.
    #[test]
    #[ignore = "needs a list: FERRY_TEST_EFU"]
    fn a_real_list_becomes_an_index() {
        let from = std::env::var_os("FERRY_TEST_EFU").expect("FERRY_TEST_EFU=/path/to/list.efu");
        let dir = tempfile::tempdir().unwrap();
        let to = dir.path().join("a.fsid");
        let began = std::time::Instant::now();
        let (n, left_out) =
            convert(Path::new(&from), &to, &AtomicBool::new(false), &|_| {}).unwrap();
        let len = std::fs::metadata(&to).unwrap().len();
        println!(
            "{n} entries ({left_out} left out), {len} bytes in {:?}",
            began.elapsed()
        );
        if let Some(keep) = std::env::var_os("FERRY_KEEP_FSID") {
            std::fs::copy(&to, keep).unwrap();
        }
    }
}
