//! Zip files read a part at a time (the directory, then only the entries asked for) and written
//! as they come. Entries are stored or deflated (flate2 inflates and deflates, crc32fast sums,
//! the rest is done here); others are refused. Locked ones are read with their password: ZipCrypto, and
//! WinZip's AES with the `aes` feature. None are written locked.
//!
//! `Zip::reader` unpacks an entry as it's read, with a piece of it in memory at a time;
//! `Zip::read` unpacks a small one whole, in one read of the file. fsd's web page reads zips
//! over HTTP in ranges that way: `Pieces` is a file of which only the parts fetched so far are
//! known, and a read past them says which part it needed, for the page to fetch and try again.
//! It runs as WebAssembly, so nothing here needs files, a clock or threads.

mod copy;
mod crc;
mod crypt;
mod date;
mod entry;
#[cfg(feature = "fast")]
mod packer;
mod pieces;
#[cfg(test)]
mod tests;
mod write;

pub use copy::Directory;
pub use crc::crc32;
pub use date::{dos_time, unix_time};
pub use entry::EntryReader;
#[cfg(feature = "fast")]
pub use packer::{Packer, Piece, WINDOW};
pub use pieces::{Need, Pieces, Shared};
pub use write::{How, Writer, write};

use crypt::{Aes, Lock};
use flate2::{Decompress, FlushDecompress, Status};
use std::collections::HashMap;
use std::fmt;
use std::io::{self, Read, Seek, SeekFrom};
use std::sync::Arc;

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
    /// The entry is encrypted, and no password was given.
    Encrypted,
    /// The password isn't the entry's.
    WrongPassword,
    /// The entry is encrypted in a way not read here.
    Cipher,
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
            Error::WrongPassword => write!(f, "wrong password"),
            Error::Cipher => write!(f, "encrypted in a way not read here"),
            Error::Method(m) => write!(f, "packed in a way not read here (method {m})"),
            Error::TooBig(n) => write!(f, "too big ({n} bytes unpacked)"),
            Error::Io(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for Error {}

impl Error {
    /// What a failed read of an `EntryReader` says, when it isn't the file that failed.
    pub fn of(e: &io::Error) -> Option<&Error> {
        e.get_ref()?.downcast_ref()
    }
}

impl From<io::Error> for Error {
    fn from(e: io::Error) -> Error {
        match Error::of(&e) {
            Some(own) => own.clone(),
            None => Error::Io(e.to_string()),
        }
    }
}

impl From<Error> for io::Error {
    fn from(e: Error) -> io::Error {
        io::Error::new(io::ErrorKind::InvalidData, e)
    }
}

fn damaged(why: &str) -> Error {
    Error::Damaged(why.to_string())
}

/// Whose attributes an entry has (the system that made it, and its version), and which.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Attributes {
    pub made_by: u16,
    pub external: u32,
}

/// An entry as the zip's directory lists it.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub name: String,
    /// How it's packed: 0 stored, 8 deflated. For AES, what's under the encryption (the
    /// directory itself says 99).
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
    /// The program that made it and the attributes it gave it: a file's permissions, when it
    /// was made on Unix.
    pub attributes: Attributes,
    /// Where its record is in the directory.
    record: u64,
    /// The name's and extra field's lengths in the directory, to read the local header with the
    /// data in one go.
    name_len: u16,
    extra_len: u16,
    aes: Option<Aes>,
}

impl Entry {
    pub fn is_dir(&self) -> bool {
        self.name.ends_with('/')
    }

    pub fn encrypted(&self) -> bool {
        self.flags & 1 != 0
    }

    /// Whether it's encrypted with WinZip's AES.
    pub fn aes(&self) -> bool {
        self.encrypted() && self.aes.is_some()
    }

    /// Whether its data is in the zip as it is, to read in place (from `Zip::data_start`).
    pub fn plain(&self) -> bool {
        self.method == 0 && !self.encrypted() && self.packed == self.size
    }

    /// When it was changed, in seconds since 1970, taking its time as UTC. None when it's no
    /// time at all.
    pub fn modified(&self) -> Option<i64> {
        unix_time(self.time, self.date)
    }
}

