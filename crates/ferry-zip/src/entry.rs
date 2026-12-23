//! An entry's data unpacked as it's read, a piece at a time.

use crate::crc::Crc;
use crate::crypt::Lock;
use crate::{Error, damaged};
use miniz_oxide::inflate::stream::{InflateState, inflate};
use miniz_oxide::{DataFormat, MZError, MZFlush, MZStatus};
use std::io::{self, Read};

/// How much packed data is read at once.
const PIECE: usize = 32 * 1024;

/// An entry being read: its data unpacked, and unlocked with the password. Only a piece of it is
/// in memory, whatever its size. Reading to the end checks its size and checksum (and, for AES,
/// its code): the last read fails when they're wrong, so what was read before isn't to be kept.
/// Reading part of it checks nothing.
pub struct EntryReader<'a, R> {
    packed: Packed<'a, R>,
    inflater: Option<Inflater>,
    size: u64,
    left: u64,
    crc: Crc,
    /// None for an entry that has none (AES's AE-2).
    want_crc: Option<u32>,
    done: bool,
}

impl<'a, R: Read> EntryReader<'a, R> {
    /// Reads from `src`, which is at the data's start; `packed` bytes of it are the data.
    pub(crate) fn new(
        src: &'a mut R,
        lock: Lock,
        packed: u64,
        deflated: bool,
        size: u64,
        want_crc: Option<u32>,
    ) -> EntryReader<'a, R> {
        EntryReader {
            packed: Packed {
                src,
                left: packed,
                lock,
            },
            inflater: deflated.then(Inflater::new),
            size,
            left: size,
            crc: Crc::new(),
            want_crc,
            done: false,
        }
    }

    /// The entry's size unpacked, as its zip's directory says.
    pub fn size(&self) -> u64 {
        self.size
    }

    fn step(&mut self, buf: &mut [u8]) -> Result<usize, io::Error> {
        let n = match &mut self.inflater {
            None => self.packed.read(buf)?,
            Some(f) => f.read(&mut self.packed, buf)?,
        };
        if n as u64 > self.left || (n == 0 && self.left > 0) {
            return Err(damaged("an entry unpacks to another size than its directory says").into());
        }
        if n > 0 {
            self.left -= n as u64;
            self.crc.update(&buf[..n]);
            return Ok(n);
        }
        // The end. Anything packed after deflate's own end still counts for AES's code.
        let mut rest = [0; 512];
        while self.packed.read(&mut rest)? > 0 {}
        self.packed.lock.finish(self.packed.src)?;
        if self.want_crc.is_some_and(|c| c != self.crc.sum()) {
            return Err(damaged("an entry's data doesn't match its checksum").into());
        }
        self.done = true;
        Ok(0)
    }
}

impl<R: Read> Read for EntryReader<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.done || buf.is_empty() {
            return Ok(0);
        }
        self.step(buf).map_err(|e| match Error::of(&e) {
            Some(Error::Damaged(_)) if self.packed.lock.weak() => Error::WrongPassword.into(),
            _ => e,
        })
    }
}

/// An entry's data as it's packed, unlocked.
struct Packed<'a, R> {
    src: &'a mut R,
    left: u64,
    lock: Lock,
}

impl<R: Read> Read for Packed<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let want = (buf.len() as u64).min(self.left) as usize;
        if want == 0 {
            return Ok(0);
        }
        let n = self.src.read(&mut buf[..want])?;
        if n == 0 {
            return Err(damaged("the file ends within an entry").into());
        }
        self.left -= n as u64;
        self.lock.undo(&mut buf[..n]);
        Ok(n)
    }
}

/// Inflates what it reads, through deflate's 32 KB window.
struct Inflater {
    state: Box<InflateState>,
    buf: Box<[u8]>,
    /// The part of `buf` not inflated yet.
    at: usize,
    len: usize,
    done: bool,
}

impl Inflater {
    fn new() -> Inflater {
        Inflater {
            state: InflateState::new_boxed(DataFormat::Raw),
            buf: vec![0; PIECE].into_boxed_slice(),
            at: 0,
            len: 0,
            done: false,
        }
    }

    fn read<R: Read>(&mut self, src: &mut Packed<R>, out: &mut [u8]) -> io::Result<usize> {
        while !self.done {
            if self.at == self.len && src.left > 0 {
                self.len = src.read(&mut self.buf)?;
                self.at = 0;
            }
            let r = inflate(
                &mut self.state,
                &self.buf[self.at..self.len],
                out,
                MZFlush::None,
            );
            self.at += r.bytes_consumed;
            match r.status {
                Ok(MZStatus::StreamEnd) => self.done = true,
                // `Buf`: it needs more than it was given. It isn't there when nothing moved.
                Ok(_) | Err(MZError::Buf)
                    if r.bytes_written > 0
                        || r.bytes_consumed > 0
                        || (self.at == self.len && src.left > 0) => {}
                _ => return Err(damaged("an entry's data can't be unpacked").into()),
            }
            if r.bytes_written > 0 {
                return Ok(r.bytes_written);
            }
        }
        Ok(0)
    }
}
