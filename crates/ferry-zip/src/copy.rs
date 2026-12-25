//! Entries copied from one zip to another as they're packed: nothing is unpacked, so a locked
//! one stays locked, and one packed in a way not read here is copied too.

use crate::write::{IN_64, Writer, invalid, put_extra64};
use crate::{CENTRAL, Error, LOCAL, Zip, blocks, damaged, local_header_len, name_of, read_at};
use crate::{u16_at, u32_at};
use std::io::{self, Read, Seek, SeekFrom, Write};

/// Bit 3 of an entry's flags: its sizes and checksum come after its data.
const AFTER: u16 = 1 << 3;
/// Bit 11: its name and comment are in UTF-8.
const UTF8: u16 = 1 << 11;
const ZIP64: u16 = 0x0001;
/// Info-ZIP's name in UTF-8.
const OWN_NAME: u16 = 0x7075;
/// The most of an entry held at a time.
const PIECE: u64 = 1 << 20;

/// A zip's directory as it's written, for `Writer::copy`: read once, for all the entries copied.
pub struct Directory(Vec<u8>);

impl<R: Read + Seek> Zip<R> {
    pub fn directory(&mut self) -> Result<Directory, Error> {
        let (at, len) = self.dir;
        read_at(&mut self.src, at, len).map(Directory)
    }

    /// The whole zip's comment, as its bytes.
    pub fn comment(&self) -> &[u8] {
        &self.comment
    }

    /// How many bytes are in front of the first entry: a program that unpacks or runs the zip.
    pub fn front(&self) -> u64 {
        let first = self.entries.iter().map(|e| e.offset).min();
        first.unwrap_or(self.dir.0)
    }

    /// Writes those bytes to `out`.
    pub fn copy_front(&mut self, out: &mut impl Write) -> Result<(), Error> {
        let len = self.front();
        self.src.seek(SeekFrom::Start(0))?;
        let n = io::copy(&mut (&mut self.src).take(len), out)?;
        if n < len {
            return Err(damaged("it ends too soon"));
        }
        Ok(())
    }
}

/// `extra` without the blocks tagged `not`.
fn without(extra: &[u8], not: &[u16]) -> Vec<u8> {
    let mut out = Vec::with_capacity(extra.len());
    for (tag, block) in blocks(extra).filter(|(tag, _)| !not.contains(tag)) {
        out.extend_from_slice(&tag.to_le_bytes());
        out.extend_from_slice(&(block.len() as u16).to_le_bytes());
        out.extend_from_slice(block);
    }
    out
}

fn short(len: usize) -> Result<[u8; 2], Error> {
    u16::try_from(len)
        .map(u16::to_le_bytes)
        .map_err(|_| Error::from(invalid("a name is too long for a zip")))
}

