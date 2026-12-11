//! Zip files: reading one a part at a time (its directory, then only the entries asked for),
//! and writing one whole. Entries are stored or deflated (miniz_oxide); others, and encrypted
//! ones, are refused. EPUB books and Office documents are zips, and fsd's web page reads them
//! over HTTP in ranges: `Pieces` is a file of which only the parts fetched so far are known, and
//! a read past them says which part it needed, for the page to fetch and try again.

use std::collections::HashMap;
use std::fmt;
use std::io::{self, Read, Seek, SeekFrom};

const LOCAL: u32 = 0x0403_4b50;
const CENTRAL: u32 = 0x0201_4b50;
const END: u32 = 0x0605_4b50;
const END64: u32 = 0x0606_4b50;
const LOCATOR64: u32 = 0x0706_4b50;
/// The end record, the longest comment it can have and zip64's locator before it.
const TAIL: u64 = 22 + 65_535 + 20;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// No zip's end record: not a zip, or cut short.
    NotZip,
    /// A record or an entry's data isn't what its directory says.
    Damaged(String),
    /// The entry is encrypted.
    Encrypted,
    /// The entry is packed in a way not read here (not stored or deflated).
    Method(u16),
    /// The entry unpacks to more than was allowed: its size.
    TooBig(u64),
    /// Reading the file failed (or, for `Pieces`, the part needed isn't there yet).
    Io(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::NotZip => write!(f, "not a zip file"),
            Error::Damaged(why) => write!(f, "damaged: {why}"),
            Error::Encrypted => write!(f, "encrypted"),
            Error::Method(m) => write!(f, "packed in a way not read here (method {m})"),
            Error::TooBig(n) => write!(f, "too big ({n} bytes unpacked)"),
            Error::Io(e) => write!(f, "{e}"),
        }
    }
}

impl From<io::Error> for Error {
    fn from(e: io::Error) -> Error {
        Error::Io(e.to_string())
    }
}

fn damaged(why: &str) -> Error {
    Error::Damaged(why.to_string())
}

/// An entry as the zip's directory lists it.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub name: String,
    /// 0 stored, 8 deflated.
    pub method: u16,
    pub flags: u16,
    pub crc: u32,
    /// Its size packed and unpacked.
    pub packed: u64,
    pub size: u64,
    /// Where its local header is.
    pub offset: u64,
    /// When it was changed, in MS-DOS's form.
    pub time: u16,
    pub date: u16,
    /// The name's and extra field's lengths in the directory, to read the local header with the
    /// data in one go.
    name_len: u16,
    extra_len: u16,
}

impl Entry {
    pub fn is_dir(&self) -> bool {
        self.name.ends_with('/')
    }

    pub fn encrypted(&self) -> bool {
        self.flags & 1 != 0
    }
}

/// A zip being read from `src`.
pub struct Zip<R> {
    src: R,
    len: u64,
    pub entries: Vec<Entry>,
    by_name: HashMap<String, usize>,
}

fn u16_at(b: &[u8], i: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(i..i + 2)?.try_into().ok()?))
}

fn u32_at(b: &[u8], i: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(i..i + 4)?.try_into().ok()?))
}

fn u64_at(b: &[u8], i: usize) -> Option<u64> {
    Some(u64::from_le_bytes(b.get(i..i + 8)?.try_into().ok()?))
}

/// `len` bytes of `src` from `start`, fewer only where the file ends.
fn read_at(src: &mut (impl Read + Seek), start: u64, len: u64) -> Result<Vec<u8>, Error> {
    src.seek(SeekFrom::Start(start))?;
    let mut out = vec![0; len as usize];
    src.read_exact(&mut out)?;
    Ok(out)
}

