//! A RAR's files unpacked, with `rarchive`, which reads only files on the computer (and finds a
//! multi-part RAR's other parts beside the one given). What's in a RAR, and a file held as it is,
//! come from its headers (`rar`), through any reader; this is for the rest.

use crate::{Item, Listing, When, a_folder, clean, file_name, locked, not_in, password};
use rarchive::{Archive, Entry, Error, Sink};
use std::io::{Read, Write};
use std::path::Path;

/// The most memory a RAR may ask for to unpack: its biggest dictionary, 4 GB, and room beside it.
/// The fuzzer's runs have less.
const MOST_MEMORY: u64 = if cfg!(fuzzing) { 256 << 20 } else { 5 << 30 };

/// A RAR on the computer, its headers read.
pub(crate) struct Rar {
    name: String,
    a: Archive,
}

/// What to do with a file of an archive read in one go.
pub enum Next {
    Skip,
    Take,
    /// Nothing more is wanted: the rest isn't unpacked.
    Stop,
}

/// Takes a RAR's files as they're unpacked.
pub(crate) trait Files {
    fn next(&mut self, e: &Entry) -> Result<Next, String>;
    /// Some of the file taken; empty while one skipped is unpacked, as those after it need it.
    fn data(&mut self, bytes: &[u8]) -> Result<(), String>;
    /// The file taken is whole, and its checksum right.
    fn done(&mut self, e: &Entry) -> Result<(), String>;
}

impl Rar {
    pub(crate) fn open(path: &Path) -> Result<Rar, String> {
        let name = file_name(path);
        // rarchive reads ZIP and 7z too, by what the file starts with.
        let mut start = [0u8; 7];
        std::fs::File::open(path)
            .map_err(|e| format!("Couldn't open {name}: {e}"))?
            .read_exact(&mut start)
            .map_err(|_| error(&name, Error::NotArchive))?;
        if !start.starts_with(b"Rar!\x1a\x07") && !start.starts_with(b"RE~^") {
            return Err(error(&name, Error::NotArchive));
        }
        let a = Archive::open_with_password(path, password().as_deref())
            .map_err(|e| error(&name, e))?;
        // Sizes a damaged file makes up can add up past the biggest number.
        a.entries()
            .iter()
            .try_fold(0u64, |n, e| {
                n.checked_add(e.size)?.checked_add(e.packed_size)
            })
            .ok_or_else(|| format!("{name} is damaged (its files' sizes)."))?;
        Ok(Rar { name, a })
    }

    pub(crate) fn list(&self, max: usize) -> Listing {
        let mut l = Listing {
            items: Vec::new(),
            total: 0,
        };
        for e in self.a.entries() {
            let name = name_of(e, e.is_dir);
            if name.is_empty() {
                continue;
            }
            l.total += 1;
            if l.items.len() < max {
                l.items.push(Item {
                    name,
                    size: e.size,
                    packed: (!e.is_dir && !e.split_after).then_some(e.packed_size),
                    dir: e.is_dir,
                    changed: changed(e),
                    at: None,
                });
            }
        }
        l
    }

    /// How big the file `want` is, unpacked.
    pub(crate) fn size(&self, want: &str) -> Result<u64, String> {
        let e = self
            .a
            .entries()
            .iter()
            .find(|e| name_of(e, false) == want)
            .ok_or_else(|| not_in(want, crate::Format::Rar))?;
        if e.is_dir {
            return Err(a_folder(want));
        }
        if elsewhere(e) {
            return Err(a_link(want));
        }
        Ok(e.size)
    }

    /// The file `want`, which `size` found, written to `out`.
    pub(crate) fn file(&self, want: &str, out: &mut dyn Write) -> Result<(), String> {
        let mut one = One {
            want,
            out,
            done: false,
        };
        self.each(Some(want), &mut one)?;
        match one.done {
            true => Ok(()),
            false => Err(not_in(want, crate::Format::Rar)),
        }
    }

    /// The RAR's files, in order, given to `files`: every one, or up to `only`.
    pub(crate) fn each(&self, only: Option<&str>, files: &mut dyn Files) -> Result<(), String> {
        self.room(only)?;
        let mut s = Taking {
            files,
            stopped: false,
            failed: None,
        };
        let got = self.a.extract(&mut s);
        match (s.failed, s.stopped, got) {
            (Some(e), ..) => Err(e),
            (None, true, _) | (None, false, Ok(())) => Ok(()),
            (None, false, Err(e)) => Err(error(&self.name, e)),
        }
    }

    /// Whether there's memory to unpack `only`, or every file. A file names the size of its
    /// dictionary, and running out of memory would end the app.
    fn room(&self, only: Option<&str>) -> Result<(), String> {
        // Files compressed together share a dictionary, never bigger than all of them.
        let (mut most, mut size, mut dict, mut wanted) = (0, 0, 0, only.is_none());
        for e in self.a.entries().iter().filter(|e| !e.is_dir) {
            if !e.solid {
                (size, dict) = (0, 0);
                if only.is_some() {
                    if wanted {
                        break;
                    }
                    most = 0;
                }
            }
            size += e.size;
            dict = dict.max(e.dict_size);
            most = most.max(dict.min(size));
            wanted |= only.is_some_and(|w| name_of(e, false) == w);
        }
        // What rarchive keeps beside the dictionary is under this.
        let need = most + (16 << 20);
        let fits = need <= MOST_MEMORY
            && usize::try_from(need).is_ok_and(|n| Vec::<u8>::new().try_reserve_exact(n).is_ok());
        match fits {
            true => Ok(()),
            false => Err(format!(
                "{} needs {} MB of memory to unpack, more than there is.",
                self.name,
                crate::mb(need)
            )),
        }
    }
}