impl<W: Write + Seek> Writer<W> {
    /// Copies entry `i` of `zip`, whose directory is `dir`, as it's packed: its data, times,
    /// attributes, comment and what else its extra field says stay. `name` gives it another
    /// name, which nothing copied or written so far may have. `read` is told the size of each
    /// piece copied, and stops it with an error, which leaves this zip unusable.
    pub fn copy<R: Read + Seek>(
        &mut self,
        zip: &mut Zip<R>,
        dir: &Directory,
        i: usize,
        name: Option<&str>,
        read: &mut dyn FnMut(u64) -> io::Result<()>,
    ) -> Result<(), Error> {
        self.end_entry()?;
        let e = zip.entry(i)?.clone();
        let shown = name.unwrap_or(&e.name);
        // A zip can hold a name twice: such a one is copied as it is.
        if !self.names.insert(shown.to_owned()) && name.is_some() {
            return Err(invalid(format!("{shown} is in the zip already")).into());
        }
        let bad = || damaged("the directory");
        let rec = dir.0.get(e.record as usize..).ok_or_else(bad)?;
        if u32_at(rec, 0) != Some(CENTRAL) {
            return Err(bad());
        }
        let name_end = 46 + e.name_len as usize;
        let extra_end = name_end + e.extra_len as usize;
        let comment_len = u16_at(rec, 32).ok_or_else(bad)? as usize;
        let raw = rec.get(46..name_end).ok_or_else(bad)?;
        let extra = rec.get(name_end..extra_end).ok_or_else(bad)?;
        let comment = rec.get(extra_end..extra_end + comment_len);
        let mut comment = comment.ok_or_else(bad)?.to_vec();

        let start = zip.data_start(i)?;
        let local = read_at(&mut zip.src, e.offset, start - e.offset)?;
        debug_assert_eq!(local_header_len(&local), Ok(local.len() as u64));
        let local_extra = &local[30 + u16_at(&local, 26).unwrap_or(0) as usize..];

        let mut flags = e.flags;
        // The sizes are known, so they go in front, but ZipCrypto checks its password by the
        // time instead of the checksum when they come after: then they still do.
        let after = flags & AFTER != 0 && e.encrypted() && e.aes.is_none();
        if !after {
            flags &= !AFTER;
        }
        let (raw, drop): (&[u8], &[u16]) = match name {
            None => (raw, &[ZIP64]),
            Some(new) => {
                if !new.is_ascii() && flags & UTF8 == 0 {
                    // The flag is the comment's too.
                    comment = name_of(&comment, flags, &[]).into_bytes();
                    comment.truncate(u16::MAX as usize);
                    flags |= UTF8;
                }
                (new.as_bytes(), &[ZIP64, OWN_NAME])
            }
        };
        let offset = self.at;
        let big = e.size.max(e.packed) >= IN_64 as u64;
        let method = u16_at(rec, 10).ok_or_else(bad)?;
        let needed = u16_at(rec, 6).ok_or_else(bad)?;
        let common = |zip64: bool, crc: u32, packed: u32, size: u32| {
            let needed = if zip64 { needed.max(45) } else { needed };
            let mut out = Vec::new();
            for v in [needed, flags, method, e.time, e.date] {
                out.extend_from_slice(&v.to_le_bytes());
            }
            for v in [crc, packed, size] {
                out.extend_from_slice(&v.to_le_bytes());
            }
            out
        };

        let mut head = LOCAL.to_le_bytes().to_vec();
        let mut more = Vec::new();
        if big {
            let sizes = if after { [0, 0] } else { [e.size, e.packed] };
            put_extra64(&mut more, &sizes);
        }
        more.extend(without(local_extra, drop));
        head.extend(match (big, after) {
            (true, true) => common(true, 0, IN_64, IN_64),
            (true, false) => common(true, e.crc, IN_64, IN_64),
            (false, true) => common(false, 0, 0, 0),
            (false, false) => common(false, e.crc, e.packed as u32, e.size as u32),
        });
        head.extend(short(raw.len())?);
        head.extend(short(more.len())?);
        head.extend_from_slice(raw);
        head.extend(more);
        self.out.write_all(&head)?;
        self.at += head.len() as u64;

        zip.src.seek(SeekFrom::Start(start))?;
        let mut buf = vec![0; e.packed.min(PIECE) as usize];
        let mut left = e.packed;
        while left > 0 {
            let n = left.min(PIECE) as usize;
            zip.src.read_exact(&mut buf[..n])?;
            self.out.write_all(&buf[..n])?;
            self.at += n as u64;
            left -= n as u64;
            read(n as u64)?;
        }
        if after {
            let mut tail = b"PK\x07\x08".to_vec();
            tail.extend_from_slice(&e.crc.to_le_bytes());
            for v in [e.packed, e.size] {
                if big {
                    tail.extend_from_slice(&v.to_le_bytes());
                } else {
                    tail.extend_from_slice(&(v as u32).to_le_bytes());
                }
            }
            self.out.write_all(&tail)?;
            self.at += tail.len() as u64;
        }

        // In the order the zip64 field has them.
        let mut wide = Vec::new();
        let [size, packed, at] = [e.size, e.packed, offset].map(|v| {
            if v < IN_64 as u64 {
                return v as u32;
            }
            wide.push(v);
            IN_64
        });
        let mut more = Vec::new();
        if !wide.is_empty() {
            put_extra64(&mut more, &wide);
        }
        more.extend(without(extra, drop));
        let mut out = CENTRAL.to_le_bytes().to_vec();
        out.extend_from_slice(&rec[4..6]);
        out.extend(common(big || !wide.is_empty(), e.crc, packed, size));
        out.extend(short(raw.len())?);
        out.extend(short(more.len())?);
        out.extend(short(comment.len())?);
        // The disk it's on, then the attributes as they were.
        out.extend_from_slice(&[0; 2]);
        out.extend_from_slice(rec.get(36..42).ok_or_else(bad)?);
        out.extend_from_slice(&at.to_le_bytes());
        out.extend_from_slice(raw);
        out.extend(more);
        out.extend(comment);
        self.dir.extend(out);
        self.count += 1;
        Ok(())
    }
}
