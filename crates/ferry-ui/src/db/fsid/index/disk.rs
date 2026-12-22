//! The index's parts, read a range at a time: the path tails, then a record of one size for each
//! entry, so entry `i` is at a known place, then each entry's first child. Children are linked as
//! fsd links them in memory (`memory_store/state.rs`): a folder names its first, and each names
//! the next.
//!
//! Version 6 of `index.fsid` holds these parts itself, in blocks compressed on their own, and is
//! read where it is. Version 5 is one compressed stream, of which nothing can be read without all
//! before it: it's unpacked once, as it's read, into a file that goes away with the session.

use super::{Entry, NO_PARENT};
use std::collections::HashMap;
use std::fs::File;
use std::io;

const RECORD: usize = 72;
pub const RECORD_BYTES: u64 = RECORD as u64;
/// The end of a list of children.
const NONE: u32 = u32::MAX;

#[cfg(unix)]
fn read_at(f: &File, buf: &mut [u8], at: u64) -> io::Result<usize> {
    std::os::unix::fs::FileExt::read_at(f, buf, at)
}

#[cfg(windows)]
fn read_at(f: &File, buf: &mut [u8], at: u64) -> io::Result<usize> {
    std::os::windows::fs::FileExt::seek_read(f, buf, at)
}

#[cfg(unix)]
fn write_at(f: &File, buf: &[u8], at: u64) -> io::Result<()> {
    std::os::unix::fs::FileExt::write_all_at(f, buf, at)
}

#[cfg(windows)]
fn write_at(f: &File, mut buf: &[u8], mut at: u64) -> io::Result<()> {
    while !buf.is_empty() {
        let n = std::os::windows::fs::FileExt::seek_write(f, buf, at)?;
        if n == 0 {
            return Err(io::ErrorKind::WriteZero.into());
        }
        buf = &buf[n..];
        at += n as u64;
    }
    Ok(())
}

fn cant(e: io::Error) -> String {
    format!("Can't use the unpacked copy of the index in the temporary folder: {e}")
}

/// A file with no name, gone when it's closed or the driver dies.
fn scratch() -> io::Result<File> {
    // Often in memory on Linux, where /tmp is: /var/tmp isn't.
    #[cfg(target_os = "linux")]
    if let Ok(f) = tempfile::tempfile_in("/var/tmp") {
        return Ok(f);
    }
    tempfile::tempfile()
}

/// Writes in order from a place in the file.
struct Out {
    at: u64,
    buf: Vec<u8>,
}

impl Out {
    fn new(at: u64) -> Out {
        Out {
            at,
            buf: Vec::with_capacity(1 << 18),
        }
    }

    fn write(&mut self, f: &File, b: &[u8]) -> Result<(), String> {
        if self.buf.len() + b.len() > 1 << 18 {
            self.flush(f)?;
        }
        self.buf.extend_from_slice(b);
        Ok(())
    }

    fn flush(&mut self, f: &File) -> Result<(), String> {
        write_at(f, &self.buf, self.at).map_err(cant)?;
        self.at += self.buf.len() as u64;
        self.buf.clear();
        Ok(())
    }
}

pub struct Disk {
    space: Space,
    arena: u64,
    count: u32,
}

enum Space {
    /// One part after the other, as they are.
    Flat(File),
    /// A version 6 file: the tails', records' and firsts' blocks.
    Packed(File, [Part; 3]),
}

/// One part of a version 6 file.
pub struct Part {
    pub raw_len: u64,
    pub block: u64,
    /// Bytes of a block stored together, byte k of every value then byte k + 1; 1 for as they are.
    pub width: usize,
    /// Where each block starts, and one past the last.
    pub offsets: Vec<u64>,
}

#[derive(Clone, Copy)]
enum Region {
    Tails = 0,
    Records = 1,
    Firsts = 2,
}