impl<R: Read + Seek> Zip<R> {
    /// Reads the zip's directory: the end of the file, then the directory it points to.
    pub fn open(mut src: R) -> Result<Zip<R>, Error> {
        let len = src.seek(SeekFrom::End(0))?;
        let tail_at = len.saturating_sub(TAIL);
        let tail = read_at(&mut src, tail_at, len - tail_at)?;
        let end = (0..tail.len().saturating_sub(21))
            .rev()
            .find(|&i| u32_at(&tail, i) == Some(END))
            .ok_or(Error::NotZip)?;
        let field = |i| u16_at(&tail, end + i).ok_or(Error::NotZip);
        let mut count = field(10)? as u64;
        let mut size = u32_at(&tail, end + 12).ok_or(Error::NotZip)? as u64;
        let mut at = u32_at(&tail, end + 16).ok_or(Error::NotZip)? as u64;
        if count == 0xffff || size == 0xffff_ffff || at == 0xffff_ffff {
            // Zip64: the locator just before the end record says where the bigger one is.
            let loc = end
                .checked_sub(20)
                .filter(|&l| u32_at(&tail, l) == Some(LOCATOR64))
                .ok_or_else(|| damaged("zip64's locator is missing"))?;
            let end64 = u64_at(&tail, loc + 8).ok_or_else(|| damaged("zip64's locator"))?;
            let rec = read_at(&mut src, end64, 56.min(len.saturating_sub(end64)))?;
            if u32_at(&rec, 0) != Some(END64) {
                return Err(damaged("zip64's end record is missing"));
            }
            let bad = || damaged("zip64's end record");
            count = u64_at(&rec, 32).ok_or_else(bad)?;
            size = u64_at(&rec, 40).ok_or_else(bad)?;
            at = u64_at(&rec, 48).ok_or_else(bad)?;
        }
        if at.checked_add(size).is_none_or(|e| e > len) {
            return Err(damaged("the directory is past the file's end"));
        }
        let dir = read_at(&mut src, at, size)?;
        let entries = directory(&dir, count)?;
        let by_name = entries
            .iter()
            .enumerate()
            .map(|(i, e)| (e.name.clone(), i))
            .collect();
        Ok(Zip {
            src,
            len,
            entries,
            by_name,
        })
    }

    /// Which entry is named `name`.
    pub fn find(&self, name: &str) -> Option<usize> {
        self.by_name.get(name).copied()
    }

    /// Where entry `i` is in the file, `(start, len)`: its local header and data together, with
    /// room for a local extra field longer than the directory's, so one read (one range for the
    /// web page) is usually enough. For fetching what `read` will want before it does.
    pub fn span(&self, i: usize) -> Option<(u64, u64)> {
        let e = self.entries.get(i)?;
        let guess = 30 + e.name_len as u64 + e.extra_len as u64 + 64;
        let len = guess
            .saturating_add(e.packed)
            .min(self.len.saturating_sub(e.offset));
        Some((e.offset, len))
    }

    /// Entry `i` unpacked, if it's no more than `cap` bytes.
    pub fn read(&mut self, i: usize, cap: u64) -> Result<Vec<u8>, Error> {
        let e = self
            .entries
            .get(i)
            .ok_or_else(|| damaged("no such entry"))?
            .clone();
        if e.encrypted() {
            return Err(Error::Encrypted);
        }
        if e.method != 0 && e.method != 8 {
            return Err(Error::Method(e.method));
        }
        if e.size > cap {
            return Err(Error::TooBig(e.size));
        }
        let (start, want) = self.span(i).expect("entry i is there");
        let mut got = read_at(&mut self.src, start, want)?;
        let head = local_header_len(&got)?;
        let data = if head + e.packed <= got.len() as u64 {
            got.drain(..head as usize);
            got.truncate(e.packed as usize);
            got
        } else {
            read_at(&mut self.src, e.offset + head, e.packed)?
        };
        unpack(e.method, e.size, e.crc, data)
    }

    /// The entry named `name` unpacked (as `read`), or None when there's none.
    pub fn read_name(&mut self, name: &str, cap: u64) -> Result<Option<Vec<u8>>, Error> {
        match self.find(name) {
            Some(i) => self.read(i, cap).map(Some),
            None => Ok(None),
        }
    }
}

