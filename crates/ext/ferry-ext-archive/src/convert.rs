//! An archive made a ZIP: every file and folder in it, in the same order, each file deflated
//! unless the archive held it as it is.

use sevenz_rust2::EntryDecision;
use std::fs::File;
use std::io::{Read, SeekFrom, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use ferry_zip::How;

use crate::unpack::{Files, Next, Rar, a_link, elsewhere, name_of};
use crate::{Format, ReadSeek, open};
use crate::{clean, file_name, gz_name, gz_reader, seven_error, tar_error, tar_reader};

/// The ZIP's name for the archive `name`: `.rar`, `.7z`, `.tar`, `.tar.gz`… made `.zip`, and a
/// comic book's `.cbr`, `.cb7` or `.cbt` made `.cbz`. The first part of a multi-part RAR
/// (`x.part1.rar`) names the whole (`x.zip`).
pub fn zip_name(name: &str) -> String {
    let lower = name.to_ascii_lowercase();
    let comic = [".cbr", ".cb7", ".cbt"].iter().any(|x| lower.ends_with(x));
    let cut = [
        ".tar.gz", ".tar.bz2", ".tar.zst", ".tgz", ".tbz2", ".tbz", ".tzst", ".tar", ".7z", ".cbr",
        ".cb7", ".cbt", ".rar", ".iso", ".gz",
    ]
    .iter()
    .find(|x| lower.ends_with(*x))
    .map_or(name.len(), |x| name.len() - x.len());
    let mut stem = &name[..cut];
    // "x.part1" or "x.part01" of "x.part1.rar".
    if let Some(at) = stem.to_ascii_lowercase().rfind(".part")
        && stem[at + 5..].bytes().all(|b| b.is_ascii_digit())
        && stem.len() > at + 5
    {
        stem = &stem[..at];
    }
    let stem = if stem.is_empty() { "archive" } else { stem };
    format!("{stem}.{}", if comic { "cbz" } else { "zip" })
}

const STOPPED: &str = "Stopped.";

/// The archive at `src` made a ZIP at `dst` (made or replaced). How many files are in it. Stops
/// between files once `stop` is set. Nothing is left at `dst` when it fails or stops.
pub fn to_zip(src: &Path, format: Format, dst: &Path, stop: &AtomicBool) -> Result<u64, String> {
    if format == Format::Rar {
        return rar_to_zip(src, dst, stop, &|_| {});
    }
    to_zip_in(&mut open(src)?, &file_name(src), format, dst, stop)
}

/// As `to_zip` for a RAR; `each` is told the size of each file once it's in the ZIP.
pub fn rar_to_zip(
    src: &Path,
    dst: &Path,
    stop: &AtomicBool,
    each: &dyn Fn(u64),
) -> Result<u64, String> {
    made(dst, |zip| {
        crate::unless_panics(&file_name(src), || {
            let mut into = IntoZip {
                zip,
                stop,
                each,
                name: String::new(),
                n: 0,
            };
            Rar::open(src)?.each(None, &mut into)?;
            Ok(into.n)
        })
    })
}

/// As `to_zip`, from the archive `r` (named `archive`), read as it goes: any but a RAR. A RAR
/// needs `to_zip`, as it's unpacked only from a file on the computer.
pub fn to_zip_in(
    r: &mut dyn ReadSeek,
    archive: &str,
    format: Format,
    dst: &Path,
    stop: &AtomicBool,
) -> Result<u64, String> {
    made(dst, |zip| match format {
        Format::Rar => Err(format!(
            "{archive} is a RAR: it's made a ZIP from a copy on the computer."
        )),
        Format::SevenZ => from_7z(r, archive, zip, stop),
        Format::Tar | Format::TarGz | Format::TarBz2 | Format::TarZst => {
            r.seek(SeekFrom::Start(0))
                .map_err(|e| format!("Couldn't read {archive}: {e}"))?;
            let tar = tar_reader(r, format).map_err(|e| tar_error(archive, e))?;
            from_tar(archive, tar, zip, stop)
        }
        Format::Iso => {
            let mut n = 0;
            for f in crate::iso::entries(r, archive)? {
                if stop.load(Ordering::Relaxed) {
                    return Err(STOPPED.into());
                }
                if f.name.is_empty() {
                    continue;
                }
                start(zip, &f.name, f.dir, false)?;
                if !f.dir {
                    copy(&mut f.reader(r)?, zip, &f.name)?;
                    n += 1;
                }
            }
            Ok(n)
        }
        Format::Gz => {
            let name = gz_name(archive);
            start(zip, &name, false, false)?;
            copy(&mut gz_reader(r, archive)?, zip, &name)?;
            Ok(1)
        }
    })
}

/// A ZIP made at `dst` by `fill`, or nothing left there.
fn made(dst: &Path, fill: impl FnOnce(&mut Zip) -> Result<u64, String>) -> Result<u64, String> {
    let got = (|| {
        let out =
            File::create(dst).map_err(|e| format!("Couldn't make {}: {e}", file_name(dst)))?;
        let mut zip = Zip::new(std::io::BufWriter::with_capacity(256 * 1024, out))
            .map_err(|e| e.to_string())?;
        let n = fill(&mut zip)?;
        let mut w = zip.finish().map_err(|e| e.to_string())?;
        w.flush().map_err(|e| e.to_string())?;
        Ok(n)
    })();
    if got.is_err() {
        let _ = std::fs::remove_file(dst);
    }
    got.map_err(|e: String| {
        if e == STOPPED {
            e
        } else {
            format!("Couldn't make the ZIP: {e}")
        }
    })
}

type Zip = ferry_zip::Writer<std::io::BufWriter<File>>;

fn start(zip: &mut Zip, name: &str, dir: bool, stored: bool) -> Result<(), String> {
    if dir {
        zip.folder(name, None)
    } else {
        let how = How {
            deflate: !stored,
            modified: None,
            // Its size isn't always known before it's unpacked.
            big: true,
            attributes: None,
        };
        zip.start(name, how)
    }
    .map_err(|e| format!("{name}: {e}"))
}

fn copy(r: &mut dyn Read, zip: &mut Zip, name: &str) -> Result<(), String> {
    std::io::copy(r, zip)
        .map(|_| ())
        .map_err(|e| format!("{name}: {e}"))
}

/// A RAR's files, put in a ZIP as they're unpacked.
struct IntoZip<'a> {
    zip: &'a mut Zip,
    stop: &'a AtomicBool,
    each: &'a dyn Fn(u64),
    /// The file being put in.
    name: String,
    n: u64,
}

