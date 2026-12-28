//! Packing on all of the processor's cores: threads that take jobs (`with`), small files packed
//! whole ahead of their turn (`Crew::ahead`), and a big one cut into blocks (`blocks`). What
//! they make is written in order by the thread that asked, and only so much of it waits in
//! memory.
//!
//! A block refers back to the 32 KB before it and ends on a whole byte, as pigz has it, so the
//! blocks one after another are one deflated file that any program reads.

use crate::device::Device;
use ferry_zip::{Packer, Piece};
use std::collections::VecDeque;
use std::io::{self, Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Mutex, PoisonError};

/// How much of a big file is packed at once. Smaller ones take more room for their ends.
const BLOCK: usize = 1 << 20;
/// Files up to this size are held whole.
const SMALL: u64 = 4 << 20;
/// How much of small files is read ahead, and how many of them.
const AHEAD: u64 = 64 << 20;
const AHEAD_FILES: usize = 512;
/// A thread takes this many files at once, unless they come to so many bytes before that: handing
/// each over takes about as long as packing a very small one.
const TOGETHER: usize = 16;
const TOGETHER_BYTES: u64 = 256 << 10;

type Job<'e> = Box<dyn FnOnce(&mut Packer) + Send + 'e>;

/// The threads, which take jobs in the order they're given.
pub(crate) struct Crew<'e> {
    jobs: Sender<Job<'e>>,
}

pub(crate) fn threads() -> usize {
    std::thread::available_parallelism().map_or(1, |n| n.get())
}

/// Runs `f` with the threads, which end with it. Jobs not started by then are dropped.
pub(crate) fn with<'e, T>(f: impl FnOnce(&Crew<'e>) -> T) -> T {
    let (jobs, todo) = channel::<Job<'e>>();
    let todo = Mutex::new(todo);
    let over = AtomicBool::new(false);
    std::thread::scope(|s| {
        for _ in 0..threads() {
            s.spawn(|| {
                let mut packer = Packer::default();
                loop {
                    let job = todo.lock().unwrap_or_else(PoisonError::into_inner).recv();
                    match job {
                        Ok(_) if over.load(Ordering::Relaxed) => {}
                        Ok(job) => job(&mut packer),
                        Err(_) => return,
                    }
                }
            });
        }
        let crew = Crew { jobs };
        let made = f(&crew);
        over.store(true, Ordering::Relaxed);
        made
    })
}

impl<'e> Crew<'e> {
    fn ask<T: Send + 'e>(&self, job: impl FnOnce(&mut Packer) -> T + Send + 'e) -> Receiver<T> {
        let (tell, told) = channel();
        let job = Box::new(move |p: &mut Packer| drop(tell.send(job(p))));
        // The threads are there for as long as the crew is.
        let _ = self.jobs.send(job);
        told
    }

    /// Has `jobs` done ahead of `Ahead::next`, which gives what each made, in order. Each comes
    /// with how many bytes it reads.
    pub(crate) fn ahead<T, J, I>(&self, jobs: I) -> Ahead<'_, 'e, T, I>
    where
        T: Send + 'e,
        J: FnOnce(&mut Packer) -> Result<T, String> + Send + 'e,
        I: Iterator<Item = (u64, J)>,
    {
        Ahead {
            crew: self,
            jobs,
            waiting: VecDeque::new(),
            files: 0,
            held: 0,
            made: VecDeque::new(),
        }
    }
}

/// What came of the files a thread took together.
type Made<T> = Vec<Result<T, String>>;

pub(crate) struct Ahead<'c, 'e, T, I> {
    crew: &'c Crew<'e>,
    jobs: I,
    /// Those done together, with how many bytes they read.
    waiting: VecDeque<(u64, Receiver<Made<T>>)>,
    /// How many files, and bytes, those waiting read.
    files: usize,
    held: u64,
    /// What came of the last ones taken.
    made: VecDeque<Result<T, String>>,
}

impl<'e, T, J, I> Ahead<'_, 'e, T, I>
where
    T: Send + 'e,
    J: FnOnce(&mut Packer) -> Result<T, String> + Send + 'e,
    I: Iterator<Item = (u64, J)>,
{
    /// What the next job made. Called once for each, no more.
    pub(crate) fn next(&mut self) -> Result<T, String> {
        if let Some(made) = self.made.pop_front() {
            return made;
        }
        while self.files < AHEAD_FILES && self.held < AHEAD {
            let (mut some, mut bytes) = (vec![], 0);
            while some.len() < TOGETHER && bytes < TOGETHER_BYTES {
                let Some((size, job)) = self.jobs.next() else {
                    break;
                };
                bytes += size;
                some.push(job);
            }
            if some.is_empty() {
                break;
            }
            self.files += some.len();
            self.held += bytes;
            let all = move |p: &mut Packer| some.into_iter().map(|job| job(p)).collect();
            self.waiting.push_back((bytes, self.crew.ask(all)));
        }
        let gone = || "a thread packing it ended".to_string();
        let (bytes, told) = self.waiting.pop_front().ok_or_else(gone)?;
        self.made = told.recv().map_err(|_| gone())?.into();
        self.files -= self.made.len();
        self.held -= bytes;
        self.made.pop_front().ok_or_else(gone)?
    }
}

