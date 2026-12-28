//! Zips written an entry at a time, as the entries' data comes.

use crate::{Attributes, CENTRAL, END, END64, Error, LOCAL, LOCATOR64, crc32, dos_time};
use crc32fast::Hasher;
use flate2::write::DeflateEncoder;
use flate2::{Compress, Compression, FlushCompress, Status};
use std::collections::HashSet;
use std::io::{self, Cursor, Seek, SeekFrom, Write};

/// Deflate's usual level, between fast (1) and small (9).
pub(crate) const LEVEL: Compression = Compression::new(6);
/// A 32-bit field at this says its number is in the zip64 extra field.
pub(crate) const IN_64: u32 = u32::MAX;

/// How an entry is written.
#[derive(Debug, Clone, Copy, Default)]
pub struct How {
    /// Deflated, or else stored as it is.
    pub deflate: bool,
    /// When it was changed, in seconds since 1970 (UTC). A zip can only say 1980 to 2107; without
    /// one, or outside that, it's the first day of 1980.
    pub modified: Option<i64>,
    /// Whether it may be 4 GB or more, packed or not: some old tools don't read an entry that
    /// says so. One that turns out that big without it fails.
    pub big: bool,
    /// The attributes of the entry it's written in place of; without any, a file anyone reads
    /// and its owner changes.
    pub attributes: Option<Attributes>,
}

/// An entry's header, for the directory and in front of its data.
struct Head {
    name: String,
    method: u16,
    time: u16,
    date: u16,
    crc: u32,
    packed: u64,
    size: u64,
    offset: u64,
    /// Its local header has room for 64-bit sizes.
    big: bool,
    attributes: Option<Attributes>,
}

impl Head {
    fn put_common(&self, out: &mut Vec<u8>, zip64: bool, sizes: [u32; 2], extra: usize) {
        let version: u16 = if zip64 { 45 } else { 20 };
        // Bit 11: the name is UTF-8.
        let flags = if self.name.is_ascii() { 0u16 } else { 0x800 };
        for v in [version, flags, self.method, self.time, self.date] {
            out.extend_from_slice(&v.to_le_bytes());
        }
        for v in [self.crc, sizes[0], sizes[1]] {
            out.extend_from_slice(&v.to_le_bytes());
        }
        out.extend_from_slice(&(self.name.len() as u16).to_le_bytes());
        out.extend_from_slice(&(extra as u16).to_le_bytes());
    }

    fn local(&self) -> Vec<u8> {
        let mut out = LOCAL.to_le_bytes().to_vec();
        if self.big {
            self.put_common(&mut out, true, [IN_64; 2], 20);
            out.extend_from_slice(self.name.as_bytes());
            put_extra64(&mut out, &[self.size, self.packed]);
        } else {
            let sizes = [self.packed as u32, self.size as u32];
            self.put_common(&mut out, false, sizes, 0);
            out.extend_from_slice(self.name.as_bytes());
        }
        out
    }

    fn central(&self, out: &mut Vec<u8>) {
        let mut wide = Vec::new();
        // In the order the zip64 field has them.
        let [size, packed, offset] = [self.size, self.packed, self.offset].map(|v| {
            if v < IN_64 as u64 {
                return v as u32;
            }
            wide.push(v);
            IN_64
        });
        let zip64 = self.big || !wide.is_empty();
        let extra = if wide.is_empty() {
            0
        } else {
            4 + 8 * wide.len()
        };
        // Written as on Unix, so the permissions below are read: 644, and 755 for a folder (which
        // is one for MS-DOS too, bit 4).
        let (made_by, attributes) = if let Some(a) = self.attributes {
            (a.made_by, a.external)
        } else if self.name.ends_with('/') {
            (3u16 << 8 | 20, 0o40_755u32 << 16 | 0x10)
        } else {
            (3u16 << 8 | 20, 0o100_644u32 << 16)
        };
        out.extend_from_slice(&CENTRAL.to_le_bytes());
        out.extend_from_slice(&made_by.to_le_bytes());
        self.put_common(out, zip64, [packed, size], extra);
        // The comment's length, the disk and the internal attributes.
        out.extend_from_slice(&[0; 6]);
        out.extend_from_slice(&attributes.to_le_bytes());
        out.extend_from_slice(&offset.to_le_bytes());
        out.extend_from_slice(self.name.as_bytes());
        if extra > 0 {
            put_extra64(out, &wide);
        }
    }
}