/// Reads up to `BLOCK` bytes of a plain file from `at` into `to`; fewer at its end.
fn read_flat(f: &File, at: u64, to: &mut Vec<u8>) -> Result<(), String> {
    to.resize(BLOCK, 0);
    let mut got = 0;
    while got < BLOCK {
        match read_at(f, &mut to[got..], at + got as u64) {
            Ok(0) => break,
            Ok(n) => got += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(cant(e)),
        }
    }
    to.truncate(got);
    Ok(())
}

fn damaged(why: &str) -> String {
    super::damaged(why)
}

fn unshuffle(b: Vec<u8>, width: usize) -> Vec<u8> {
    if width <= 1 {
        return b;
    }
    let k = b.len() / width;
    let mut out = vec![0; b.len()];
    for (r, v) in out.chunks_exact_mut(width).enumerate() {
        for (j, x) in v.iter_mut().enumerate() {
            *x = b[j * k + r];
        }
    }
    out
}

/// A `Disk` being written: all the tails first, then the entries.
pub struct Build {
    file: File,
    out: Out,
    arena: u64,
    /// Each entry's first child, and after them the first entry with no parent.
    first: Vec<u32>,
    count: u32,
    cache: Cache,
}

impl Build {
    pub fn new() -> Result<Build, String> {
        Ok(Build {
            file: scratch().map_err(cant)?,
            out: Out::new(0),
            arena: 0,
            first: vec![],
            count: 0,
            cache: Cache::new(),
        })
    }

    pub fn tails(&mut self, b: &[u8]) -> Result<(), String> {
        self.arena += b.len() as u64;
        self.out.write(&self.file, b)
    }

    /// `count` entries come next.
    pub fn entries(&mut self, count: u32) -> Result<(), String> {
        self.out.flush(&self.file)?;
        self.count = count;
        self.first = vec![NONE; count as usize + 1];
        Ok(())
    }

    /// The text of entry `e`'s tail; None when it isn't in the tails, or isn't text.
    pub fn tail(&mut self, e: &Entry) -> Result<Option<String>, String> {
        let end = e.tail_off.checked_add(u64::from(e.tail_len));
        if end.is_none_or(|end| end > self.arena) {
            return Ok(None);
        }
        let mut b = vec![0; e.tail_len as usize];
        let f = &self.file;
        let load = |n: u64, to: &mut Vec<u8>| read_flat(f, n * BLOCK as u64, to);
        self.cache.read(BLOCK as u64, load, &mut b, e.tail_off)?;
        Ok(String::from_utf8(b).ok())
    }

    /// Adds entry `i`, after those before it; its parent, checked, is one of them.
    pub fn entry(&mut self, i: u32, e: &Entry) -> Result<(), String> {
        let up = match e.parent {
            NO_PARENT => self.count,
            p => p,
        };
        let next = std::mem::replace(&mut self.first[up as usize], i);
        self.out.write(&self.file, &pack(e, next))
    }

    pub fn finish(mut self) -> Result<Disk, String> {
        for i in &self.first {
            self.out.write(&self.file, &i.to_le_bytes())?;
        }
        self.out.flush(&self.file)?;
        Ok(Disk {
            space: Space::Flat(self.file),
            arena: self.arena,
            count: self.count,
        })
    }
}

impl Disk {
    /// A copy written before by `copy_to`, of which `count` entries and the tails are `arena`
    /// long; `kept::read` checked that its parts end where the file says.
    pub fn kept(file: File, arena: u64, count: u32) -> Disk {
        Disk {
            space: Space::Flat(file),
            arena,
            count,
        }
    }

    /// A version 6 file with `count` entries, read where it is; `parts` are its tails', records'
    /// and firsts', whose lengths and blocks the caller checked against each other.
    pub fn packed(file: File, count: u32, parts: [Part; 3]) -> Result<Disk, String> {
        let [tails, records, firsts] = &parts;
        if records.raw_len != u64::from(count) * RECORD_BYTES
            || firsts.raw_len != (u64::from(count) + 1) * 4
            || records.block % RECORD_BYTES != 0
        {
            return Err(damaged("its parts don't hold the entries it says"));
        }
        Ok(Disk {
            arena: tails.raw_len,
            space: Space::Packed(file, parts),
            count,
        })
    }