/// A zip being read from `src`.
pub struct Zip<R> {
    src: R,
    len: u64,
    pub entries: Arc<Vec<Entry>>,
    by_name: Arc<HashMap<String, usize>>,
    /// Where the directory is, and how long.
    dir: (u64, u64),
    comment: Vec<u8>,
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

impl<R> Zip<R> {
    /// The same zip read from `src`, its directory not read again: for several files unpacked
    /// side by side, or one after another, each with a reader of its own. `src` must be the same
    /// file, unchanged; an entry of another one fails its checks as a damaged one does.
    pub fn again<S>(&self, src: S) -> Zip<S> {
        Zip {
            src,
            len: self.len,
            entries: self.entries.clone(),
            by_name: self.by_name.clone(),
            dir: self.dir,
            comment: self.comment.clone(),
        }
    }
}

impl<R: Read + Seek> Zip<R> {
    /// Reads the zip's directory: the end of the file, then the directory it points to.
    pub fn open(mut src: R) -> Result<Zip<R>, Error> {
        let len = src.seek(SeekFrom::End(0))?;
        let tail_at = len.saturating_sub(TAIL);
        let tail = read_at(&mut src, tail_at, len - tail_at)?;
        let ends = || {
            (0..tail.len().saturating_sub(21))
                .rev()
                .filter(|&i| u32_at(&tail, i) == Some(END))
        };
        // The one whose comment ends with the file, as a comment can have another's signature
        // in it. Without one, something was added after the zip: the last one.
        let end = ends()
            .find(|&i| u16_at(&tail, i + 20).is_some_and(|c| i + 22 + c as usize == tail.len()))
            .or_else(|| ends().next())
            .ok_or(Error::NotZip)?;
        let field = |i| u16_at(&tail, end + i).ok_or(Error::NotZip);
        let mut count = field(10)? as u64;
        let mut size = u32_at(&tail, end + 12).ok_or(Error::NotZip)? as u64;
        let mut at = u32_at(&tail, end + 16).ok_or(Error::NotZip)? as u64;
        // Where the directory ends, if nothing is between it and the end records.
        let mut dir_end = tail_at + end as u64;
        // Zip64: the locator just before the end record says where the bigger one is. Without
        // one, the numbers are what they look like (65535 entries, say).
        let loc = end
            .checked_sub(20)
            .filter(|&l| u32_at(&tail, l) == Some(LOCATOR64))
            .filter(|_| count == 0xffff || size == 0xffff_ffff || at == 0xffff_ffff);
        if let Some(loc) = loc {
            let bad = || damaged("zip64's end record");
            let said = u64_at(&tail, loc + 8).ok_or_else(bad)?;
            // It's just before the locator when the zip has something in front of it, which
            // what the locator says doesn't count.
            let near = (tail_at + loc as u64).saturating_sub(56);
            let mut found = None;
            for p in [said, near] {
                if p.checked_add(56).is_some_and(|e| e <= len) {
                    let rec = read_at(&mut src, p, 56)?;
                    if u32_at(&rec, 0) == Some(END64) {
                        found = Some((p, rec));
                        break;
                    }
                }
            }
            let (p, rec) = found.ok_or_else(|| damaged("zip64's end record is missing"))?;
            dir_end = p;
            count = u64_at(&rec, 32).ok_or_else(bad)?;
            size = u64_at(&rec, 40).ok_or_else(bad)?;
            at = u64_at(&rec, 48).ok_or_else(bad)?;
        }
        // A program in front of the zip (one that unpacks itself) can leave its offsets short
        // by the program's length: the directory is then further on, just before its end.
        let mut before = 0;
        if count > 0
            && let Some(gap) = at.checked_add(size).and_then(|e| dir_end.checked_sub(e))
            && gap > 0
            && size >= 4
            && u32_at(&read_at(&mut src, at + gap, 4)?, 0) == Some(CENTRAL)
        {
            before = gap;
        }
        let at = at.saturating_add(before);
        if at.checked_add(size).is_none_or(|e| e > len) {
            return Err(damaged("the directory is past the file's end"));
        }
        let dir = read_at(&mut src, at, size)?;
        let mut entries = directory(&dir, count)?;
        for e in &mut entries {
            e.offset = e.offset.saturating_add(before);
        }
        let mut by_name: HashMap<String, usize> = entries
            .iter()
            .enumerate()
            .map(|(i, e)| (e.name.clone(), i))
            .collect();
        for (i, e) in entries
            .iter()
            .enumerate()
            .filter(|(_, e)| e.name.contains('\\'))
        {
            by_name.entry(e.name.replace('\\', "/")).or_insert(i);
        }
        let said = field(20)? as usize;
        let comment = &tail[end + 22..];
        let comment = comment[..said.min(comment.len())].to_vec();
        Ok(Zip {
            src,
            len,
            entries: Arc::new(entries),
            by_name: Arc::new(by_name),
            dir: (at, size),
            comment,
        })
    }

