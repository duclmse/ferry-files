//! A `Read + Seek` over a file read through `Device::read_range`, so a parser that wants a
//! reader (`zip::ZipArchive`, an image decoder) can work on a file of a phone or server without
//! the file being read into memory. One window of the file is kept: reads inside it cost
//! nothing, and others fetch a new window (a part of at least `CHUNK`, more for a bigger read).

use crate::Device;
use std::io::{self, Read, Seek, SeekFrom};

/// The smallest part fetched at once.
pub const CHUNK: usize = 256 * 1024;
/// The largest part fetched at once, however big the read.
const MAX_PART: usize = 8 * 1024 * 1024;

/// Fetches up to `len` bytes from `start`; fewer at the end of the file.
pub type Fetch<'a> = Box<dyn FnMut(u64, u64) -> io::Result<Vec<u8>> + 'a>;

pub struct RangeReader<'a> {
    fetch: Fetch<'a>,
    size: u64,
    pos: u64,
    chunk: usize,
    at: u64,
    window: Vec<u8>,
}

/// A reader over `path` on `dev`, a file of `size` bytes.
pub type DeviceReader<'a> = RangeReader<'a>;

impl<'a> RangeReader<'a> {
    pub fn new(fetch: Fetch<'a>, size: u64) -> Self {
        Self::with_chunk(fetch, size, CHUNK)
    }

    pub fn with_chunk(fetch: Fetch<'a>, size: u64, chunk: usize) -> Self {
        RangeReader {
            fetch,
            size,
            pos: 0,
            chunk: chunk.max(1),
            at: 0,
            window: Vec::new(),
        }
    }

    /// Reads `path` on `dev`, whose size is `size`.
    pub fn of(dev: &'a Device, path: &'a str, size: u64) -> Self {
        Self::new(
            Box::new(move |at, len| {
                dev.read_range(path, at, len)
                    .map_err(|e| io::Error::other(e.to_string()))
            }),
            size,
        )
    }

    pub fn len(&self) -> u64 {
        self.size
    }

    pub fn is_empty(&self) -> bool {
        self.size == 0
    }
}

impl Read for RangeReader<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() || self.pos >= self.size {
            return Ok(0);
        }
        let in_window = self.pos >= self.at && self.pos < self.at + self.window.len() as u64;
        if !in_window {
            let want = buf.len().clamp(self.chunk, MAX_PART.max(self.chunk));
            let want = (want as u64).min(self.size - self.pos);
            let got = (self.fetch)(self.pos, want)?;
            if got.is_empty() {
                // The file ended sooner than it was said to.
                return Ok(0);
            }
            self.at = self.pos;
            self.window = got;
        }
        let from = (self.pos - self.at) as usize;
        let n = buf.len().min(self.window.len() - from);
        buf[..n].copy_from_slice(&self.window[from..from + n]);
        self.pos += n as u64;
        Ok(n)
    }
}

impl Seek for RangeReader<'_> {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let next = match to {
            SeekFrom::Start(n) => Some(n),
            SeekFrom::End(d) => self.size.checked_add_signed(d),
            SeekFrom::Current(d) => self.pos.checked_add_signed(d),
        };
        match next {
            Some(n) => {
                self.pos = n;
                Ok(n)
            }
            None => Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "seek before the start of the file",
            )),
        }
    }
}

/// `len` bytes from `start` of `path` on `dev` (a file stored as it is in a ZIP) as a
/// `Read + Seek` that can move to another thread, as PDFium's reader must: one window of at least
/// `CHUNK` bytes is kept, as `RangeReader` keeps one.
pub struct PartReader {
    dev: std::sync::Arc<Device>,
    path: String,
    start: u64,
    len: u64,
    pos: u64,
    at: u64,
    window: Vec<u8>,
}

impl PartReader {
    pub fn new(dev: std::sync::Arc<Device>, path: &str, start: u64, len: u64) -> Self {
        PartReader {
            dev,
            path: path.to_string(),
            start,
            len,
            pos: 0,
            at: 0,
            window: Vec::new(),
        }
    }
}

impl Read for PartReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() || self.pos >= self.len {
            return Ok(0);
        }
        let in_window = self.pos >= self.at && self.pos < self.at + self.window.len() as u64;
        if !in_window {
            let want = buf.len().clamp(CHUNK, MAX_PART) as u64;
            let want = want.min(self.len - self.pos);
            let got = self
                .dev
                .read_range(&self.path, self.start + self.pos, want)
                .map_err(|e| io::Error::other(e.to_string()))?;
            if got.is_empty() {
                return Ok(0);
            }
            self.at = self.pos;
            self.window = got;
        }
        let from = (self.pos - self.at) as usize;
        let n = buf.len().min(self.window.len() - from);
        buf[..n].copy_from_slice(&self.window[from..from + n]);
        self.pos += n as u64;
        Ok(n)
    }
}