/// How long the local header at the start of `b` is, its name and extra field included: an
/// entry's data starts that far past the offset the directory gives.
pub fn local_header_len(b: &[u8]) -> Result<u64, Error> {
    if u32_at(b, 0) != Some(LOCAL) {
        return Err(damaged("an entry's local header is missing"));
    }
    let name = u16_at(b, 26).ok_or_else(|| damaged("an entry's local header is cut short"))?;
    let extra = u16_at(b, 28).ok_or_else(|| damaged("an entry's local header is cut short"))?;
    Ok(30 + name as u64 + extra as u64)
}

/// An entry's packed `data` (stored, method 0, or deflated, 8) unpacked to the `size` bytes
/// the directory gives, and checked against its checksum `crc`.
pub fn unpack(method: u16, size: u64, crc: u32, data: Vec<u8>) -> Result<Vec<u8>, Error> {
    let out = match method {
        0 if data.len() as u64 == size => data,
        0 => return Err(damaged("a stored entry's sizes differ")),
        8 => inflate(
            &data,
            usize::try_from(size).map_err(|_| Error::TooBig(size))?,
        )?,
        m => return Err(Error::Method(m)),
    };
    if crc32(&out) != crc {
        return Err(damaged("an entry's data doesn't match its checksum"));
    }
    Ok(out)
}

/// Deflate unpacks to at most this many times its packed size.
const MOST_INFLATED: usize = 1032;

/// Deflated `data` unpacked to the `size` bytes the directory says it unpacks to. The room
/// for them is made at once, as far as `data` could fill it: a directory that claims more
/// (a damaged or hostile zip) doesn't get it until the data really unpacks to it.
fn inflate(data: &[u8], size: usize) -> Result<Vec<u8>, Error> {
    use miniz_oxide::inflate::core::{decompress, inflate_flags, DecompressorOxide};
    use miniz_oxide::inflate::TINFLStatus;
    let wrong_size = || damaged("an entry unpacks to another size than its directory says");
    let mut out = vec![0; size.min(data.len().saturating_mul(MOST_INFLATED).max(64))];
    // Its state is 10 KB or so: on the heap, not WebAssembly's small stack.
    let mut d = Box::<DecompressorOxide>::default();
    let flags = inflate_flags::TINFL_FLAG_USING_NON_WRAPPING_OUTPUT_BUF;
    let (mut input, mut at) = (data, 0);
    loop {
        let (status, used, wrote) = decompress(&mut d, input, &mut out, at, flags);
        at += wrote;
        match status {
            TINFLStatus::Done if at == size => return Ok(out),
            TINFLStatus::Done => return Err(wrong_size()),
            TINFLStatus::HasMoreOutput if out.len() < size => {
                input = input.get(used..).ok_or_else(wrong_size)?;
                out.resize(out.len().saturating_mul(2).min(size), 0);
            }
            TINFLStatus::HasMoreOutput => return Err(wrong_size()),
            _ => return Err(damaged("an entry's data can't be unpacked")),
        }
    }
}

/// The directory's `count` entries, from its bytes.
fn directory(dir: &[u8], count: u64) -> Result<Vec<Entry>, Error> {
    let bad = || damaged("the directory");
    let mut out = Vec::with_capacity(count.min(1 << 20) as usize);
    let mut p = 0;
    while out.len() < count as usize {
        if u32_at(dir, p) != Some(CENTRAL) {
            return Err(bad());
        }
        let flags = u16_at(dir, p + 8).ok_or_else(bad)?;
        let name_len = u16_at(dir, p + 28).ok_or_else(bad)?;
        let extra_len = u16_at(dir, p + 30).ok_or_else(bad)?;
        let comment_len = u16_at(dir, p + 32).ok_or_else(bad)?;
        let name_at = p + 46;
        let extra_at = name_at + name_len as usize;
        let raw = dir.get(name_at..extra_at).ok_or_else(bad)?;
        let extra = dir
            .get(extra_at..extra_at + extra_len as usize)
            .ok_or_else(bad)?;
        let mut e = Entry {
            name: name_of(raw, flags),
            method: u16_at(dir, p + 10).ok_or_else(bad)?,
            flags,
            crc: u32_at(dir, p + 16).ok_or_else(bad)?,
            packed: u32_at(dir, p + 20).ok_or_else(bad)? as u64,
            size: u32_at(dir, p + 24).ok_or_else(bad)? as u64,
            offset: u32_at(dir, p + 42).ok_or_else(bad)? as u64,
            time: u16_at(dir, p + 12).ok_or_else(bad)?,
            date: u16_at(dir, p + 14).ok_or_else(bad)?,
            name_len,
            extra_len,
        };
        zip64_sizes(&mut e, extra);
        out.push(e);
        p = extra_at + extra_len as usize + comment_len as usize;
    }
    Ok(out)
}