pub(crate) fn put_extra64(out: &mut Vec<u8>, wide: &[u64]) {
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&(8 * wide.len() as u16).to_le_bytes());
    wide.iter()
        .for_each(|v| out.extend_from_slice(&v.to_le_bytes()));
}

pub(crate) fn invalid(why: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, why.into())
}

/// A zip being written to `out`: `start` an entry and write its data, for each, then `finish`.
/// Only the directory is kept in memory. An error leaves the zip unusable.
pub struct Writer<W> {
    pub(crate) out: W,
    /// Where the next byte goes.
    pub(crate) at: u64,
    pub(crate) dir: Vec<u8>,
    pub(crate) count: u64,
    pub(crate) names: HashSet<String>,
    comment: Vec<u8>,
    now: Option<Now>,
    /// Kept between entries, as it's 300 KB or so.
    deflater: Option<Compress>,
    buf: Vec<u8>,
}

/// The entry being written.
struct Now {
    head: Head,
    crc: Hasher,
    deflated: bool,
    /// Its data comes as pieces packed already.
    #[cfg(feature = "fast")]
    pieces: bool,
}

impl<W: Write + Seek> Writer<W> {
    /// Writes from where `out` is.
    pub fn new(mut out: W) -> io::Result<Writer<W>> {
        Ok(Writer {
            at: out.stream_position()?,
            out,
            dir: Vec::new(),
            count: 0,
            names: HashSet::new(),
            comment: Vec::new(),
            now: None,
            deflater: None,
            buf: Vec::new(),
        })
    }

    /// Starts the file `name`: what's written next is its data.
    pub fn start(&mut self, name: &str, how: How) -> io::Result<()> {
        self.end_entry()?;
        if !self.names.insert(name.to_owned()) {
            return Err(invalid(format!("{name} is in the zip already")));
        }
        let (time, date) = dos_time(how.modified.unwrap_or(0));
        let head = Head {
            name: name.to_owned(),
            method: if how.deflate { 8 } else { 0 },
            time,
            date,
            crc: 0,
            packed: 0,
            size: 0,
            offset: self.at,
            big: how.big,
            attributes: how.attributes,
        };
        self.put_head(&head)?;
        if how.deflate {
            match &mut self.deflater {
                Some(d) => d.reset(),
                None => {
                    self.deflater = Some(Compress::new(LEVEL, false));
                    self.buf = vec![0; 64 * 1024];
                }
            }
        }
        self.now = Some(Now {
            head,
            crc: Hasher::new(),
            deflated: how.deflate,
            #[cfg(feature = "fast")]
            pieces: false,
        });
        Ok(())
    }

    /// Adds the folder `name`, with or without its last `/`.
    pub fn folder(&mut self, name: &str, modified: Option<i64>) -> io::Result<()> {
        let how = How {
            modified,
            ..How::default()
        };
        self.start(&format!("{}/", name.trim_end_matches('/')), how)?;
        self.end_entry()
    }

    /// The whole zip's comment: its bytes, 65,535 at most.
    pub fn comment(&mut self, comment: &[u8]) {
        self.comment = comment[..comment.len().min(u16::MAX as usize)].to_vec();
    }

