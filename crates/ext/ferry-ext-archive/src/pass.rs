//! Many of an archive's files unpacked in one go through it. `extract` reads a compressed
//! archive from its start for each file, so a thousand files take a thousand goes.

use crate::unpack::{Files, Rar, elsewhere, name_of};
use crate::{Format, ReadSeek, clean, file_name, seven_error, seven_reader, unless_panics};
use sevenz_rust2::EntryDecision;
use std::io::Read;
use std::path::Path;

pub use crate::unpack::Next;

/// Takes an archive's files as they're unpacked, in the archive's order.
pub trait Takes {
    /// The file `name` (as the listing calls it) of `size` bytes comes next.
    fn next(&mut self, name: &str, size: u64) -> Result<Next, String>;
    /// Some of the file taken.
    fn data(&mut self, bytes: &[u8]) -> Result<(), String>;
    /// The file taken is whole.
    fn done(&mut self) -> Result<(), String>;
}

/// Gives the files of the archive at `path` to `to`, until it stops or fails.
pub fn each(path: &Path, format: Format, to: &mut dyn Takes) -> Result<(), String> {
    if format != Format::Rar {
        return each_in(&mut crate::open(path)?, &file_name(path), format, to);
    }
    unless_panics(&file_name(path), || {
        Rar::open(path)?.each(None, &mut OfRar { to, taking: false })
    })
}

/// As `each`, from the archive `r` (named `archive`): a 7z or a tar. A RAR is unpacked only from
/// a file on the computer.
pub fn each_in(
    r: &mut dyn ReadSeek,
    archive: &str,
    format: Format,
    to: &mut dyn Takes,
) -> Result<(), String> {
    unless_panics(archive, || match format {
        Format::SevenZ => {
            let mut failed = None;
            seven_reader(r, archive)?
                .for_each_entries_with_decision(|e, rd| {
                    let name = clean(e.name(), false);
                    if e.is_directory() || name.is_empty() {
                        return Ok(EntryDecision::Continue);
                    }
                    Ok(match hand(&name, e.size(), rd, to) {
                        Ok(true) => EntryDecision::Continue,
                        Ok(false) => EntryDecision::Stop,
                        Err(e) => {
                            failed = Some(e);
                            EntryDecision::Stop
                        }
                    })
                })
                .map_err(|e| seven_error(archive, e))?;
            failed.map_or(Ok(()), Err)
        }
        Format::Tar | Format::TarGz | Format::TarBz2 | Format::TarZst => {
            crate::tar_each(r, archive, format, &mut |f, rd| {
                if f.dir {
                    return Ok(true);
                }
                hand(&f.name, f.size, rd, to)
            })
        }
        Format::Rar | Format::Iso | Format::Gz => {
            Err(format!("{archive} isn't unpacked in one go."))
        }
    })
}

/// Gives one file to `to`. False when it wants no more.
fn hand(name: &str, size: u64, r: &mut dyn Read, to: &mut dyn Takes) -> Result<bool, String> {
    match to.next(name, size)? {
        Next::Skip => return Ok(true),
        Next::Stop => return Ok(false),
        Next::Take => {}
    }
    let mut piece = vec![0; size.clamp(1, 256 * 1024) as usize];
    let mut got = 0u64;
    loop {
        // Read to its end, where its checksum is looked at.
        let n = r
            .read(&mut piece)
            .map_err(|e| format!("Couldn't unpack {name}: {e}"))?;
        if n == 0 {
            break;
        }
        got += n as u64;
        to.data(&piece[..n])?;
    }
    if got != size {
        return Err(format!(
            "Couldn't unpack {name}: the archive ends sooner than it says."
        ));
    }
    to.done()?;
    Ok(true)
}

struct OfRar<'a> {
    to: &'a mut dyn Takes,
    /// Whether the file being unpacked is one taken.
    taking: bool,
}

impl Files for OfRar<'_> {
    fn next(&mut self, e: &rarchive::Entry) -> Result<Next, String> {
        self.taking = false;
        if e.is_dir || elsewhere(e) {
            return Ok(Next::Skip);
        }
        let next = self.to.next(&name_of(e, false), e.size)?;
        self.taking = matches!(next, Next::Take);
        Ok(next)
    }

    fn data(&mut self, bytes: &[u8]) -> Result<(), String> {
        match self.taking && !bytes.is_empty() {
            true => self.to.data(bytes),
            false => Ok(()),
        }
    }

    fn done(&mut self, _: &rarchive::Entry) -> Result<(), String> {
        match std::mem::take(&mut self.taking) {
            true => self.to.done(),
            false => Ok(()),
        }
    }
}
