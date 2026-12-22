//! A prototype of `index.fsid` version 6, which a reader can use where it is,
//! against version 5 (docs/fs/reference/index-fsid-format.md), on the same
//! entries.
//!
//! Version 5 is one zstd frame of postcard: nothing in it can be reached
//! without decompressing all before it, so Ferry unpacks the whole file before
//! its first query. Version 6 splits the body into sections, each cut into
//! blocks compressed on their own, with a table of where each block starts:
//!
//! ```text
//! header   64 B   FSID, 6, section count, where the section table is
//! blocks          every section's compressed blocks
//! table           per section: id, raw length, block length, record width,
//!                 shuffled?, then each block's offset (and one past the end)
//! ```
//!
//! Sections: path tails (the arena), entries of a fixed width (so entry i is
//! at i * width, in block i * width / block), and the small tables (exts,
//! extra, meta, crawl generation) as version 5 writes them. An entry carries
//! its first child and next sibling as fsd links them in memory, so a reader
//! lists a folder without an index of its own. With "shuffled", a block of
//! entries is stored byte-transposed (byte k of every entry together), which
//! compresses like columns while a block still holds whole entries.
//!
//! The entries are an index fsd wrote, copied under new roots until there are
//! N (paths as real as the file's), or synthetic folders of 40 files:
//!
//! ```sh
//! cargo bench -p fs-daemon --bench fsid_v6 --no-run
//! <binary> <index.fsid | synth> [entries, 2000000] [scratch dir]
//! ```