    fn block(&self, r: Region) -> u64 {
        match &self.space {
            Space::Flat(_) => BLOCK as u64,
            Space::Packed(_, parts) => parts[r as usize].block,
        }
    }

    /// Block `n` of region `r` into `to`.
    fn load(&self, r: Region, n: u64, to: &mut Vec<u8>) -> Result<(), String> {
        match &self.space {
            Space::Flat(f) => {
                let base = match r {
                    Region::Tails => 0,
                    Region::Records => self.arena,
                    Region::Firsts => self.arena + u64::from(self.count) * RECORD_BYTES,
                };
                read_flat(f, base + n * BLOCK as u64, to)
            }
            Space::Packed(f, parts) => {
                let p = &parts[r as usize];
                let (Some(&from), Some(&end)) =
                    (p.offsets.get(n as usize), p.offsets.get(n as usize + 1))
                else {
                    return Err(damaged("it ends too soon"));
                };
                let mut packed = vec![0; (end - from) as usize];
                let mut got = 0;
                while got < packed.len() {
                    match read_at(f, &mut packed[got..], from + got as u64) {
                        Ok(0) => return Err(damaged("it ends too soon")),
                        Ok(k) => got += k,
                        Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                        Err(e) => return Err(format!("Can't read the index: {e}")),
                    }
                }
                let want = p.block.min(p.raw_len - n * p.block) as usize;
                let out = zstd::bulk::decompress(&packed, want)
                    .map_err(|_| damaged("a block of it doesn't unpack"))?;
                if out.len() != want {
                    return Err(damaged("a block of it is shorter than it says"));
                }
                *to = unshuffle(out, p.width);
                Ok(())
            }
        }
    }

    pub fn arena(&self) -> u64 {
        self.arena
    }

    /// Writes the whole of it to `w`; returns how many bytes. Only an unpacked copy can.
    pub fn copy_to(&self, w: &mut impl io::Write) -> io::Result<u64> {
        let Space::Flat(file) = &self.space else {
            return Err(io::Error::other("a version 6 index is read in place"));
        };
        let len = self.arena + u64::from(self.count) * (RECORD as u64 + 4) + 4;
        let mut buf = vec![0; 1 << 20];
        let mut at = 0;
        while at < len {
            let want = (len - at).min(buf.len() as u64) as usize;
            let n = match read_at(file, &mut buf[..want], at) {
                Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
                Ok(n) => n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            };
            w.write_all(&buf[..n])?;
            at += n as u64;
        }
        Ok(len)
    }
}

fn pack(e: &Entry, next: u32) -> [u8; RECORD] {
    let mut b = [0; RECORD];
    let wide = [e.tail_off, e.size, e.mtime as u64, e.ctime as u64];
    for (to, v) in b.as_chunks_mut::<8>().0.iter_mut().zip(wide) {
        *to = v.to_le_bytes();
    }
    let narrow = [
        e.tail_len,
        e.parent,
        e.name_off,
        e.archive_len,
        e.ext,
        e.attrib,
        e.generation,
        u32::from(e.flags),
        next,
    ];
    for (to, v) in b[32..].as_chunks_mut::<4>().0.iter_mut().zip(narrow) {
        *to = v.to_le_bytes();
    }
    b
}

/// An entry, and the next in its folder.
fn unpack(b: &[u8; RECORD]) -> (Entry, u32) {
    let wide = |i: usize| super::le_u64(&b[i * 8..i * 8 + 8]);
    let narrow = |i: usize| super::le_u64(&b[32 + i * 4..36 + i * 4]) as u32;
    let e = Entry {
        tail_off: wide(0),
        size: wide(1),
        mtime: wide(2) as i64,
        ctime: wide(3) as i64,
        tail_len: narrow(0),
        parent: narrow(1),
        name_off: narrow(2),
        archive_len: narrow(3),
        ext: narrow(4),
        attrib: narrow(5),
        generation: narrow(6),
        flags: narrow(7) as u8,
    };
    (e, narrow(8))
}