/// The name as the headers give it (`rar`): one of an old RAR, in a code page the RAR doesn't say,
/// has other characters in rarchive's.
pub(crate) fn name_of(e: &Entry, dir: bool) -> String {
    clean(&String::from_utf8_lossy(&e.raw_name), dir)
}

/// Whether the file's bytes aren't here: a link, or a file held once for several like it.
pub(crate) fn elsewhere(e: &Entry) -> bool {
    e.is_link && e.packed_size == 0
}

pub(crate) fn a_link(name: &str) -> String {
    format!("{name} is a link to another file in the RAR, which Ferry can't follow.")
}

fn changed(e: &Entry) -> When {
    match (e.mtime, e.dos_time) {
        (Some(t), _) => match t.duration_since(std::time::UNIX_EPOCH) {
            Ok(d) => When::Utc(d.as_secs() as i64),
            Err(d) => When::Utc(-(d.duration().as_secs() as i64)),
        },
        (None, Some(v)) => When::of_dos(v),
        (None, None) => When::Unknown,
    }
}

/// `e` about the RAR `name`, in words `asks_password` knows when it's locked.
fn error(name: &str, e: Error) -> String {
    match e {
        Error::NeedPassword | Error::BadPassword => locked(name),
        Error::NotArchive => format!("{name} isn't a RAR archive."),
        Error::OldFormat => {
            format!("{name} was made by RAR 1.4 or older, which Ferry can't read.")
        }
        // Its words for a part that isn't there (the version is pinned, and a test reads them).
        Error::Corrupt(w) | Error::Unsupported(w)
            if w.contains("missing") && w.contains("volume") =>
        {
            // The RAR of a program is unpacked from a copy of that part alone.
            if name.to_ascii_lowercase().ends_with(".exe") {
                return format!(
                    "{name} goes on in another part of the archive, which Ferry can't follow \
                     from a program (.exe)."
                );
            }
            format!(
                "{name} goes on in another part of the archive, which isn't beside it. Put all \
                 the parts in one folder."
            )
        }
        // No password opens it, so none is asked for.
        Error::Unsupported("encryption method" | "old RAR encryption") => format!(
            "{name} is locked in a way Ferry can't open, even with its password: RAR 1.5 and 2.0 \
             locked files that way."
        ),
        Error::Unsupported(w) => format!("{name} uses something Ferry can't read ({w})."),
        Error::Corrupt(w) => format!("{name} is damaged ({w})."),
        Error::BadChecksum(f) => format!("{name} is damaged ({f} doesn't match its checksum)."),
        Error::Io(e) => format!("Couldn't read {name}: {e}."),
    }
}

/// Passes a RAR's files on to a `Files`, and keeps why it stopped.
struct Taking<'a> {
    files: &'a mut dyn Files,
    stopped: bool,
    failed: Option<String>,
}

impl Taking<'_> {
    fn kept<T>(&mut self, got: Result<T, String>) -> std::io::Result<T> {
        got.map_err(|e| {
            self.failed = Some(e);
            std::io::Error::other("stopped")
        })
    }
}

impl Sink for Taking<'_> {
    fn begin(&mut self, e: &Entry) -> std::io::Result<bool> {
        let next = self.files.next(e);
        match self.kept(next)? {
            Next::Skip => Ok(false),
            Next::Take => Ok(true),
            Next::Stop => {
                self.stopped = true;
                Err(std::io::Error::other("stopped"))
            }
        }
    }

    fn data(&mut self, bytes: &[u8]) -> std::io::Result<()> {
        let got = self.files.data(bytes);
        self.kept(got)
    }

    fn end(&mut self, e: &Entry) -> std::io::Result<()> {
        // A folder is ended even when it was skipped.
        if e.is_dir {
            return Ok(());
        }
        let got = self.files.done(e);
        self.kept(got)
    }
}

/// One file of the RAR, written to `out`.
struct One<'a> {
    want: &'a str,
    out: &'a mut dyn Write,
    done: bool,
}

impl Files for One<'_> {
    fn next(&mut self, e: &Entry) -> Result<Next, String> {
        Ok(if self.done {
            Next::Stop
        } else if !e.is_dir && name_of(e, false) == self.want {
            Next::Take
        } else {
            Next::Skip
        })
    }

    fn data(&mut self, bytes: &[u8]) -> Result<(), String> {
        self.out
            .write_all(bytes)
            .map_err(|e| format!("Couldn't unpack {}: {e}", self.want))
    }

    fn done(&mut self, _: &Entry) -> Result<(), String> {
        self.done = true;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rars_headers_list_what_rarchive_lists() {
        let mut compared = 0;
        for dir in ["tests/data", "tests/data/packed"] {
            let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join(dir);
            for f in std::fs::read_dir(dir).unwrap() {
                let path = f.unwrap().path();
                // A part's headers give the files that start in it, and rarchive the set's.
                let name = file_name(&path);
                if !name.ends_with(".rar") || name.contains(".part") {
                    continue;
                }
                let file = &mut std::fs::File::open(&path).unwrap();
                let Ok(mut got) = crate::list_in(file, &name, crate::Format::Rar, 1000) else {
                    assert!(Rar::open(&path).is_err(), "{name}");
                    continue;
                };
                for i in &mut got.items {
                    i.at = None;
                    i.packed = i.packed.filter(|_| !i.dir);
                }
                assert_eq!(got, Rar::open(&path).unwrap().list(1000), "{name}");
                compared += 1;
            }
        }
        assert!(compared >= 14, "{compared}");
    }
}