impl Files for IntoZip<'_> {
    fn next(&mut self, e: &rarchive::Entry) -> Result<Next, String> {
        if self.stop.load(Ordering::Relaxed) {
            return Err(STOPPED.into());
        }
        let name = name_of(e, e.is_dir);
        // A link has nothing a ZIP can hold; a file held once for several like it does, and
        // isn't left out unsaid.
        if name.is_empty() || (elsewhere(e) && e.size == 0) {
            return Ok(Next::Skip);
        }
        if elsewhere(e) {
            return Err(a_link(&name));
        }
        start(self.zip, &name, e.is_dir, e.method == 0)?;
        if e.is_dir {
            return Ok(Next::Skip);
        }
        self.name = name;
        Ok(Next::Take)
    }

    fn data(&mut self, bytes: &[u8]) -> Result<(), String> {
        if self.stop.load(Ordering::Relaxed) {
            return Err(STOPPED.into());
        }
        self.zip
            .write_all(bytes)
            .map_err(|e| format!("{}: {e}", self.name))
    }

    fn done(&mut self, e: &rarchive::Entry) -> Result<(), String> {
        (self.each)(e.size);
        self.n += 1;
        Ok(())
    }
}

fn from_7z(
    r: &mut dyn ReadSeek,
    archive: &str,
    zip: &mut Zip,
    stop: &AtomicBool,
) -> Result<u64, String> {
    let mut r = sevenz_rust2::ArchiveReader::new(r, crate::seven_password())
        .map_err(|e| seven_error(archive, e))?;
    let mut n = 0;
    let mut failed = None;
    r.for_each_entries_with_decision(|e, rd| {
        if stop.load(Ordering::Relaxed) {
            failed = Some(STOPPED.to_string());
            return Ok(EntryDecision::Stop);
        }
        let dir = e.is_directory();
        let name = clean(e.name(), dir);
        if name.is_empty() {
            return Ok(EntryDecision::Continue);
        }
        let done = start(zip, &name, dir, false).and_then(|_| {
            if dir {
                return Ok(());
            }
            n += 1;
            copy(rd, zip, &name)
        });
        if let Err(e) = done {
            failed = Some(e);
            return Ok(EntryDecision::Stop);
        }
        Ok(EntryDecision::Continue)
    })
    .map_err(|e| seven_error(archive, e))?;
    match failed {
        Some(e) => Err(e),
        None => Ok(n),
    }
}

fn from_tar(
    archive: &str,
    r: Box<dyn Read + '_>,
    zip: &mut Zip,
    stop: &AtomicBool,
) -> Result<u64, String> {
    let mut n = 0;
    let mut a = tar::Archive::new(r);
    for e in a.entries().map_err(|e| tar_error(archive, e))? {
        if stop.load(Ordering::Relaxed) {
            return Err(STOPPED.into());
        }
        let mut e = e.map_err(|e| tar_error(archive, e))?;
        let kind = e.header().entry_type();
        // Links and devices have nothing a ZIP can hold.
        if !kind.is_dir() && !kind.is_file() {
            continue;
        }
        let name = clean(
            &e.path()
                .map_err(|e| tar_error(archive, e))?
                .to_string_lossy(),
            kind.is_dir(),
        );
        if name.is_empty() {
            continue;
        }
        start(zip, &name, kind.is_dir(), false)?;
        if kind.is_file() {
            copy(&mut e, zip, &name)?;
            n += 1;
        }
    }
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zip_names() {
        assert_eq!(zip_name("archive.tar.gz"), "archive.zip");
        assert_eq!(zip_name("archive.TAR.BZ2"), "archive.zip");
        assert_eq!(zip_name("a.tgz"), "a.zip");
        assert_eq!(zip_name("app.log.gz"), "app.log.zip");
        assert_eq!(zip_name("movie.part1.rar"), "movie.zip");
        assert_eq!(zip_name("movie.part01.rar"), "movie.zip");
        assert_eq!(zip_name("my.party.rar"), "my.party.zip");
        assert_eq!(zip_name("file.rar"), "file.zip");
        assert_eq!(zip_name("data.7z"), "data.zip");
        assert_eq!(zip_name("Comic 1.cbr"), "Comic 1.cbz");
        assert_eq!(zip_name("Comic.cb7"), "Comic.cbz");
        assert_eq!(zip_name(".rar"), "archive.zip");
    }
}
