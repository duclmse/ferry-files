//! A copy between two devices that stream (`Device::streams`), with no file on this computer: one
//! thread reads the original into a pipe of a few pieces, which the write takes as they come.

use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};

use crate::device::{DevError, Device, WriteResult};

/// How much a piece in the pipe holds, and how many it holds at once.
const PIECE: usize = 1 << 20;
const HELD: usize = 4;

type Piece = Result<Vec<u8>, String>;

/// The reading end's side of the pipe.
struct PipeOut {
    tx: SyncSender<Piece>,
    buf: Vec<u8>,
}

impl PipeOut {
    fn send(&mut self) -> std::io::Result<()> {
        if self.buf.is_empty() {
            return Ok(());
        }
        let piece = std::mem::replace(&mut self.buf, Vec::with_capacity(PIECE));
        self.tx
            .send(Ok(piece))
            .map_err(|_| std::io::Error::other("The copy stopped at the other end."))
    }
}

impl Write for PipeOut {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let n = buf.len().min(PIECE - self.buf.len());
        self.buf.extend_from_slice(&buf[..n]);
        if self.buf.len() == PIECE {
            self.send()?;
        }
        Ok(n)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.send()
    }
}

/// The writing end's side: fails, rather than ends, when the original couldn't be read whole, so
/// a file cut short is never taken for the copy. Hashes what passes, for `verify`.
struct PipeIn<'a> {
    rx: Receiver<Piece>,
    cur: Vec<u8>,
    at: usize,
    got: u64,
    size: u64,
    hash: blake3::Hasher,
    moved: &'a mut dyn FnMut(u64),
    stop: &'a AtomicBool,
}

impl Read for PipeIn<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        while self.at == self.cur.len() {
            if self.stop.load(Ordering::Relaxed) {
                return Err(std::io::Error::other("Cancelled."));
            }
            match self.rx.recv() {
                Ok(Ok(piece)) => {
                    self.cur = piece;
                    self.at = 0;
                }
                Ok(Err(e)) => return Err(std::io::Error::other(e)),
                Err(_) if self.got == self.size => return Ok(0),
                Err(_) => {
                    return Err(std::io::Error::other(format!(
                        "Got {} of the original's {} bytes.",
                        self.got, self.size
                    )));
                }
            }
        }
        let n = buf.len().min(self.cur.len() - self.at);
        buf[..n].copy_from_slice(&self.cur[self.at..self.at + n]);
        self.at += n;
        self.got += n as u64;
        if self.got > self.size {
            return Err(std::io::Error::other(format!(
                "The original is bigger than its {} bytes: it changed while it was copied.",
                self.size
            )));
        }
        self.hash.update(&buf[..n]);
        (self.moved)(n as u64);
        Ok(n)
    }
}

/// Copies `it.from` on `a` to `it.to` on `b`, two devices, refusing to write over a file there
/// when `create`. Gives the write's result and the hash of what was written.
pub(super) fn copy(
    a: &Device,
    b: &Device,
    it: &super::Item,
    create: bool,
    stop: &AtomicBool,
    moved: &mut dyn FnMut(u64),
) -> Result<(WriteResult, blake3::Hash), DevError> {
    let (from, to, size) = (it.from.as_str(), it.to.as_str(), it.size);
    let (tx, rx) = sync_channel::<Piece>(HELD);
    std::thread::scope(|sc| {
        let reader = sc.spawn(move || {
            let mut out = PipeOut {
                tx,
                buf: Vec::with_capacity(PIECE),
            };
            let read = a
                .read_into(from, &mut out, &mut |_| {}, stop)
                .and_then(|_| out.flush().map_err(crate::device::wrote));
            if let Err(e) = &read {
                let _ = out.tx.send(Err(e.to_string()));
            }
            read
        });
        let mut pipe = PipeIn {
            rx,
            cur: vec![],
            at: 0,
            got: 0,
            size,
            hash: blake3::Hasher::new(),
            moved,
            stop,
        };
        let written = b.write_reader(to, &mut pipe, size, None, create);
        let hash = pipe.hash.finalize();
        // The reader, waiting on a write that ended, sees the pipe closed.
        drop(pipe);
        let read = reader
            .join()
            .unwrap_or_else(|_| Err(DevError::Msg(format!("Couldn't read {from}."))));
        match (written, read) {
            (Err(e), _) => Err(e),
            (Ok(w), Ok(_)) => Ok((w, hash)),
            // Everything came, but the read then failed (a server that said the transfer broke):
            // a new copy goes, so it isn't taken for a finished one.
            (Ok(_), Err(e)) => {
                if create {
                    let _ = b.remove(to);
                }
                Err(e)
            }
        }
    })
}

/// A writer that only hashes, to check a streamed copy by reading it back.
pub(super) struct HashOut(pub blake3::Hasher);

impl Write for HashOut {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.update(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
