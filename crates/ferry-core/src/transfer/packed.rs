//! Files copied out of a compressed archive that isn't a ZIP (`.tar.gz`, 7z, RAR). Each read on its
//! own would go through the archive from its start, so one thread goes through it once and hands
//! the files on, unpacked, to those that write them.

use super::{Copied, Item, Run, Spooled, Tally, Told, TransferReport};
use crate::device::Device;
use crate::inside;
use crate::preview::archive::packed::{self, Takes};
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Sender, SyncSender, channel, sync_channel};
use std::sync::{Mutex, PoisonError};

/// A bigger file waits on the disk rather than in memory.
const HELD: u64 = 1 << 20;
/// How many files wait to be written.
const WAITING: usize = 64;

/// The files to copy out of one archive, by their places in the list.
pub(super) struct Pass {
    archive: String,
    size: u64,
    pub(super) which: Vec<usize>,
}

/// The archives that `items` has several files of and that are gone through once for them.
pub(super) fn passes(a: &Device, items: &[Item]) -> Vec<Pass> {
    let mut found: HashMap<&str, Vec<usize>> = HashMap::new();
    for (i, it) in items.iter().enumerate().filter(|(_, it)| !it.dir) {
        if let Some((archive, _)) = inside::split(&it.from)
            && packed::only_read(archive)
            && !inside::is_inside(&it.to)
        {
            found.entry(archive).or_default().push(i);
        }
    }
    let mut out: Vec<Pass> = found
        .into_iter()
        .filter(|(_, which)| which.len() > 1)
        .filter_map(|(archive, which)| {
            let size = a.stat(archive).ok()??.size;
            packed::in_one_go(a, archive, size).then(|| Pass {
                archive: archive.to_string(),
                size,
                which,
            })
        })
        .collect();
    out.sort_by_key(|p| p.which[0]);
    out
}

/// What takes the archive's files and hands on those wanted.
struct Hand<'a> {
    /// Those not come to yet, by their paths in the archive.
    wanted: HashMap<&'a str, (usize, u64)>,
    now: Option<(usize, Held)>,
    give: SyncSender<(usize, Given)>,
    tell: Sender<Told>,
    stop: &'a AtomicBool,
}

enum Held {
    Bytes(Vec<u8>),
    /// On the disk, and how many bytes were counted.
    File(Spooled, File, u64),
}

/// An unpacked file, and how many of its bytes were counted as they were unpacked.
pub(super) struct Given {
    pub(super) copied: Copied,
    pub(super) counted: u64,
}

pub(super) const STOPPED: &str = "Stopped.";

impl Takes for Hand<'_> {
    fn next(&mut self, name: &str, size: u64) -> Result<Option<bool>, String> {
        if self.stop.load(Ordering::Relaxed) {
            return Err(STOPPED.into());
        }
        if self.wanted.is_empty() {
            return Ok(None);
        }
        // The first of a name is the one the archive's folder shows.
        let Some((i, listed)) = self.wanted.remove(inside::clean(name)) else {
            return Ok(Some(false));
        };
        if listed != size {
            return Ok(Some(false));
        }
        let held = if size <= HELD {
            Held::Bytes(Vec::with_capacity(size as usize))
        } else {
            let s = Spooled::temp();
            let f = File::create_new(&s.path).map_err(|e| format!("{}: {e}", s.path.display()))?;
            Held::File(s, f, 0)
        };
        self.now = Some((i, held));
        Ok(Some(true))
    }

    fn data(&mut self, bytes: &[u8]) -> Result<(), String> {
        if self.stop.load(Ordering::Relaxed) {
            return Err(STOPPED.into());
        }
        match &mut self.now {
            Some((_, Held::Bytes(all))) => all.extend_from_slice(bytes),
            Some((_, Held::File(s, f, counted))) => {
                f.write_all(bytes)
                    .map_err(|e| format!("{}: {e}", s.path.display()))?;
                *counted += bytes.len() as u64;
                let _ = self.tell.send(Told::Read(bytes.len() as u64));
            }
            None => {}
        }
        Ok(())
    }

    fn done(&mut self) -> Result<(), String> {
        let Some((i, held)) = self.now.take() else {
            return Ok(());
        };
        let given = match held {
            Held::Bytes(all) => Given {
                copied: Copied::Bytes(all),
                counted: 0,
            },
            Held::File(s, _, counted) => Given {
                copied: Copied::File(s),
                counted,
            },
        };
        self.give.send((i, given)).map_err(|_| STOPPED.to_string())
    }
}

impl Run<'_> {
    /// Copies the files of `pass` at `which`, written on `threads` threads. Those that didn't
    /// come (the archive is damaged, or needs a password) are left to be read one at a time,
    /// which says what's wrong with each: their places in the list.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn pass(
        &self,
        pass: &Pass,
        which: &[usize],
        threads: usize,
        items: &[Item],
        t: &mut Tally,
        report: &mut TransferReport,
        emit: &impl Fn(super::Progress),
    ) -> Vec<usize> {
        let (give, given) = sync_channel(WAITING);
        let given = Mutex::new(given);
        let (tell, told) = channel();
        let mut hand = Hand {
            wanted: which
                .iter()
                .filter_map(|&i| Some((inside::split(&items[i].from)?.1, (i, items[i].size))))
                .collect(),
            now: None,
            give,
            tell: tell.clone(),
            stop: self.stop,
        };
        let handed = Mutex::new(HashSet::new());
        std::thread::scope(|s| {
            s.spawn(move || {
                // Why it failed is said by the files left, read one at a time.
                let _ = packed::each(self.a, &pass.archive, pass.size, &mut hand);
            });
            let next = || {
                let got = given
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .recv()
                    .ok();
                let (i, given) = got?;
                handed
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .insert(i);
                Some((i, Some(given)))
            };
            self.together(threads, items, &next, (tell, told), t, report, emit);
        });
        let handed = handed.into_inner().unwrap_or_else(PoisonError::into_inner);
        let left = which.iter().filter(|i| !handed.contains(i));
        left.copied().collect()
    }
}