    /// Writes the directory, and gives back what it was all written to (not flushed).
    pub fn finish(mut self) -> io::Result<W> {
        self.end_entry()?;
        let (at, size, count) = (self.at, self.dir.len() as u64, self.count);
        let mut end = Vec::new();
        if at >= IN_64 as u64 || size >= IN_64 as u64 || count >= u16::MAX as u64 {
            end.extend_from_slice(&END64.to_le_bytes());
            // The length of the rest of this record.
            end.extend_from_slice(&44u64.to_le_bytes());
            end.extend_from_slice(&[45, 3, 45, 0]);
            end.extend_from_slice(&[0; 8]);
            for v in [count, count, size, at] {
                end.extend_from_slice(&v.to_le_bytes());
            }
            end.extend_from_slice(&LOCATOR64.to_le_bytes());
            end.extend_from_slice(&[0; 4]);
            end.extend_from_slice(&(at + size).to_le_bytes());
            end.extend_from_slice(&1u32.to_le_bytes());
        }
        let few = count.min(u16::MAX as u64) as u16;
        end.extend_from_slice(&END.to_le_bytes());
        end.extend_from_slice(&[0; 4]);
        end.extend_from_slice(&few.to_le_bytes());
        end.extend_from_slice(&few.to_le_bytes());
        end.extend_from_slice(&(size.min(IN_64 as u64) as u32).to_le_bytes());
        end.extend_from_slice(&(at.min(IN_64 as u64) as u32).to_le_bytes());
        end.extend_from_slice(&(self.comment.len() as u16).to_le_bytes());
        end.extend_from_slice(&self.comment);
        self.out.write_all(&self.dir)?;
        self.out.write_all(&end)?;
        Ok(self.out)
    }

    fn put_head(&mut self, head: &Head) -> io::Result<()> {
        if head.name.len() > u16::MAX as usize {
            return Err(invalid("a name is too long for a zip"));
        }
        let b = head.local();
        self.out.write_all(&b)?;
        self.at += b.len() as u64;
        Ok(())
    }

    /// Finishes the entry being written: its sizes and checksum, known now, go in its header.
    pub(crate) fn end_entry(&mut self) -> io::Result<()> {
        let Some(mut now) = self.now.take() else {
            return Ok(());
        };
        if now.deflated {
            self.deflate(&mut now, &[], FlushCompress::Finish)?;
        }
        let mut head = now.head;
        head.crc = now.crc.finalize();
        if !head.big && head.size.max(head.packed) >= IN_64 as u64 {
            return Err(invalid(format!("{} is bigger than it was", head.name)));
        }
        if head.size > 0 || head.packed > 0 {
            self.out.seek(SeekFrom::Start(head.offset))?;
            self.out.write_all(&head.local())?;
            self.out.seek(SeekFrom::Start(self.at))?;
        }
        head.central(&mut self.dir);
        self.count += 1;
        Ok(())
    }

    fn deflate(&mut self, now: &mut Now, mut data: &[u8], flush: FlushCompress) -> io::Result<()> {
        let d = self.deflater.as_mut().expect("made by start");
        loop {
            let (took, gave) = (d.total_in(), d.total_out());
            let status = d
                .compress(data, &mut self.buf, flush)
                .map_err(|e| io::Error::other(format!("can't deflate: {e}")))?;
            let gave = d.total_out() - gave;
            data = &data[(d.total_in() - took) as usize..];
            self.out.write_all(&self.buf[..gave as usize])?;
            self.at += gave;
            now.head.packed += gave;
            let more = matches!(flush, FlushCompress::Finish) || !data.is_empty();
            if status == Status::StreamEnd || !more {
                return Ok(());
            }
        }
    }