/// Zip64's sizes and offset, for those the directory gives as 0xffffffff, from the extra
/// field's 0x0001 block (in that order: size, packed, offset).
fn zip64_sizes(e: &mut Entry, extra: &[u8]) {
    let mut p = 0;
    while let (Some(tag), Some(len)) = (u16_at(extra, p), u16_at(extra, p + 2)) {
        if tag == 1 {
            let mut q = p + 4;
            for v in [&mut e.size, &mut e.packed, &mut e.offset] {
                if *v == 0xffff_ffff {
                    if let Some(big) = u64_at(extra, q) {
                        *v = big;
                    }
                    q += 8;
                }
            }
            return;
        }
        p += 4 + len as usize;
    }
}

/// A name as written: UTF-8 when flagged (or valid anyway), else MS-DOS's code page 437.
fn name_of(raw: &[u8], flags: u16) -> String {
    if flags & 0x800 != 0 || raw.is_ascii() {
        return String::from_utf8_lossy(raw).into_owned();
    }
    if let Ok(s) = std::str::from_utf8(raw) {
        return s.to_string();
    }
    const HIGH: &str = "ÇüéâäàåçêëèïîìÄÅÉæÆôöòûùÿÖÜ¢£¥₧ƒáíóúñÑªº¿⌐¬½¼¡«»░▒▓│┤╡╢╖╕╣║╗╝╜╛┐└┴┬├─┼╞╟╚╔╩╦╠═╬╧╨╤╥╙╘╒╓╫╪┘┌█▄▌▐▀αßΓπΣσµτΦΘΩδ∞φε∩≡±≥≤⌠⌡÷≈°∙·√ⁿ²■\u{a0}";
    raw.iter()
        .map(|&b| match b {
            0..=127 => b as char,
            _ => HIGH.chars().nth(b as usize - 128).unwrap_or('?'),
        })
        .collect()
}

const CRC_TABLE: [u32; 256] = {
    let mut t = [0u32; 256];
    let mut n = 0;
    while n < 256 {
        let mut c = n as u32;
        let mut k = 0;
        while k < 8 {
            c = if c & 1 != 0 {
                0xedb8_8320 ^ (c >> 1)
            } else {
                c >> 1
            };
            k += 1;
        }
        t[n] = c;
        n += 1;
    }
    t
};

/// The CRC-32 zip files check their entries with.
pub fn crc32(b: &[u8]) -> u32 {
    !b.iter().fold(!0u32, |c, &x| {
        CRC_TABLE[((c ^ x as u32) & 0xff) as usize] ^ (c >> 8)
    })
}