use std::collections::HashMap;
use std::fs::File;
use std::io::{self, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use rayon::prelude::*;

const NO_PARENT: u32 = u32::MAX;
const NONE: u32 = u32::MAX;
const DIR: u8 = 1;
const WIDTH: usize = 72;
const RUNS: usize = 3;

#[derive(Clone, Copy, Default, Debug, PartialEq)]
struct Entry {
    tail_off: u64,
    size: u64,
    mtime: i64,
    ctime: i64,
    tail_len: u32,
    parent: u32,
    name_off: u32,
    archive_len: u32,
    ext: u32,
    attrib: u32,
    generation: u32,
    flags: u8,
}

/// An index in memory, as fsd holds it.
struct Index {
    arena: Vec<u8>,
    entries: Vec<Entry>,
    /// The postcard of exts, extra, meta and crawl generation, as read.
    rest: Vec<u8>,
}

// ---- postcard ----------------------------------------------------------

fn put(out: &mut Vec<u8>, mut v: u64) {
    while v >= 0x80 {
        out.push(v as u8 | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

fn put_i(out: &mut Vec<u8>, v: i64) {
    put(out, ((v << 1) ^ (v >> 63)) as u64);
}

struct Cur<'a> {
    b: &'a [u8],
    at: usize,
}

impl Cur<'_> {
    fn byte(&mut self) -> io::Result<u8> {
        let v = *self.b.get(self.at).ok_or(io::ErrorKind::UnexpectedEof)?;
        self.at += 1;
        Ok(v)
    }
    fn u(&mut self) -> io::Result<u64> {
        let mut v = 0;
        for i in 0..10 {
            let b = self.byte()?;
            v |= u64::from(b & 0x7f) << (7 * i);
            if b & 0x80 == 0 {
                return Ok(v);
            }
        }
        Err(io::ErrorKind::InvalidData.into())
    }
    fn i(&mut self) -> io::Result<i64> {
        let v = self.u()?;
        Ok((v >> 1) as i64 ^ -((v & 1) as i64))
    }
    fn bytes(&mut self, n: usize) -> io::Result<&[u8]> {
        let s = self
            .b
            .get(self.at..self.at + n)
            .ok_or(io::ErrorKind::UnexpectedEof)?;
        self.at += n;
        Ok(s)
    }
}

fn encode_entry(out: &mut Vec<u8>, e: &Entry) {
    put(out, e.tail_off);
    for v in [e.tail_len, e.parent, e.name_off, e.archive_len, e.ext] {
        put(out, v.into());
    }
    put(out, e.size);
    for v in [e.mtime, e.ctime, 0] {
        put_i(out, v);
    }
    put(out, e.attrib.into());
    out.push(e.flags);
    put(out, e.generation.into());
}

fn decode_entry(c: &mut Cur) -> io::Result<Entry> {
    let tail_off = c.u()?;
    let tail_len = c.u()? as u32;
    let parent = c.u()? as u32;
    let name_off = c.u()? as u32;
    let archive_len = c.u()? as u32;
    let ext = c.u()? as u32;
    let size = c.u()?;
    let mtime = c.i()?;
    let ctime = c.i()?;
    c.i()?;
    Ok(Entry {
        tail_off,
        size,
        mtime,
        ctime,
        tail_len,
        parent,
        name_off,
        archive_len,
        ext,
        attrib: c.u()? as u32,
        flags: c.byte()?,
        generation: c.u()? as u32,
    })
}

fn decode_body(raw: &[u8]) -> io::Result<Index> {
    let mut c = Cur { b: raw, at: 0 };
    let n = c.u()? as usize;
    let arena = c.bytes(n)?.to_vec();
    let count = c.u()? as usize;
    let mut entries = Vec::with_capacity(count);
    for _ in 0..count {
        entries.push(decode_entry(&mut c)?);
    }
    Ok(Index {
        arena,
        entries,
        rest: raw[c.at..].to_vec(),
    })
}

// ---- version 5 ---------------------------------------------------------

fn v5_body(x: &Index) -> Vec<u8> {
    let mut b = Vec::with_capacity(x.arena.len() + x.entries.len() * 40 + x.rest.len());
    put(&mut b, x.arena.len() as u64);
    b.extend(&x.arena);
    put(&mut b, x.entries.len() as u64);
    for e in &x.entries {
        encode_entry(&mut b, e);
    }
    b.extend(&x.rest);
    b
}

/// As fsd saves: level 1, two workers.
fn v5_write(x: &Index, to: &Path) -> io::Result<u64> {
    let body = v5_body(x);
    let mut w = BufWriter::new(File::create(to)?);
    w.write_all(b"FSID")?;
    w.write_all(&5u16.to_le_bytes())?;
    w.write_all(&0u64.to_le_bytes())?;
    w.write_all(&(body.len() as u64).to_le_bytes())?;
    let mut z = zstd::Encoder::new(Vec::new(), 1)?;
    let _ = z.multithread(2);
    z.write_all(&body)?;
    let data = z.finish()?;
    w.write_all(&(data.len() as u64).to_le_bytes())?;
    w.write_all(&data)?;
    w.flush()?;
    Ok(30 + data.len() as u64)
}

fn v5_read(from: &Path) -> io::Result<Index> {
    let mut f = File::open(from)?;
    let mut head = [0; 30];
    f.read_exact(&mut head)?;
    if &head[..4] != b"FSID" || u16::from_le_bytes([head[4], head[5]]) != 5 {
        return Err(io::Error::other("not an index.fsid of version 5"));
    }
    let raw_len = u64::from_le_bytes(head[14..22].try_into().map_err(io::Error::other)?);
    let mut raw = Vec::with_capacity(raw_len as usize);
    zstd::Decoder::new(f)?.read_to_end(&mut raw)?;
    decode_body(&raw)
}

// ---- version 6 ---------------------------------------------------------

#[derive(Clone, Copy, Debug)]
struct Layout {
    block: usize,
    level: i32,
    shuffled: bool,
}

/// Fixed-width entries, with the links a reader walks folders by.
fn records(x: &Index) -> Vec<u8> {
    let n = x.entries.len();
    let (mut first, mut next) = (vec![NONE; n], vec![NONE; n]);
    // Backwards, so each folder's list comes out in entry order.
    for i in (0..n).rev() {
        let p = x.entries[i].parent;
        if p != NO_PARENT {
            next[i] = std::mem::replace(&mut first[p as usize], i as u32);
        }
    }
    let mut out = vec![0; n * WIDTH];
    for (i, (e, r)) in x
        .entries
        .iter()
        .zip(out.as_chunks_mut::<WIDTH>().0)
        .enumerate()
    {
        r[0..8].copy_from_slice(&e.tail_off.to_le_bytes());
        r[8..16].copy_from_slice(&e.size.to_le_bytes());
        r[16..24].copy_from_slice(&e.mtime.to_le_bytes());
        r[24..32].copy_from_slice(&e.ctime.to_le_bytes());
        let narrow = [
            e.tail_len,
            e.parent,
            e.name_off,
            e.archive_len,
            e.ext,
            e.attrib,
            e.generation,
            first[i],
            next[i],
        ];
        for (k, v) in narrow.iter().enumerate() {
            r[32 + 4 * k..36 + 4 * k].copy_from_slice(&v.to_le_bytes());
        }
        r[68] = e.flags;
    }
    out
}

fn record(r: &[u8]) -> (Entry, u32, u32) {
    let w = |k: usize| u64::from_le_bytes(r[k * 8..k * 8 + 8].try_into().unwrap_or_default());
    let n = |k: usize| u32::from_le_bytes(r[32 + k * 4..36 + k * 4].try_into().unwrap_or_default());
    (
        Entry {
            tail_off: w(0),
            size: w(1),
            mtime: w(2) as i64,
            ctime: w(3) as i64,
            tail_len: n(0),
            parent: n(1),
            name_off: n(2),
            archive_len: n(3),
            ext: n(4),
            attrib: n(5),
            generation: n(6),
            flags: r[68],
        },
        n(7),
        n(8),
    )
}

fn shuffle(b: &[u8], width: usize) -> Vec<u8> {
    let k = b.len() / width;
    let mut out = vec![0; b.len()];
    for r in 0..k {
        for j in 0..width {
            out[j * k + r] = b[r * width + j];
        }
    }
    out
}

fn unshuffle(b: &[u8], width: usize) -> Vec<u8> {
    let k = b.len() / width;
    let mut out = vec![0; b.len()];
    for j in 0..width {
        for r in 0..k {
            out[r * width + j] = b[j * k + r];
        }
    }
    out
}

struct Section {
    raw_len: u64,
    block: u64,
    width: u32,
    shuffled: bool,
    /// Where each block starts in the file, and one past the last.
    offsets: Vec<u64>,
}

/// Writes the three sections' blocks, compressing them in parallel, and the
/// table; returns the file's size.
fn v6_write(x: &Index, l: Layout, to: &Path) -> io::Result<u64> {
    let recs = records(x);
    // A block of entries holds whole ones.
    let entry_block = l.block / WIDTH * WIDTH;
    let parts: [(&[u8], usize, usize, bool); 3] = [
        (&x.arena, l.block, 0, false),
        (&recs, entry_block, WIDTH, l.shuffled),
        (&x.rest, x.rest.len().max(1), 0, false),
    ];
    let mut w = BufWriter::with_capacity(1 << 20, File::create(to)?);
    w.write_all(&[0; 64])?;
    let mut at = 64u64;
    let mut sections = vec![];
    for (bytes, block, width, shuffled) in parts {
        let packed: Vec<io::Result<Vec<u8>>> = bytes
            .par_chunks(block)
            .map(|b| {
                if shuffled {
                    zstd::bulk::compress(&shuffle(b, width), l.level)
                } else {
                    zstd::bulk::compress(b, l.level)
                }
            })
            .collect();
        let mut offsets = vec![at];
        for p in packed {
            let p = p?;
            w.write_all(&p)?;
            at += p.len() as u64;
            offsets.push(at);
        }
        sections.push(Section {
            raw_len: bytes.len() as u64,
            block: block as u64,
            width: width as u32,
            shuffled,
            offsets,
        });
    }
    let table_at = at;
    let mut t = vec![];
    for (id, s) in sections.iter().enumerate() {
        put(&mut t, id as u64);
        put(&mut t, s.raw_len);
        put(&mut t, s.block);
        put(&mut t, s.width.into());
        t.push(s.shuffled as u8);
        put(&mut t, s.offsets.len() as u64);
        // Each block's compressed length: the offsets follow from them.
        put(&mut t, s.offsets[0]);
        for p in s.offsets.windows(2) {
            put(&mut t, p[1] - p[0]);
        }
    }
    w.write_all(&t)?;
    let mut f = w.into_inner().map_err(|e| e.into_error())?;
    let mut head = [0u8; 64];
    head[..4].copy_from_slice(b"FSID");
    head[4..6].copy_from_slice(&6u16.to_le_bytes());
    head[6..10].copy_from_slice(&(sections.len() as u32).to_le_bytes());
    head[10..18].copy_from_slice(&table_at.to_le_bytes());
    head[18..26].copy_from_slice(&(x.entries.len() as u64).to_le_bytes());
    use std::io::Seek;
    f.seek(io::SeekFrom::Start(0))?;
    f.write_all(&head)?;
    Ok(table_at + t.len() as u64)
}

#[cfg(unix)]
fn read_at(f: &File, buf: &mut [u8], at: u64) -> io::Result<()> {
    std::os::unix::fs::FileExt::read_exact_at(f, buf, at)
}

#[cfg(windows)]
fn read_at(f: &File, mut buf: &mut [u8], mut at: u64) -> io::Result<()> {
    while !buf.is_empty() {
        let n = std::os::windows::fs::FileExt::seek_read(f, buf, at)?;
        if n == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        buf = &mut buf[n..];
        at += n as u64;
    }
    Ok(())
}

/// A version 6 file in use: only its table is read when it opens.
struct V6 {
    file: File,
    sections: Vec<Section>,
    /// Blocks decompressed last, by section and number; at most `room`.
    cache: HashMap<(usize, u64), Vec<u8>>,
    room: usize,
    /// How many blocks were decompressed.
    unpacked: u64,
    folders: HashMap<u32, String>,
}

impl V6 {
    fn open(path: &Path, room: usize) -> io::Result<V6> {
        let file = File::open(path)?;
        let mut head = [0; 64];
        read_at(&file, &mut head, 0)?;
        if &head[..4] != b"FSID" || u16::from_le_bytes([head[4], head[5]]) != 6 {
            return Err(io::Error::other("not version 6"));
        }
        let n = u32::from_le_bytes(head[6..10].try_into().map_err(io::Error::other)?);
        let table_at = u64::from_le_bytes(head[10..18].try_into().map_err(io::Error::other)?);
        let len = file.metadata()?.len();
        let mut t = vec![0; (len - table_at) as usize];
        read_at(&file, &mut t, table_at)?;
        let mut c = Cur { b: &t, at: 0 };
        let mut sections = vec![];
        for _ in 0..n {
            c.u()?;
            let raw_len = c.u()?;
            let block = c.u()?;
            let width = c.u()? as u32;
            let shuffled = c.byte()? == 1;
            let k = c.u()? as usize;
            let mut offsets = Vec::with_capacity(k);
            let mut at = c.u()?;
            offsets.push(at);
            for _ in 1..k {
                at += c.u()?;
                offsets.push(at);
            }
            sections.push(Section {
                raw_len,
                block,
                width,
                shuffled,
                offsets,
            });
        }
        Ok(V6 {
            file,
            sections,
            cache: HashMap::new(),
            room,
            unpacked: 0,
            folders: HashMap::new(),
        })
    }

    fn unpack(file: &File, s: &Section, b: u64) -> io::Result<Vec<u8>> {
        let (from, to) = (s.offsets[b as usize], s.offsets[b as usize + 1]);
        let mut packed = vec![0; (to - from) as usize];
        read_at(file, &mut packed, from)?;
        let raw = s.block.min(s.raw_len - b * s.block) as usize;
        let out = zstd::bulk::decompress(&packed, raw)?;
        Ok(if s.shuffled {
            unshuffle(&out, s.width as usize)
        } else {
            out
        })
    }

    fn block(&mut self, sec: usize, b: u64) -> io::Result<&[u8]> {
        if !self.cache.contains_key(&(sec, b)) {
            if self.cache.len() >= self.room {
                // Simplest eviction: a query's working set is far smaller.
                self.cache.clear();
            }
            let v = V6::unpack(&self.file, &self.sections[sec], b)?;
            self.unpacked += 1;
            self.cache.insert((sec, b), v);
        }
        Ok(&self.cache[&(sec, b)])
    }

    fn bytes(&mut self, sec: usize, mut at: u64, len: usize) -> io::Result<Vec<u8>> {
        let block = self.sections[sec].block;
        let mut out = Vec::with_capacity(len);
        while out.len() < len {
            let b = self.block(sec, at / block)?;
            let from = (at % block) as usize;
            let n = (len - out.len()).min(b.len() - from);
            out.extend_from_slice(&b[from..from + n]);
            at += n as u64;
        }
        Ok(out)
    }

    fn entry(&mut self, i: u32) -> io::Result<(Entry, u32, u32)> {
        let at = u64::from(i) * WIDTH as u64;
        let r = self.bytes(1, at, WIDTH)?;
        Ok(record(&r))
    }

    fn tail(&mut self, e: &Entry) -> io::Result<String> {
        let b = self.bytes(0, e.tail_off, e.tail_len as usize)?;
        String::from_utf8(b).map_err(io::Error::other)
    }

    /// As Ferry builds a path: up to a folder already known.
    fn path(&mut self, i: u32) -> io::Result<String> {
        let (e, _, _) = self.entry(i)?;
        let tail = self.tail(&e)?;
        if e.parent == NO_PARENT {
            return Ok(tail);
        }
        if let Some(up) = self.folders.get(&e.parent) {
            return Ok(format!("{up}{tail}"));
        }
        let (mut tails, mut at) = (vec![], e.parent);
        let mut path = String::new();
        while at != NO_PARENT {
            if let Some(up) = self.folders.get(&at) {
                path.push_str(up);
                break;
            }
            let (p, _, _) = self.entry(at)?;
            tails.push(self.tail(&p)?);
            at = p.parent;
        }
        path.extend(tails.into_iter().rev());
        if self.folders.len() > 4096 {
            self.folders.clear();
        }
        let whole = format!("{path}{tail}");
        self.folders.insert(e.parent, path);
        Ok(whole)
    }

    /// The paths of what's directly in folder `i`.
    fn list(&mut self, i: u32) -> io::Result<Vec<String>> {
        let (_, mut child, _) = self.entry(i)?;
        let mut out = vec![];
        while child != NONE {
            let (_, _, next) = self.entry(child)?;
            out.push(self.path(child)?);
            child = next;
        }
        Ok(out)
    }

    /// Everything, as fsd loads it: every block, in parallel.
    fn load(&self) -> io::Result<Index> {
        let whole = |sec: usize| -> io::Result<Vec<u8>> {
            let s = &self.sections[sec];
            let n = s.offsets.len() as u64 - 1;
            let parts: Vec<io::Result<Vec<u8>>> = (0..n)
                .into_par_iter()
                .map(|b| V6::unpack(&self.file, s, b))
                .collect();
            let mut out = Vec::with_capacity(s.raw_len as usize);
            for p in parts {
                out.extend(p?);
            }
            Ok(out)
        };
        let arena = whole(0)?;
        let recs = whole(1)?;
        let entries = recs.par_chunks_exact(WIDTH).map(|r| record(r).0).collect();
        Ok(Index {
            arena,
            entries,
            rest: whole(2)?,
        })
    }
}

// ---- entries -----------------------------------------------------------

/// The file's entries, copied under new roots until there are `n`.
fn grow(mut x: Index, n: usize) -> Index {
    let (base, arena) = (x.entries.clone(), x.arena.clone());
    let mut copy = 1;
    while x.entries.len() < n {
        copy += 1;
        let shift = x.entries.len() as u32;
        for e in &base {
            if x.entries.len() == n {
                break;
            }
            let mut tail =
                arena[e.tail_off as usize..(e.tail_off + u64::from(e.tail_len)) as usize].to_vec();
            let mut f = *e;
            if e.parent == NO_PARENT {
                let mut t = format!("/copy{copy}").into_bytes();
                f.name_off += t.len() as u32;
                if f.archive_len > 0 {
                    f.archive_len += t.len() as u32;
                }
                t.extend(tail);
                tail = t;
            } else {
                f.parent += shift;
            }
            f.tail_off = x.arena.len() as u64;
            f.tail_len = tail.len() as u32;
            x.arena.extend(tail);
            x.entries.push(f);
        }
    }
    x.entries.truncate(n);
    x
}

fn synth(n: usize) -> Index {
    const WORDS: &[&str] = &[
        "report", "Invoice", "photo", "main", "config", "README", "notes", "build", "Index",
        "module", "test", "backup", "data", "Draft", "image", "script", "summary", "client",
    ];
    let mut x = Index {
        arena: b"/bench".to_vec(),
        entries: vec![Entry {
            tail_len: 6,
            parent: NO_PARENT,
            name_off: 1,
            flags: DIR,
            ..Entry::default()
        }],
        rest: vec![0, 0, 0, 0],
    };
    let mut folder = 0u32;
    while x.entries.len() < n {
        let dir = x.entries.len() as u32;
        let name = format!("/{}{}", WORDS[dir as usize % WORDS.len()], dir);
        x.entries.push(Entry {
            tail_off: x.arena.len() as u64,
            tail_len: name.len() as u32,
            parent: folder,
            name_off: 1,
            flags: DIR,
            mtime: 1_700_000_000 + i64::from(dir),
            ..Entry::default()
        });
        x.arena.extend(name.as_bytes());
        for f in 0..40.min(n - x.entries.len()) {
            let name = format!("/{} {f}.txt", WORDS[(dir as usize + f) % WORDS.len()]);
            x.entries.push(Entry {
                tail_off: x.arena.len() as u64,
                tail_len: name.len() as u32,
                parent: dir,
                name_off: 1,
                ext: 1,
                size: (u64::from(dir) * 7919 + f as u64) % 10_000_000,
                mtime: 1_700_000_000 + i64::from(dir) * 13 + f as i64,
                ..Entry::default()
            });
            x.arena.extend(name.as_bytes());
        }
        // Folders nest a few deep, then go back up.
        folder = if dir.is_multiple_of(5) { 0 } else { dir };
    }
    x.entries.truncate(n);
    x
}

// ---- measuring ---------------------------------------------------------

fn best<T>(f: impl Fn() -> io::Result<T>) -> io::Result<(Duration, T)> {
    let mut out = None;
    let mut least = Duration::MAX;
    for _ in 0..RUNS {
        let t = Instant::now();
        let v = f()?;
        least = least.min(t.elapsed());
        out = Some(v);
    }
    Ok((least, out.ok_or(io::Error::other("no run"))?))
}

fn mb(n: u64) -> String {
    format!("{:.1} MB", n as f64 / 1e6)
}

/// Picks the same pseudo-random numbers each run.
fn picks(n: u32, k: usize, seed: u64) -> Vec<u32> {
    let mut s = seed;
    (0..k)
        .map(|_| {
            s ^= s << 13;
            s ^= s >> 7;
            s ^= s << 17;
            (s % u64::from(n)) as u32
        })
        .collect()
}

fn main() -> io::Result<()> {
    let args: Vec<String> = std::env::args()
        .skip(1)
        .filter(|a| a != "--bench")
        .collect();
    let from = args.first().map(String::as_str).unwrap_or("synth");
    let n: usize = args
        .get(1)
        .and_then(|a| a.parse().ok())
        .unwrap_or(2_000_000);
    let dir = args
        .get(2)
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join("fsid_v6"));
    std::fs::create_dir_all(&dir)?;

    let x = if from == "synth" {
        synth(n)
    } else {
        let t = Instant::now();
        let x = v5_read(Path::new(from))?;
        println!(
            "read {} entries from {from} in {:?}",
            x.entries.len(),
            t.elapsed()
        );
        grow(x, n)
    };
    let dirs = x.entries.iter().filter(|e| e.flags & DIR != 0).count();
    println!(
        "{} entries ({dirs} folders), paths' tails {}, {} B of tail an entry",
        x.entries.len(),
        mb(x.arena.len() as u64),
        x.arena.len() / x.entries.len().max(1)
    );

    let v5 = dir.join("v5.fsid");
    let (t, len) = best(|| v5_write(&x, &v5))?;
    println!("\nversion 5: {} written in {t:?}", mb(len));
    let (t, y) = best(|| v5_read(&v5))?;
    assert_eq!(y.entries, x.entries);
    println!("  read whole (decompress and decode, one frame): {t:?}");

    let n = x.entries.len() as u32;
    let lookups = picks(n, 10_000, 0x9e37_79b9_7f4a_7c15);
    let folders: Vec<u32> = picks(n, 200_000, 7)
        .into_iter()
        .filter(|&i| x.entries[i as usize].flags & DIR != 0)
        .take(1000)
        .collect();

    println!(
        "\n{:<28} {:>9} {:>8} {:>8} {:>9} {:>11} {:>11} {:>9} {:>9}",
        "version 6", "size", "vs 5", "write", "open", "path (10k)", "list (1k)", "scan", "load all"
    );
    for l in [
        Layout {
            block: 16 << 10,
            level: 3,
            shuffled: true,
        },
        Layout {
            block: 32 << 10,
            level: 3,
            shuffled: true,
        },
        Layout {
            block: 64 << 10,
            level: 1,
            shuffled: false,
        },
        Layout {
            block: 64 << 10,
            level: 3,
            shuffled: true,
        },
        Layout {
            block: 256 << 10,
            level: 1,
            shuffled: false,
        },
        Layout {
            block: 256 << 10,
            level: 3,
            shuffled: true,
        },
    ] {
        let p = dir.join("v6.fsid");
        let (tw, size) = best(|| v6_write(&x, l, &p))?;
        let (to, _) = best(|| V6::open(&p, 64))?;
        // Random entries' paths, each query with its own reader, as Ferry's.
        let mut r = V6::open(&p, 64)?;
        let t = Instant::now();
        for &i in &lookups {
            r.path(i)?;
        }
        let tp = t.elapsed();
        let per_path = r.unpacked as f64 / lookups.len() as f64;
        let mut r = V6::open(&p, 64)?;
        let t = Instant::now();
        let mut listed = 0;
        for &f in &folders {
            listed += r.list(f)?.len();
        }
        let tl = t.elapsed();
        let list_blocks = r.unpacked;
        // Every entry in order with its path, as a query that reads them all.
        let mut r = V6::open(&p, 64)?;
        let t = Instant::now();
        for i in 0..n {
            r.path(i)?;
        }
        let ts = t.elapsed();
        let r = V6::open(&p, 64)?;
        let (ta, y) = best(|| r.load())?;
        assert_eq!(y.entries, x.entries);
        assert_eq!(y.arena, x.arena);
        println!(
            "{:<28} {:>9} {:>7.0}% {:>8} {:>9} {:>11} {:>11} {:>9} {:>9}",
            format!(
                "{} KB, zstd {}{}",
                l.block >> 10,
                l.level,
                if l.shuffled { ", shuffled" } else { "" }
            ),
            mb(size),
            size as f64 / len as f64 * 100.0,
            format!("{:.0?}", tw),
            format!("{:.1?}", to),
            format!("{:.0?}", tp),
            format!("{:.0?}", tl),
            format!("{:.0?}", ts),
            format!("{:.0?}", ta),
        );
        println!(
            "{:<28} {per_path:.2} blocks a path; {listed} entries listed; {} blocks unpacked for the lists",
            "", list_blocks
        );
    }
    let _ = std::fs::remove_file(dir.join("v6.fsid"));
    let _ = std::fs::remove_file(&v5);
    Ok(())
}