    /// Where the directory starts in the file: the entries, and anything put after them (an
    /// APK's signing block), are before it.
    pub fn directory_start(&self) -> u64 {
        self.dir.0
    }

    /// Which entry is named `name`. Some Windows programs write `\` between folders: `/` finds
    /// those too.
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

    /// Where entry `i`'s data starts in the file: past its local header, which this reads. Its
    /// `packed` bytes are all within the file.
    pub fn data_start(&mut self, i: usize) -> Result<u64, Error> {
        let (offset, packed) = {
            let e = self.entry(i)?;
            (e.offset, e.packed)
        };
        let room = self.len.saturating_sub(offset).min(30);
        let head = local_header_len(&read_at(&mut self.src, offset, room)?)?;
        self.fits(offset, head, packed)
    }

    /// Entry `i`, to unpack as it's read. An encrypted one needs its `password`, which is
    /// checked here (a wrong one can still get past ZipCrypto's check, one in 256: reading then
    /// fails with `WrongPassword`). Another's is ignored.
    pub fn reader(
        &mut self,
        i: usize,
        password: Option<&[u8]>,
    ) -> Result<EntryReader<'_, R>, Error> {
        let e = self.entry(i)?.clone();
        if e.encrypted() && password.is_none() {
            return Err(Error::Encrypted);
        }
        if e.method != 0 && e.method != 8 {
            return Err(Error::Method(e.method));
        }
        let start = self.data_start(i)?;
        self.src.seek(SeekFrom::Start(start))?;
        let (lock, around) = Lock::open(&e, password, &mut self.src)?;
        let crc = (!e.aes.is_some_and(|a| a.no_crc)).then_some(e.crc);
        Ok(EntryReader::new(
            &mut self.src,
            lock,
            e.packed - around,
            e.method == 8,
            e.size,
            crc,
        ))
    }

    /// What it was read from.
    pub fn into_inner(self) -> R {
        self.src
    }

    fn entry(&self, i: usize) -> Result<&Entry, Error> {
        self.entries.get(i).ok_or_else(|| damaged("no such entry"))
    }

    /// Where data starts that's `head` bytes past `offset`, if `packed` bytes from there are in
    /// the file: a directory can say anything, and room is made for as much as it says.
    fn fits(&self, offset: u64, head: u64, packed: u64) -> Result<u64, Error> {
        let start = offset.saturating_add(head);
        start
            .checked_add(packed)
            .filter(|&e| e <= self.len)
            .map(|_| start)
            .ok_or_else(|| damaged("an entry goes past the file's end"))
    }