/// A zip of `files` (name, data, whether to deflate it), in that order. A file deflated only
/// when that makes it smaller; names marked as UTF-8; no zip64, so up to 4 GB in all.
pub fn write<'a>(
    files: impl IntoIterator<Item = (&'a str, &'a [u8], bool)>,
) -> Result<Vec<u8>, Error> {
    let mut out = Vec::new();
    let mut dir = Vec::new();
    let mut count = 0u64;
    let big = || Error::TooBig(u32::MAX as u64);
    for (name, data, deflate) in files {
        let packed = deflate.then(|| miniz_oxide::deflate::compress_to_vec(data, 6));
        let (method, body): (u16, &[u8]) = match &packed {
            Some(p) if p.len() < data.len() => (8, p),
            _ => (0, data),
        };
        let offset = u32::try_from(out.len()).map_err(|_| big())?;
        let size = u32::try_from(data.len()).map_err(|_| big())?;
        let packed_len = u32::try_from(body.len()).map_err(|_| big())?;
        let name_len = u16::try_from(name.len()).map_err(|_| damaged("a name is too long"))?;
        let crc = crc32(data);
        // Version 2.0, UTF-8 names, 1980-01-01 00:00 (no clock here: see Cargo.toml).
        let common = |b: &mut Vec<u8>| {
            for v in [20u16, 0x800, method, 0, 0x21] {
                b.extend_from_slice(&v.to_le_bytes());
            }
            for v in [crc, packed_len, size] {
                b.extend_from_slice(&v.to_le_bytes());
            }
            b.extend_from_slice(&name_len.to_le_bytes());
            b.extend_from_slice(&0u16.to_le_bytes());
        };
        out.extend_from_slice(&LOCAL.to_le_bytes());
        common(&mut out);
        out.extend_from_slice(name.as_bytes());
        out.extend_from_slice(body);
        dir.extend_from_slice(&CENTRAL.to_le_bytes());
        dir.extend_from_slice(&20u16.to_le_bytes());
        common(&mut dir);
        // Comment length, disk, internal and external attributes, then the offset.
        dir.extend_from_slice(&[0; 10]);
        dir.extend_from_slice(&offset.to_le_bytes());
        dir.extend_from_slice(name.as_bytes());
        count += 1;
    }
    let at = u32::try_from(out.len()).map_err(|_| big())?;
    let size = u32::try_from(dir.len()).map_err(|_| big())?;
    let count = u16::try_from(count).map_err(|_| big())?;
    out.extend_from_slice(&dir);
    out.extend_from_slice(&END.to_le_bytes());
    out.extend_from_slice(&[0; 4]);
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&size.to_le_bytes());
    out.extend_from_slice(&at.to_le_bytes());
    out.extend_from_slice(&[0; 2]);
    Ok(out)
}

/// A part of a file wanted and not yet there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Need {
    pub start: u64,
    pub len: u64,
}

/// A file of `len` bytes of which only some parts are known (fetched so far), to read as a
/// `Read + Seek`. A read of a part not there fails, and the part is kept in `need`: a reader
/// that goes on past a failed read (a picture left out) adds what it lacks too, so one pass
/// can name all it lacks, for the page to fetch at once.
#[derive(Debug, Default)]
pub struct Pieces {
    len: u64,
    pos: u64,
    /// Known parts by where they start, none overlapping or touching another.
    parts: Vec<(u64, Vec<u8>)>,
    /// What failed reads wanted (and `want` lacked), in the order asked.
    need: Vec<Need>,
}

impl Pieces {
    pub fn new(len: u64) -> Pieces {
        Pieces {
            len,
            ..Pieces::default()
        }
    }