impl Seek for PartReader {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let next = match to {
            SeekFrom::Start(n) => Some(n),
            SeekFrom::End(d) => self.len.checked_add_signed(d),
            SeekFrom::Current(d) => self.pos.checked_add_signed(d),
        };
        let n = next.ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "seek before the start of the file",
            )
        })?;
        self.pos = n;
        Ok(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::rc::Rc;

    fn data(n: usize) -> Vec<u8> {
        (0..n).map(|i| (i * 7 % 251) as u8).collect()
    }

    /// A reader over `d` that serves at most `cap` bytes per fetch (a short read) and counts fetches.
    fn over(d: &[u8], chunk: usize, cap: usize) -> (RangeReader<'_>, Rc<Cell<u32>>) {
        let n = Rc::new(Cell::new(0));
        let c = n.clone();
        let r = RangeReader::with_chunk(
            Box::new(move |at, len| {
                c.set(c.get() + 1);
                let a = (at as usize).min(d.len());
                let b = (a + (len as usize).min(cap)).min(d.len());
                Ok(d[a..b].to_vec())
            }),
            d.len() as u64,
            chunk,
        );
        (r, n)
    }

    #[test]
    fn reads_everything_across_chunks() {
        let d = data(1000);
        let (mut r, _) = over(&d, 64, usize::MAX);
        let mut out = vec![];
        r.read_to_end(&mut out).unwrap();
        assert_eq!(out, d);
    }

    #[test]
    fn short_fetches_still_read_everything() {
        let d = data(1000);
        let (mut r, _) = over(&d, 64, 10);
        let mut out = vec![];
        r.read_to_end(&mut out).unwrap();
        assert_eq!(out, d);
    }

    #[test]
    fn seeks_and_reads_across_a_boundary() {
        let d = data(1000);
        let (mut r, _) = over(&d, 100, usize::MAX);
        r.seek(SeekFrom::Start(95)).unwrap();
        let mut b = [0u8; 10];
        r.read_exact(&mut b).unwrap();
        assert_eq!(b, d[95..105]);
        assert_eq!(r.seek(SeekFrom::End(-5)).unwrap(), 995);
        let mut tail = vec![];
        r.read_to_end(&mut tail).unwrap();
        assert_eq!(tail, d[995..]);
        assert_eq!(r.seek(SeekFrom::Current(-10)).unwrap(), 990);
        r.read_exact(&mut b).unwrap();
        assert_eq!(b, d[990..1000]);
    }

    #[test]
    fn reads_inside_the_window_dont_fetch_again() {
        let d = data(1000);
        let (mut r, n) = over(&d, 500, usize::MAX);
        let mut b = [0u8; 10];
        r.read_exact(&mut b).unwrap();
        r.seek(SeekFrom::Start(100)).unwrap();
        r.read_exact(&mut b).unwrap();
        assert_eq!(n.get(), 1);
        r.seek(SeekFrom::Start(600)).unwrap();
        r.read_exact(&mut b).unwrap();
        assert_eq!(n.get(), 2);
    }

    #[test]
    fn eof_and_bad_seeks() {
        let d = data(10);
        let (mut r, _) = over(&d, 4, usize::MAX);
        r.seek(SeekFrom::Start(10)).unwrap();
        assert_eq!(r.read(&mut [0u8; 4]).unwrap(), 0);
        r.seek(SeekFrom::Start(500)).unwrap();
        assert_eq!(r.read(&mut [0u8; 4]).unwrap(), 0);
        assert!(r.seek(SeekFrom::Current(-1000)).is_err());
        assert!(r.seek(SeekFrom::End(-11)).is_err());
        assert_eq!(r.read(&mut []).unwrap(), 0);
    }

    #[test]
    fn a_file_shorter_than_said_ends_cleanly() {
        let d = data(10);
        let mut r = RangeReader::with_chunk(Box::new(|_, _| Ok(vec![])), 50, 4);
        let _ = &d;
        assert_eq!(r.read(&mut [0u8; 4]).unwrap(), 0);
    }

    #[test]
    fn a_failed_fetch_is_an_error() {
        let mut r = RangeReader::new(Box::new(|_, _| Err(io::Error::other("gone"))), 50);
        assert!(r.read(&mut [0u8; 4]).is_err());
    }

    #[test]
    fn works_over_a_local_device() {
        let dir = std::env::temp_dir().join(format!("ferry-devreader-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("a.bin");
        let d = data(700_000);
        std::fs::write(&f, &d).unwrap();
        let dev = Device::new(Box::new(crate::local::Local));
        let p = crate::platform::app_path(&f);
        let mut r = DeviceReader::of(&dev, &p, d.len() as u64);
        let mut out = vec![];
        r.read_to_end(&mut out).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(out, d);
    }

    #[test]
    fn a_part_of_a_file_reads_as_a_file_of_its_own() {
        let dir = std::env::temp_dir().join(format!("ferry-partreader-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("a.bin");
        let d = data(700_000);
        std::fs::write(&f, &d).unwrap();
        let dev = std::sync::Arc::new(Device::new(Box::new(crate::local::Local)));
        let p = crate::platform::app_path(&f);
        let part = &d[1000..601_000];
        let mut r = PartReader::new(dev, &p, 1000, part.len() as u64);
        let mut out = vec![];
        r.read_to_end(&mut out).unwrap();
        assert_eq!(out, part);
        assert_eq!(r.seek(SeekFrom::End(-10)).unwrap(), part.len() as u64 - 10);
        let mut tail = vec![];
        r.read_to_end(&mut tail).unwrap();
        assert_eq!(tail, &part[part.len() - 10..]);
        r.seek(SeekFrom::Start(300_000)).unwrap();
        let mut b = [0u8; 5];
        r.read_exact(&mut b).unwrap();
        assert_eq!(b, part[300_000..300_005]);
        r.seek(SeekFrom::Start(part.len() as u64 + 5)).unwrap();
        assert_eq!(r.read(&mut b).unwrap(), 0);
        assert!(r.seek(SeekFrom::Current(-1_000_000)).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