    /// Adds a file held whole: deflated only when asked and that makes it smaller.
    fn add(&mut self, name: &str, data: &[u8], deflate: bool) -> io::Result<()> {
        self.end_entry()?;
        let packed = deflate
            .then(|| {
                let mut d = DeflateEncoder::new(Vec::new(), LEVEL);
                d.write_all(data)?;
                d.finish()
            })
            .transpose()?;
        let (method, body) = match &packed {
            Some(p) if p.len() < data.len() => (8, p.as_slice()),
            _ => (0, data),
        };
        let (time, date) = dos_time(0);
        let head = Head {
            name: name.to_owned(),
            method,
            time,
            date,
            crc: crc32(data),
            packed: body.len() as u64,
            size: data.len() as u64,
            offset: self.at,
            big: data.len() as u64 >= IN_64 as u64,
            attributes: None,
        };
        self.put_head(&head)?;
        self.out.write_all(body)?;
        self.at += body.len() as u64;
        head.central(&mut self.dir);
        self.count += 1;
        Ok(())
    }
}

/// Files whose data was packed elsewhere (`Packer`).
#[cfg(feature = "fast")]
impl<W: Write + Seek> Writer<W> {
    /// Adds the file `name`, all of whose data is `piece`, which says whether it's deflated.
    pub fn add_piece(&mut self, name: &str, how: How, piece: crate::Piece) -> io::Result<()> {
        self.end_entry()?;
        if !self.names.insert(name.to_owned()) {
            return Err(invalid(format!("{name} is in the zip already")));
        }
        let (time, date) = dos_time(how.modified.unwrap_or(0));
        let packed = piece.packed.len() as u64;
        let head = Head {
            name: name.to_owned(),
            method: if piece.deflated { 8 } else { 0 },
            time,
            date,
            crc: piece.crc.finalize(),
            packed,
            size: piece.size,
            offset: self.at,
            big: how.big || piece.size.max(packed) >= IN_64 as u64,
            attributes: how.attributes,
        };
        self.put_head(&head)?;
        self.out.write_all(&piece.packed)?;
        self.at += packed;
        head.central(&mut self.dir);
        self.count += 1;
        Ok(())
    }

    /// Adds the next piece of the file last started, packed as `How::deflate` said there. All of
    /// its data comes this way, and a deflated one's ends with a `last` piece.
    pub fn write_piece(&mut self, piece: &crate::Piece) -> io::Result<()> {
        let now = self
            .now
            .as_mut()
            .ok_or_else(|| invalid("no file was started in the zip"))?;
        if piece.deflated != (now.head.method == 8) || !now.pieces && now.head.size > 0 {
            return Err(invalid("a piece isn't packed as its file is"));
        }
        now.pieces = true;
        // Nothing is left for the writer to deflate.
        now.deflated = false;
        self.out.write_all(&piece.packed)?;
        self.at += piece.packed.len() as u64;
        now.head.packed += piece.packed.len() as u64;
        now.head.size += piece.size;
        now.crc.combine(&piece.crc);
        Ok(())
    }
}

/// The data of the file last started.
impl<W: Write + Seek> Write for Writer<W> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        if data.is_empty() {
            return Ok(0);
        }
        #[cfg(feature = "fast")]
        if self.now.as_ref().is_some_and(|now| now.pieces) {
            return Err(invalid("a file is written whole or in pieces, not both"));
        }
        let Some(mut now) = self.now.take() else {
            return Err(invalid("no file was started in the zip"));
        };
        if now.deflated {
            self.deflate(&mut now, data, FlushCompress::None)?;
        } else {
            self.out.write_all(data)?;
            self.at += data.len() as u64;
            now.head.packed += data.len() as u64;
        }
        now.crc.update(data);
        now.head.size += data.len() as u64;
        self.now = Some(now);
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.out.flush()
    }
}

/// A zip of `files` (name, data, whether to deflate it), in that order, in memory. A file is
/// deflated only when that makes it smaller. They're all dated 1980.
pub fn write<'a>(
    files: impl IntoIterator<Item = (&'a str, &'a [u8], bool)>,
) -> Result<Vec<u8>, Error> {
    let mut w = Writer::new(Cursor::new(Vec::new()))?;
    for (name, data, deflate) in files {
        w.add(name, data, deflate)?;
    }
    Ok(w.finish()?.into_inner())
}