    pub fn len(&self) -> u64 {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Adds what's at `start`, joining it to the parts it overlaps or touches. Bytes are copied
    /// once: a part it extends is grown in place.
    pub fn put(&mut self, start: u64, bytes: &[u8]) {
        let end = (start.saturating_add(bytes.len() as u64)).min(self.len);
        if end <= start {
            return;
        }
        let bytes = &bytes[..(end - start) as usize];
        // The parts it touches: from the first ending at or after `start` to the last starting
        // at or before `end`.
        let first = self
            .parts
            .partition_point(|(s, b)| s + (b.len() as u64) < start);
        let last = self.parts.partition_point(|(s, _)| *s <= end);
        if first == last {
            self.parts.insert(first, (start, bytes.to_vec()));
            return;
        }
        if self.get(start, end).is_some() {
            return;
        }
        let from = start.min(self.parts[first].0);
        let (ls, lb) = &self.parts[last - 1];
        let to = end.max(ls + lb.len() as u64);
        let mut joined = if self.parts[first].0 == from {
            std::mem::take(&mut self.parts[first].1)
        } else {
            Vec::new()
        };
        joined.resize((to - from) as usize, 0);
        // The first part, if taken, is empty now and copies nothing.
        for (s, b) in self.parts[first..last]
            .iter()
            .map(|(s, b)| (*s, b.as_slice()))
            .chain([(start, bytes)])
        {
            joined[(s - from) as usize..][..b.len()].copy_from_slice(b);
        }
        self.parts.splice(first..last, [(from, joined)]);
    }

    /// The known part covering `start` to `end`.
    fn get(&self, start: u64, end: u64) -> Option<&[u8]> {
        let k = self
            .parts
            .partition_point(|(s, _)| *s <= start)
            .checked_sub(1)?;
        let (s, b) = &self.parts[k];
        let e = s + b.len() as u64;
        (end <= e).then(|| &b[(start - s) as usize..(end - s) as usize])
    }

    /// Notes the parts of `start` to `start + len` not there yet as needed; whether all of it is.
    pub fn want(&mut self, start: u64, len: u64) -> bool {
        let end = start.saturating_add(len).min(self.len);
        let had = self.need.len();
        let mut at = start;
        let mut k = self
            .parts
            .partition_point(|(s, b)| s + (b.len() as u64) <= start);
        while at < end {
            let (s, e) = match self.parts.get(k) {
                Some((s, b)) => (*s, s + b.len() as u64),
                None => (end, end),
            };
            if s > at {
                let to = s.min(end);
                self.need.push(Need {
                    start: at,
                    len: to - at,
                });
            }
            at = at.max(e);
            k += 1;
        }
        self.need.len() == had
    }

    /// What's needed, sorted, overlaps joined and gaps of less than `gap` bytes filled (one
    /// fetch costs more than a few bytes more), and forgotten here.
    pub fn take_needs(&mut self, gap: u64) -> Vec<Need> {
        let mut need = std::mem::take(&mut self.need);
        need.sort_by_key(|n| n.start);
        let mut out: Vec<Need> = Vec::with_capacity(need.len());
        for n in need {
            match out.last_mut() {
                Some(p) if n.start <= p.start + p.len + gap => {
                    p.len = p.len.max(n.start + n.len - p.start);
                }
                _ => out.push(n),
            }
        }
        out
    }
}

impl Read for Pieces {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let end = (self.pos + buf.len() as u64).min(self.len);
        if end <= self.pos {
            return Ok(0);
        }
        match self.get(self.pos, end) {
            Some(b) => {
                let n = b.len();
                buf[..n].copy_from_slice(b);
                self.pos = end;
                Ok(n)
            }
            None => {
                self.want(self.pos, end - self.pos);
                Err(io::Error::new(io::ErrorKind::WouldBlock, "not fetched yet"))
            }
        }
    }
}

impl Seek for Pieces {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let p = match to {
            SeekFrom::Start(p) => Some(p),
            SeekFrom::End(d) => self.len.checked_add_signed(d),
            SeekFrom::Current(d) => self.pos.checked_add_signed(d),
        };
        self.pos =
            p.ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "before the start"))?;
        Ok(self.pos)
    }
}

/// `Pieces` shared with whoever fetches the parts, so it can be read through a reader that
/// owns it (`Zip::open`, `Book::open_from`) and filled between tries.
#[derive(Debug, Clone, Default)]
pub struct Shared(pub std::rc::Rc<std::cell::RefCell<Pieces>>);

impl Read for Shared {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.0.borrow_mut().read(buf)
    }
}

impl Seek for Shared {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        self.0.borrow_mut().seek(to)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn writes_and_reads_entries_back() {
        let long = "words ".repeat(200);
        let zip = write([
            ("mimetype", &b"application/epub+zip"[..], false),
            ("a/long.txt", long.as_bytes(), true),
            ("é.txt", &b"x"[..], true),
        ])
        .unwrap();
        let mut z = Zip::open(Cursor::new(&zip)).unwrap();
        assert_eq!(z.entries.len(), 3);
        assert_eq!(z.entries[0].method, 0);
        assert_eq!(z.entries[1].method, 8);
        assert_eq!(z.entries[2].method, 0, "deflating one byte doesn't help");
        assert_eq!(z.read(0, 100).unwrap(), b"application/epub+zip");
        assert_eq!(
            z.read_name("a/long.txt", 10_000).unwrap().unwrap(),
            long.as_bytes()
        );
        assert_eq!(z.read_name("é.txt", 1).unwrap().unwrap(), b"x");
        assert_eq!(z.read_name("nope", 1).unwrap(), None);
        assert_eq!(z.read(1, 10), Err(Error::TooBig(long.len() as u64)));
    }