const BLOCK: usize = 1 << 15;
const BLOCKS: usize = 32;

/// The blocks read last: 1 MB at most of a plain file, 2 MB of a version 6 file's 64 KB blocks.
struct Cache {
    blocks: Vec<(u64, Vec<u8>)>,
}

impl Cache {
    fn new() -> Cache {
        Cache {
            blocks: vec![(u64::MAX, vec![]); BLOCKS],
        }
    }

    /// Fills `to` from `at`, in blocks of `size` that `load` reads by number.
    fn read(
        &mut self,
        size: u64,
        mut load: impl FnMut(u64, &mut Vec<u8>) -> Result<(), String>,
        mut to: &mut [u8],
        mut at: u64,
    ) -> Result<(), String> {
        while !to.is_empty() {
            let (number, from) = (at / size, (at % size) as usize);
            let slot = &mut self.blocks[number as usize % BLOCKS];
            if slot.0 != number {
                // Not this block until it's read whole.
                slot.0 = u64::MAX;
                load(number, &mut slot.1)?;
                slot.0 = number;
            }
            let have = slot.1.get(from..).unwrap_or_default();
            let n = have.len().min(to.len());
            if n == 0 {
                return Err(damaged("it ends too soon"));
            }
            to[..n].copy_from_slice(&have[..n]);
            to = &mut to[n..];
            at += n as u64;
        }
        Ok(())
    }
}

/// Folders whose paths are kept, and the most bytes of them, before starting again.
const FOLDERS: usize = 4096;
const FOLDER_BYTES: usize = 1 << 20;

/// What reads a `Disk`: each query has its own.
pub struct Reader {
    tails: Cache,
    records: Cache,
    firsts: Cache,
    folders: HashMap<u32, String>,
    folder_bytes: usize,
}

/// What a walk down the folders looks for.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Find {
    /// What's directly in the folder of this path (and perhaps more that starts with it).
    In,
    /// The entry at this path.
    At,
    /// Every path that starts with this; with `nocase`, in any ASCII case.
    Start { nocase: bool },
}

impl Reader {
    pub fn new() -> Reader {
        Reader {
            tails: Cache::new(),
            records: Cache::new(),
            firsts: Cache::new(),
            folders: HashMap::new(),
            folder_bytes: 0,
        }
    }

    fn read(&mut self, d: &Disk, r: Region, to: &mut [u8], at: u64) -> Result<(), String> {
        let cache = match r {
            Region::Tails => &mut self.tails,
            Region::Records => &mut self.records,
            Region::Firsts => &mut self.firsts,
        };
        cache.read(d.block(r), |n, to| d.load(r, n, to), to, at)
    }

    fn record(&mut self, d: &Disk, i: u32) -> Result<(Entry, u32), String> {
        if i >= d.count {
            return Err(damaged("it links to an entry it doesn't have"));
        }
        let mut b = [0; RECORD];
        self.read(d, Region::Records, &mut b, u64::from(i) * RECORD_BYTES)?;
        Ok(unpack(&b))
    }

    pub fn entry(&mut self, d: &Disk, i: u32) -> Result<Entry, String> {
        Ok(self.record(d, i)?.0)
    }

    /// The first child of `i`, or with `d.count` the first entry with no parent.
    fn first(&mut self, d: &Disk, i: u32) -> Result<u32, String> {
        let mut b = [0; 4];
        self.read(d, Region::Firsts, &mut b, u64::from(i) * 4)?;
        Ok(u32::from_le_bytes(b))
    }

    fn tail_bytes(&mut self, d: &Disk, e: &Entry) -> Result<Vec<u8>, String> {
        // A version 6 file isn't checked as a whole before it's read.
        let end = e.tail_off.checked_add(u64::from(e.tail_len));
        if end.is_none_or(|end| end > d.arena) {
            return Err(damaged("an entry's path isn't in it"));
        }
        let mut b = vec![0; e.tail_len as usize];
        self.read(d, Region::Tails, &mut b, e.tail_off)?;
        Ok(b)
    }