/// Whether the disk `path` is on reads several files at once well.
pub(crate) fn takes_several(d: &Device, path: &str) -> bool {
    d.kind() == "pc" && crate::platform::copy_threads(&[path.to_string()]) > 1
}

/// Whether the file at `path`, of `size` bytes, is one to read and pack whole.
pub(crate) fn is_small(d: &Device, path: &str, size: u64) -> bool {
    size <= SMALL && d.kind() == "pc" && !crate::inside::is_inside(path)
}

/// Blocks being packed, given back in order.
struct Blocks<'c, 'e> {
    crew: &'c Crew<'e>,
    deflate: bool,
    /// The end of the block last given.
    before: Vec<u8>,
    waiting: VecDeque<Receiver<io::Result<Piece>>>,
}

impl<'c, 'e> Blocks<'c, 'e> {
    fn new(crew: &'c Crew<'e>, deflate: bool) -> Blocks<'c, 'e> {
        Blocks {
            crew,
            deflate,
            before: vec![],
            waiting: VecDeque::new(),
        }
    }

    /// Has `data` packed, and passes on the blocks before it that are due; all, with the `last`.
    fn give(
        &mut self,
        data: Vec<u8>,
        last: bool,
        write: &mut dyn FnMut(&Piece) -> io::Result<()>,
    ) -> io::Result<()> {
        let told = if self.deflate {
            let end = data[data.len().saturating_sub(ferry_zip::WINDOW)..].to_vec();
            let before = std::mem::replace(&mut self.before, end);
            self.crew.ask(move |p| p.piece(&data, &before, last))
        } else {
            self.crew.ask(move |_| Ok(Piece::stored(data)))
        };
        self.waiting.push_back(told);
        while self.waiting.len() > 2 * threads() || last {
            let Some(told) = self.waiting.pop_front() else {
                break;
            };
            let gone = |_| io::Error::other("a thread packing it ended");
            write(&told.recv().map_err(gone)??)?;
        }
        Ok(())
    }
}

/// Packs all `from` gives in blocks, and passes them on in order.
pub(crate) fn blocks(
    crew: &Crew,
    mut from: impl Read,
    deflate: bool,
    write: &mut dyn FnMut(&Piece) -> io::Result<()>,
) -> io::Result<()> {
    let mut block = || {
        let mut data = Vec::with_capacity(BLOCK);
        from.by_ref().take(BLOCK as u64).read_to_end(&mut data)?;
        Ok::<_, io::Error>(data)
    };
    let mut blocks = Blocks::new(crew, deflate);
    let mut data = block()?;
    loop {
        // Which is the last is known by there being nothing after it.
        let next = if data.len() < BLOCK { vec![] } else { block()? };
        let last = next.is_empty();
        blocks.give(data, last, write)?;
        if last {
            return Ok(());
        }
        data = next;
    }
}

/// A gzip file written to `out`, packed in blocks.
pub(crate) struct Gzip<'c, 'e, W> {
    out: W,
    blocks: Blocks<'c, 'e>,
    data: Vec<u8>,
    /// The checksum and size of what was written, for its end.
    crc: crc32fast::Hasher,
    size: u32,
}

impl<'c, 'e, W: Write> Gzip<'c, 'e, W> {
    pub(crate) fn new(crew: &'c Crew<'e>, mut out: W) -> io::Result<Gzip<'c, 'e, W>> {
        // Deflated, with no name or date, made on an unnamed system: as flate2 writes it.
        out.write_all(&[0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 0, 0xff])?;
        Ok(Gzip {
            out,
            blocks: Blocks::new(crew, true),
            data: Vec::with_capacity(BLOCK),
            crc: crc32fast::Hasher::new(),
            size: 0,
        })
    }

    fn give(&mut self, last: bool) -> io::Result<()> {
        let room = if last { 0 } else { BLOCK };
        let data = std::mem::replace(&mut self.data, Vec::with_capacity(room));
        self.blocks.give(data, last, &mut |piece| {
            self.crc.combine(&piece.crc);
            // The size is told in 32 bits, whatever it is.
            self.size = self.size.wrapping_add(piece.size as u32);
            self.out.write_all(&piece.packed)
        })
    }

    pub(crate) fn finish(mut self) -> io::Result<W> {
        self.give(true)?;
        self.out.write_all(&self.crc.finalize().to_le_bytes())?;
        self.out.write_all(&self.size.to_le_bytes())?;
        Ok(self.out)
    }
}

impl<W: Write> Write for Gzip<'_, '_, W> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        if self.data.len() == BLOCK {
            self.give(false)?;
        }
        let n = data.len().min(BLOCK - self.data.len());
        self.data.extend_from_slice(&data[..n]);
        Ok(n)
    }

    /// The blocks go out as they're done, and all at the end.
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