    #[test]
    fn unpacks_an_entry_from_its_bytes_alone() {
        let long = "words ".repeat(200);
        let zip = write([("a.txt", long.as_bytes(), true)]).unwrap();
        let e = Zip::open(Cursor::new(&zip)).unwrap().entries[0].clone();
        let local = &zip[e.offset as usize..];
        let head = local_header_len(local).unwrap() as usize;
        let data = local[head..head + e.packed as usize].to_vec();
        assert_eq!(
            unpack(e.method, e.size, e.crc, data.clone()).unwrap(),
            long.as_bytes()
        );
        assert!(matches!(
            unpack(e.method, e.size, e.crc ^ 1, data.clone()),
            Err(Error::Damaged(_))
        ));
        assert_eq!(unpack(12, e.size, e.crc, data), Err(Error::Method(12)));
        assert!(local_header_len(&local[head..]).is_err());
    }

    #[test]
    fn says_what_isnt_a_zip_or_is_damaged() {
        assert_eq!(
            Zip::open(Cursor::new(b"hello".to_vec())).err(),
            Some(Error::NotZip)
        );
        let mut zip = write([("a", &b"abc"[..], false)]).unwrap();
        // The data's last byte, before the directory: the checksum no longer matches.
        zip[30 + 1 + 2] = b'x';
        let mut z = Zip::open(Cursor::new(zip)).unwrap();
        assert!(matches!(z.read(0, 10), Err(Error::Damaged(_))));
    }

    #[test]
    fn reads_what_the_zip_crate_writes() {
        // A zip made elsewhere: a comment after the end record and a data descriptor.
        use std::io::Write;
        let mut w = ::zip::ZipWriter::new(Cursor::new(Vec::new()));
        let o = ::zip::write::SimpleFileOptions::default();
        w.set_comment("a comment".repeat(100)).unwrap();
        w.start_file("x/y.txt", o).unwrap();
        w.write_all(&b"hello ".repeat(50)).unwrap();
        w.add_directory("x/z/", o).unwrap();
        let zip = w.finish().unwrap().into_inner();
        let mut z = Zip::open(Cursor::new(zip)).unwrap();
        assert_eq!(z.entries.len(), 2);
        assert!(z.entries[1].is_dir());
        assert_eq!(z.read(0, 1000).unwrap(), b"hello ".repeat(50));
    }

    #[test]
    fn a_size_the_data_cant_reach_isnt_made_room_for() {
        let text = b"abc".repeat(1000);
        let mut zip = write([("a", &text[..], true)]).unwrap();
        let packed = zip.len();
        // The directory's unpacked size (after its signature, versions, flags, method, time,
        // date, crc and packed size) says 4 GB.
        let dir = (0..packed)
            .find(|&i| u32_at(&zip, i) == Some(CENTRAL))
            .unwrap();
        zip[dir + 24..dir + 28].copy_from_slice(&u32::MAX.to_le_bytes());
        let mut z = Zip::open(Cursor::new(zip)).unwrap();
        assert!(matches!(z.read(0, u64::MAX), Err(Error::Damaged(_))));
        // A big one the data does reach, a thousand times its packed size, unpacks.
        let big = vec![7u8; 1 << 20];
        let zip = write([("b", &big[..], true)]).unwrap();
        assert_eq!(
            Zip::open(Cursor::new(zip))
                .unwrap()
                .read(0, 1 << 20)
                .unwrap(),
            big
        );
    }

