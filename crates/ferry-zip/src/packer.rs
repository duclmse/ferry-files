//! Data deflated away from the zip it goes in, a piece at a time, so several threads can each do
//! some of it. There are no threads here: whoever has them gives each its `Packer`, and writes
//! the pieces in their order (`Writer::add_piece`, `Writer::write_piece`).

use crate::write::LEVEL;
use crc32fast::Hasher;
use flate2::{Compress, FlushCompress, Status};
use std::io;

/// How much of what came before a piece it can refer back to: deflate's window.
pub const WINDOW: usize = 32 * 1024;

/// Some of a file's data, or all of it, as it goes in a zip.
pub struct Piece {
    pub packed: Vec<u8>,
    /// How long it was before.
    pub size: u64,
    /// Deflated, or else as it is.
    pub deflated: bool,
    /// Its checksum, which `Hasher::combine` puts after another's.
    pub crc: Hasher,
}

impl Piece {
    /// `data` as it is.
    pub fn stored(data: Vec<u8>) -> Piece {
        Piece {
            size: data.len() as u64,
            deflated: false,
            crc: crc_of(&data),
            packed: data,
        }
    }
}

fn crc_of(data: &[u8]) -> Hasher {
    let mut crc = Hasher::new();
    crc.update(data);
    crc
}

/// Deflates pieces. Keep it from one to the next, as what it works in is 300 KB or so.
#[derive(Default)]
pub struct Packer {
    d: Option<Compress>,
}

impl Packer {
    /// `data` deflated so that it can follow the pieces before it: `before` is what they ended
    /// with (its last `WINDOW` bytes are used), and the `last` one ends the file's data.
    pub fn piece(&mut self, data: &[u8], before: &[u8], last: bool) -> io::Result<Piece> {
        let bad = |e: &dyn std::fmt::Display| io::Error::other(format!("can't deflate: {e}"));
        let d = self.d.get_or_insert_with(|| Compress::new(LEVEL, false));
        d.reset();
        if !before.is_empty() {
            d.set_dictionary(&before[before.len().saturating_sub(WINDOW)..])
                .map_err(|e| bad(&e))?;
        }
        // One that isn't the last ends on a whole byte, so the next can follow it.
        let flush = if last {
            FlushCompress::Finish
        } else {
            FlushCompress::Sync
        };
        let mut packed = Vec::with_capacity(data.len() / 2 + 1024);
        loop {
            let from = d.total_in() as usize;
            let status = d
                .compress_vec(&data[from..], &mut packed, flush)
                .map_err(|e| bad(&e))?;
            let room = packed.len() < packed.capacity();
            if status == Status::StreamEnd || !last && room && d.total_in() as usize == data.len() {
                break;
            }
            packed.reserve(packed.len().max(1024));
        }
        Ok(Piece {
            packed,
            size: data.len() as u64,
            deflated: true,
            crc: crc_of(data),
        })
    }

    /// The whole of a file, for `Writer::add_piece`: deflated when asked and that makes it
    /// smaller.
    pub fn whole(&mut self, data: Vec<u8>, deflate: bool) -> io::Result<Piece> {
        if deflate {
            let piece = self.piece(&data, &[], true)?;
            if piece.packed.len() < data.len() {
                return Ok(piece);
            }
        }
        Ok(Piece::stored(data))
    }
}