    /// Entry `i` unpacked, if it's no more than `cap` bytes and not encrypted.
    pub fn read(&mut self, i: usize, cap: u64) -> Result<Vec<u8>, Error> {
        let e = self.entry(i)?.clone();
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
            let start = self.fits(e.offset, head, e.packed)?;
            read_at(&mut self.src, start, e.packed)?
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

/// Deflated `data` unpacked to the `size` bytes the directory says it unpacks to. The room for
/// them is made at once, but not when `data` can't fill it (a damaged or hostile zip).
fn inflate(data: &[u8], size: usize) -> Result<Vec<u8>, Error> {
    let wrong_size = || damaged("an entry unpacks to another size than its directory says");
    if size > data.len().saturating_mul(MOST_INFLATED) {
        return Err(wrong_size());
    }
    let mut out = vec![0; size];
    let mut d = Decompress::new(false);
    let status = d.decompress(data, &mut out, FlushDecompress::Finish);
    let filled = d.total_out() == size as u64;
    match status {
        Ok(Status::StreamEnd) if filled => Ok(out),
        Ok(Status::StreamEnd) => Err(wrong_size()),
        Ok(_) if filled => Err(wrong_size()),
        _ => Err(damaged("an entry's data can't be unpacked")),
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
            name: name_of(raw, flags, extra),
            method: u16_at(dir, p + 10).ok_or_else(bad)?,
            flags,
            crc: u32_at(dir, p + 16).ok_or_else(bad)?,
            packed: u32_at(dir, p + 20).ok_or_else(bad)? as u64,
            size: u32_at(dir, p + 24).ok_or_else(bad)? as u64,
            offset: u32_at(dir, p + 42).ok_or_else(bad)? as u64,
            time: u16_at(dir, p + 12).ok_or_else(bad)?,
            date: u16_at(dir, p + 14).ok_or_else(bad)?,
            attributes: Attributes {
                made_by: u16_at(dir, p + 4).ok_or_else(bad)?,
                external: u32_at(dir, p + 38).ok_or_else(bad)?,
            },
            record: p as u64,
            name_len,
            extra_len,
            aes: None,
        };
        from_extra(&mut e, extra);
        out.push(e);
        p = extra_at + extra_len as usize + comment_len as usize;
    }
    Ok(out)
}

/// The blocks of the directory's extra field: each one's tag and what it holds, up to
/// one that's cut short.
fn blocks(extra: &[u8]) -> impl Iterator<Item = (u16, &[u8])> {
    let mut p = 0;
    std::iter::from_fn(move || {
        let (tag, len) = (u16_at(extra, p)?, u16_at(extra, p + 2)?);
        let end = p + 4 + len as usize;
        let block = extra.get(p + 4..end)?;
        p = end;
        Some((tag, block))
    })
}

/// What the directory's extra field says of an entry.
fn from_extra(e: &mut Entry, extra: &[u8]) {
    for (tag, block) in blocks(extra) {
        match tag {
            0x0001 => zip64_sizes(e, block),
            // WinZip's AES: its version, "AE", the key's strength and how the data is packed.
            0x9901 if e.method == 99 => {
                if let (Some(version @ 1..=2), Some(&strength), Some(method)) =
                    (u16_at(block, 0), block.get(4), u16_at(block, 5))
                {
                    e.aes = Some(Aes {
                        strength,
                        no_crc: version == 2,
                    });
                    e.method = method;
                }
            }
            _ => {}
        }
    }
}

/// Zip64's sizes and offset, for those the directory gives as 0xffffffff, from the extra
/// field's 0x0001 `block` (in that order: size, packed, offset).
fn zip64_sizes(e: &mut Entry, block: &[u8]) {
    let mut q = 0;
    for v in [&mut e.size, &mut e.packed, &mut e.offset] {
        if *v == 0xffff_ffff {
            if let Some(big) = u64_at(block, q) {
                *v = big;
            }
            q += 8;
        }
    }
}

/// An entry's name from the directory: its `raw` bytes, its `flags` and its extra field. Info-ZIP
/// puts the name in UTF-8 in the extra field; else it's UTF-8 when flagged (or valid anyway), or
/// else MS-DOS's code page 437.
pub fn name_of(raw: &[u8], flags: u16, extra: &[u8]) -> String {
    // It has the raw name's checksum, as another program may have renamed the entry without it.
    let own = blocks(extra).find(|(tag, b)| {
        *tag == 0x7075 && b.first() == Some(&1) && u32_at(b, 1) == Some(crc32(raw))
    });
    if let Some(name) = own.and_then(|(_, b)| std::str::from_utf8(&b[5..]).ok()) {
        return name.to_string();
    }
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