    #[test]
    fn pieces_ask_for_what_they_lack_and_join_what_they_get() {
        let zip = write([("a.txt", &b"some text"[..], true)]).unwrap();
        let shared = Shared::default();
        *shared.0.borrow_mut() = Pieces::new(zip.len() as u64);
        let mut tries = 0;
        let got = loop {
            tries += 1;
            match Zip::open(shared.clone()).and_then(|mut z| z.read(0, 100)) {
                Ok(b) => break b,
                Err(_) => {
                    let needs = shared.0.borrow_mut().take_needs(0);
                    assert!(!needs.is_empty(), "it says what it needs");
                    for n in needs {
                        let (s, e) = (n.start as usize, (n.start + n.len) as usize);
                        shared.0.borrow_mut().put(n.start, &zip[s..e]);
                    }
                }
            }
        };
        assert_eq!(got, b"some text");
        assert!(tries <= 4, "{tries} tries");

        let mut p = Pieces::new(10);
        p.put(6, b"6789");
        p.put(0, b"012");
        assert_eq!(p.parts.len(), 2);
        p.put(2, b"2345");
        assert_eq!(p.parts.len(), 1);
        assert_eq!(p.get(0, 10), Some(&b"0123456789"[..]));
        p.put(3, b"xx");
        assert_eq!(p.get(0, 10), Some(&b"0123456789"[..]), "what's there stays");
    }

    #[test]
    fn pieces_join_parts_on_either_side_and_past_them() {
        let mut p = Pieces::new(20);
        p.put(2, b"23");
        p.put(6, b"67");
        p.put(10, b"ab");
        // From before the first to past the second, touching neither end exactly.
        p.put(1, b"1xxxxxx8");
        assert_eq!(p.parts.len(), 2);
        assert_eq!(p.get(1, 9), Some(&b"1xxxxxx8"[..]));
        p.put(9, b"9");
        assert_eq!(p.parts.len(), 1);
        assert_eq!(p.get(1, 12), Some(&b"1xxxxxx89ab"[..]));
        p.put(18, b"tail past the end");
        assert_eq!(p.get(18, 20), Some(&b"ta"[..]));
    }

    #[test]
    fn pieces_name_every_gap_and_join_them() {
        let mut p = Pieces::new(100);
        p.put(10, &[0; 10]);
        p.put(30, &[0; 10]);
        assert!(p.want(12, 5));
        assert!(!p.want(0, 50));
        assert!(!p.want(95, 50));
        assert_eq!(
            p.take_needs(0),
            [
                Need { start: 0, len: 10 },
                Need { start: 20, len: 10 },
                Need { start: 40, len: 10 },
                Need { start: 95, len: 5 },
            ]
        );
        assert!(p.take_needs(0).is_empty(), "taken");
        p.want(0, 10);
        p.want(20, 10);
        p.want(95, 5);
        assert_eq!(
            p.take_needs(10),
            [Need { start: 0, len: 30 }, Need { start: 95, len: 5 }]
        );
    }

    #[test]
    fn a_reader_that_goes_on_names_all_it_lacks_in_one_pass() {
        let files: Vec<(String, Vec<u8>)> = (0..5)
            .map(|i| (format!("{i}.bin"), vec![i as u8; 30_000]))
            .collect();
        let zip = write(files.iter().map(|(n, d)| (n.as_str(), d.as_slice(), false))).unwrap();
        let shared = Shared::default();
        let mut p = Pieces::new(zip.len() as u64);
        // What `open` reads: the longest tail a zip can have, the last two entries and some.
        let tail = zip.len() - TAIL as usize;
        p.put(tail as u64, &zip[tail..]);
        *shared.0.borrow_mut() = p;
        let mut z = Zip::open(shared.clone()).unwrap();
        let got: Vec<_> = (0..5).map(|i| z.read(i, 30_000).is_ok()).collect();
        assert_eq!(got, [false, false, false, true, true]);
        let needs = shared.0.borrow_mut().take_needs(0);
        assert_eq!(needs.len(), 1, "the entries side by side: {needs:?}");
        let n = needs[0];
        shared
            .0
            .borrow_mut()
            .put(n.start, &zip[n.start as usize..(n.start + n.len) as usize]);
        for (i, (_, d)) in files.iter().enumerate() {
            assert_eq!(&z.read(i, 30_000).unwrap(), d);
        }
        assert!(shared.0.borrow_mut().take_needs(0).is_empty());
    }
}