    pub fn tail(&mut self, d: &Disk, e: &Entry) -> Result<String, String> {
        // Checked as it was written.
        String::from_utf8(self.tail_bytes(d, e)?).map_err(|e| e.to_string())
    }

    pub fn path(&mut self, d: &Disk, e: &Entry) -> Result<String, String> {
        let tail = self.tail(d, e)?;
        if e.parent == NO_PARENT {
            return Ok(tail);
        }
        if let Some(up) = self.folders.get(&e.parent) {
            return Ok(format!("{up}{tail}"));
        }
        // Up to a folder whose path is kept, or the top. A parent comes before its entry, so
        // this ends.
        let (mut tails, mut at, mut path) = (vec![], e.parent, String::new());
        while at != NO_PARENT {
            if let Some(up) = self.folders.get(&at) {
                path.push_str(up);
                break;
            }
            let p = self.entry(d, at)?;
            tails.push(self.tail(d, &p)?);
            // Each step goes to a lower number, so a damaged file can't make this go round.
            if p.parent != NO_PARENT && p.parent >= at {
                return Err(damaged("an entry comes before the folder it's in"));
            }
            at = p.parent;
        }
        path.extend(tails.into_iter().rev());
        if self.folders.len() >= FOLDERS || self.folder_bytes > FOLDER_BYTES {
            self.folders.clear();
            self.folder_bytes = 0;
        }
        self.folder_bytes += path.len();
        let whole = format!("{path}{tail}");
        self.folders.insert(e.parent, path);
        Ok(whole)
    }

    /// The entries `find` is after, in order, removed ones too: from the top, only into folders
    /// on the way to `path`. None once it has met more than `cap`, when reading every entry in
    /// order is as quick.
    pub fn walk(
        &mut self,
        d: &Disk,
        path: &str,
        find: Find,
        cap: usize,
    ) -> Result<Option<Vec<u32>>, String> {
        let path = path.as_bytes();
        let same = |a: &[u8], b: &[u8]| match find {
            Find::Start { nocase: true } => a.eq_ignore_ascii_case(b),
            _ => a == b,
        };
        let (mut out, mut met) = (vec![], 0);
        // fsd lists a folder's children in entry order; unpacking here lists them newest first.
        let forward = matches!(d.space, Space::Packed(..));
        // Lists of children to look at, with how much of `path` their folder's path is.
        let mut lists = vec![(self.first(d, d.count)?, 0)];
        while let Some((mut i, had)) = lists.pop() {
            while i != NONE {
                met += 1;
                if met > cap {
                    return Ok(None);
                }
                let (e, next) = self.record(d, i)?;
                // Each list goes one way, and down into higher numbers: a damaged file can't loop.
                if next != NONE && (next == i || (next > i) != forward) {
                    return Err(damaged("its folders' lists go round"));
                }
                let rest = &path[had..];
                let len = e.tail_len as usize;
                let tail = if rest.is_empty() {
                    vec![]
                } else {
                    self.tail_bytes(d, &e)?
                };
                let n = rest.len().min(tail.len());
                if same(&tail[..n], &rest[..n]) {
                    let (reached, ends) = (len >= rest.len(), len == rest.len());
                    if match find {
                        Find::At => ends,
                        Find::In | Find::Start { .. } => reached,
                    } {
                        out.push(i);
                    }
                    // Past `path`, only what starts with it is wanted further down.
                    if !reached || ends || matches!(find, Find::Start { .. }) {
                        let down = self.first(d, i)?;
                        if down != NONE && down <= i {
                            return Err(damaged("its folders' lists go round"));
                        }
                        if down != NONE && !(ends && find == Find::At) {
                            lists.push((down, (had + len).min(path.len())));
                        }
                    }
                }
                i = next;
            }
        }
        out.sort_unstable();
        Ok(Some(out))
    }
}
