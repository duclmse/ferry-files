//! The index's parts, read a range at a time: the path tails, then a record of one size for each
//! entry, so entry `i` is at a known place, then each entry's first child. Children are linked as
//! fsd links them in memory (`memory_store/state.rs`): a folder names its first, and each names
//! the next.
//!
//! Version 6 of `index.fsid` holds these parts itself, in blocks compressed on their own, and is
//! read where it is. Version 5 is one compressed stream, of which nothing can be read without all
//! before it: it's unpacked once, as it's read, into a file that goes away with the session.

use super::{Entry, NO_PARENT};
use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap};
use std::fs::File;
use std::io;
use std::sync::Arc;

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
            cache: Cache::new(CHECKED),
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
        self.cache.read(BLOCK as u64, 1, load, &mut b, e.tail_off)?;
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
            || firsts.block % 4 != 0
        {
            return Err(damaged("its parts don't hold the entries it says"));
        }
        Ok(Disk {
            arena: tails.raw_len,
            space: Space::Packed(file, parts),
            count,
        })
    }

    fn block(&self, r: Region) -> (u64, usize) {
        match &self.space {
            Space::Flat(_) => (BLOCK as u64, 1),
            Space::Packed(_, parts) => (parts[r as usize].block, parts[r as usize].width),
        }
    }

    /// Block `n` of region `r` into `to`, as it's stored: still shuffled.
    fn load(&self, r: Region, n: u64, to: &mut Vec<u8>, u: &mut Unpacker) -> Result<(), String> {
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
                let packed = &mut u.packed;
                packed.resize((end - from) as usize, 0);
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
                let z = match &mut u.z {
                    Some(z) => z,
                    none => none.insert(
                        zstd::bulk::Decompressor::new()
                            .map_err(|e| format!("Can't read the index: {e}"))?,
                    ),
                };
                to.clear();
                // Its capacity bounds what a damaged block can unpack to.
                to.reserve_exact(want);
                let out = z
                    .decompress_to_buffer(&packed[..], to)
                    .map_err(|_| damaged("a block of it doesn't unpack"))?;
                if out != want {
                    return Err(damaged("a block of it is shorter than it says"));
                }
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

pub fn pack(e: &Entry, next: u32) -> [u8; RECORD] {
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
/// What a copy being unpacked keeps of its tails, to check entries against.
const CHECKED: usize = 1 << 20;
/// What a query keeps of each part.
const KEPT: usize = 4 << 20;

/// What decompresses a version 6 file's blocks, kept between them: a zstd context costs more to
/// make than a block to unpack.
#[derive(Default)]
struct Unpacker {
    z: Option<zstd::bulk::Decompressor<'static>>,
    packed: Vec<u8>,
}

/// The entries a walk has yet to look at. A version 6 file's lists all lead to higher numbers,
/// so taking the lowest first reads its blocks in one pass, each once, however big the folder;
/// an unpacked copy's lead down as well as up, and are followed a list at a time.
enum Lists {
    Stack(Vec<(u32, usize)>),
    Rising(BinaryHeap<Reverse<(u32, usize)>>),
}

impl Lists {
    fn new(forward: bool) -> Lists {
        match forward {
            true => Lists::Rising(BinaryHeap::new()),
            false => Lists::Stack(vec![]),
        }
    }

    fn push(&mut self, i: u32, had: usize) {
        if i == NONE {
            return;
        }
        match self {
            Lists::Stack(v) => v.push((i, had)),
            Lists::Rising(h) => h.push(Reverse((i, had))),
        }
    }

    fn pop(&mut self) -> Option<(u32, usize)> {
        match self {
            Lists::Stack(v) => v.pop(),
            Lists::Rising(h) => h.pop().map(|Reverse(x)| x),
        }
    }
}

/// The blocks read last, given up in turn once not used since the last turn (the clock
/// algorithm): a walk goes back to its folders' blocks between their children's.
struct Cache {
    slots: Vec<Slot>,
    at: HashMap<u64, usize>,
    hand: usize,
    last: Option<usize>,
    bytes: usize,
}

struct Slot {
    number: u64,
    bytes: Vec<u8>,
    used: bool,
}

impl Cache {
    fn new(bytes: usize) -> Cache {
        Cache {
            slots: vec![],
            at: HashMap::new(),
            hand: 0,
            last: None,
            bytes,
        }
    }

    /// Fills `to` from `at`, in blocks of `size` that `load` reads by number. Values `width`
    /// bytes wide are kept shuffled, as stored, and gathered here: a read wants a value or two
    /// of a block, not all of it.
    fn read(
        &mut self,
        size: u64,
        width: usize,
        mut load: impl FnMut(u64, &mut Vec<u8>) -> Result<(), String>,
        mut to: &mut [u8],
        mut at: u64,
    ) -> Result<(), String> {
        while !to.is_empty() {
            let (number, from) = (at / size, (at % size) as usize);
            let most = (self.bytes / size as usize).max(4);
            let s = self.slot(number, most, &mut load)?;
            let have = &self.slots[s].bytes;
            let n = have.len().saturating_sub(from).min(to.len());
            if n == 0 {
                return Err(damaged("it ends too soon"));
            }
            if width <= 1 {
                to[..n].copy_from_slice(&have[from..from + n]);
            } else if !have.len().is_multiple_of(width) {
                return Err(damaged("a value of it is cut between blocks"));
            } else {
                // Byte j of value v is at j * values + v.
                let values = have.len() / width;
                let (mut k, mut p) = (0, from);
                while k < n {
                    let (v, j) = (p / width, p % width);
                    let take = (width - j).min(n - k);
                    for (x, j) in to[k..k + take].iter_mut().zip(j..) {
                        *x = have[j * values + v];
                    }
                    (k, p) = (k + take, p + take);
                }
            }
            to = &mut to[n..];
            at += n as u64;
        }
        Ok(())
    }

    fn slot(
        &mut self,
        number: u64,
        most: usize,
        load: &mut impl FnMut(u64, &mut Vec<u8>) -> Result<(), String>,
    ) -> Result<usize, String> {
        // A query reads on in the block it read last.
        if let Some(s) = self.last.filter(|&s| self.slots[s].number == number) {
            self.slots[s].used = true;
            return Ok(s);
        }
        if let Some(&s) = self.at.get(&number) {
            self.last = Some(s);
            self.slots[s].used = true;
            return Ok(s);
        }
        let s = if self.slots.len() < most {
            self.slots.push(Slot {
                number: u64::MAX,
                bytes: vec![],
                used: false,
            });
            self.slots.len() - 1
        } else {
            loop {
                let s = self.hand;
                self.hand = (s + 1) % self.slots.len();
                if !std::mem::take(&mut self.slots[s].used) {
                    break s;
                }
            }
        };
        let slot = &mut self.slots[s];
        self.at.remove(&slot.number);
        // Not this block until it's read whole.
        slot.number = u64::MAX;
        load(number, &mut slot.bytes)?;
        (slot.number, slot.used) = (number, true);
        self.at.insert(number, s);
        self.last = Some(s);
        Ok(s)
    }
}

/// Folders whose paths are kept, and the most bytes of them, before starting again.
const FOLDERS: usize = 4096;
const FOLDER_BYTES: usize = 1 << 20;
const ROOT_BYTES: usize = 16 << 20;
/// Marks a walk's entry as a root matched on its own.
const ALONE: usize = usize::MAX;

/// What reads a `Disk`: each query has its own.
pub struct Reader {
    tails: Cache,
    records: Cache,
    firsts: Cache,
    unpacker: Unpacker,
    folders: HashMap<u32, String>,
    folder_bytes: usize,
    roots: Option<Option<Arc<Roots>>>,
}

pub type Roots = Vec<(u32, Box<[u8]>)>;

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
            tails: Cache::new(KEPT),
            records: Cache::new(KEPT),
            firsts: Cache::new(KEPT),
            unpacker: Unpacker::default(),
            folders: HashMap::new(),
            folder_bytes: 0,
            roots: None,
        }
    }

    fn read(&mut self, d: &Disk, r: Region, to: &mut [u8], at: u64) -> Result<(), String> {
        let Reader {
            tails,
            records,
            firsts,
            unpacker,
            ..
        } = self;
        let cache = match r {
            Region::Tails => tails,
            Region::Records => records,
            Region::Firsts => firsts,
        };
        let (size, width) = d.block(r);
        cache.read(size, width, |n, to| d.load(r, n, to, unpacker), to, at)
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

    /// What a walk needs of entry `i`: where its tail is, how long, and the next in its list.
    /// A version 6 file's records are stored a byte of each at a time: these 16 of the 72 bytes
    /// cost a quarter of the record.
    fn link(&mut self, d: &Disk, i: u32) -> Result<(u64, u32, u32), String> {
        if i >= d.count {
            return Err(damaged("it links to an entry it doesn't have"));
        }
        let at = u64::from(i) * RECORD_BYTES;
        let (mut off, mut len, mut next) = ([0; 8], [0; 4], [0; 4]);
        self.read(d, Region::Records, &mut off, at)?;
        self.read(d, Region::Records, &mut len, at + 32)?;
        self.read(d, Region::Records, &mut next, at + 64)?;
        Ok((
            u64::from_le_bytes(off),
            u32::from_le_bytes(len),
            u32::from_le_bytes(next),
        ))
    }

    fn tail_bytes(&mut self, d: &Disk, off: u64, len: u32) -> Result<Vec<u8>, String> {
        // A version 6 file isn't checked as a whole before it's read.
        let end = off.checked_add(u64::from(len));
        if end.is_none_or(|end| end > d.arena) {
            return Err(damaged("an entry's path isn't in it"));
        }
        let mut b = vec![0; len as usize];
        self.read(d, Region::Tails, &mut b, off)?;
        Ok(b)
    }

    pub fn tail(&mut self, d: &Disk, e: &Entry) -> Result<String, String> {
        // Checked as it was written.
        String::from_utf8(self.tail_bytes(d, e.tail_off, e.tail_len)?).map_err(|e| e.to_string())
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

    /// The entries in folder `i`, removed ones too, as the file links them.
    pub fn kids(&mut self, d: &Disk, i: u32) -> Result<Vec<u32>, String> {
        let forward = matches!(d.space, Space::Packed(..));
        let mut at = self.first(d, i)?;
        if at != NONE && at <= i {
            return Err(damaged("its folders' lists go round"));
        }
        let mut out = vec![];
        while at != NONE {
            let (_, _, next) = self.link(d, at)?;
            if next != NONE && (next == at || (next > at) != forward) {
                return Err(damaged("its folders' lists go round"));
            }
            out.push(at);
            at = next;
        }
        Ok(out)
    }

    /// Whether anything is in folder `i`.
    pub fn has_kids(&mut self, d: &Disk, i: u32) -> Result<bool, String> {
        Ok(self.first(d, i)? != NONE)
    }

    /// The entries with no folder, with their tails. Every entry fsd met before its folder keeps
    /// its whole path there, so a crawl leaves tens of thousands, which every walk would
    /// otherwise read again. None when there are too many to keep, or a walk looks at them all
    /// anyway.
    pub fn roots(&mut self, d: &Disk, all: bool) -> Result<Option<Arc<Roots>>, String> {
        if all {
            return Ok(None);
        }
        if self.roots.is_none() {
            self.roots = Some(self.roots_within(d, ROOT_BYTES)?.map(Arc::new));
        }
        Ok(self.roots.clone().flatten())
    }

    /// The entries with no folder, with their tails; None when they take more than `most` bytes.
    pub fn roots_within(&mut self, d: &Disk, most: usize) -> Result<Option<Roots>, String> {
        let (mut roots, mut bytes) = (vec![], 0);
        let mut i = self.first(d, d.count)?;
        let forward = matches!(d.space, Space::Packed(..));
        while i != NONE && bytes <= most {
            let (off, len, next) = self.link(d, i)?;
            if next != NONE && (next == i || (next > i) != forward) {
                return Err(damaged("its folders' lists go round"));
            }
            let tail = self.tail_bytes(d, off, len)?.into_boxed_slice();
            bytes += tail.len() + 24;
            roots.push((i, tail));
            i = next;
        }
        Ok((i == NONE).then_some(roots))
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
        // Entries to look at, each with how much of `path` its folder's path is.
        let mut lists = Lists::new(forward);
        match self.roots(d, path.is_empty())? {
            Some(roots) => {
                met += roots.len();
                for (i, tail) in roots.iter() {
                    let k = path.len().min(tail.len());
                    if same(&tail[..k], &path[..k]) {
                        lists.push(*i, ALONE);
                    }
                }
            }
            None => lists.push(self.first(d, d.count)?, 0),
        }
        while let Some((i, had)) = lists.pop() {
            // A root already matched, its list already looked at.
            let (had, alone) = match had {
                ALONE => (0, true),
                had => (had, false),
            };
            met += 1;
            if met > cap {
                return Ok(None);
            }
            let rest = &path[had..];
            let (len, next, matched) = if rest.is_empty() {
                let (_, len, next) = self.link(d, i)?;
                (len as usize, next, true)
            } else {
                let (off, len, next) = self.link(d, i)?;
                let tail = self.tail_bytes(d, off, len)?;
                let k = rest.len().min(tail.len());
                (tail.len(), next, same(&tail[..k], &rest[..k]))
            };
            // Each list goes one way, and down into higher numbers: a damaged file can't loop.
            if next != NONE && (next == i || (next > i) != forward) {
                return Err(damaged("its folders' lists go round"));
            }
            if matched {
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
                    if !(ends && find == Find::At) {
                        lists.push(down, (had + len).min(path.len()));
                    }
                }
            }
            if !alone {
                lists.push(next, had);
            }
        }
        out.sort_unstable();
        Ok(Some(out))
    }
}
