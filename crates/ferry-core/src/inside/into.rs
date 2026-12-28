//! Files and folders copied or moved into a ZIP from anywhere, moved about in it, and moved out
//! of it. However many there are, the ZIP is written anew once for them (`change`). What's
//! packed already, in this ZIP or another, is copied as it's packed, so a file locked with a
//! password stays locked.

use super::change::{Changed, Open, names, now, rewrite_whole};
use super::merge::place;
use super::split;
use crate::device::reader::RangeReader;
use crate::device::{DevError, Device, Result, basename, err};
use crate::files::pack::{side, zip_how};
use crate::preview::archive::packed;
use crate::transfer::{Item, Spooled};
use ferry_zip::{Directory, How, Packer, Piece, Zip};
use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::sync::atomic::{AtomicBool, Ordering};

/// What came of one item.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Went {
    Done,
    /// Resuming: it was there already.
    Already,
    Skipped(String),
    /// In a folder that was skipped, which says why.
    With,
}

/// How items go into a ZIP.
pub(crate) struct Into<'a> {
    /// Taken from where they are, when that's the same ZIP.
    pub moving: bool,
    pub replace: bool,
    pub resume: bool,
    /// Read what was packed back from the ZIP.
    pub verify: bool,
    /// A folder of this ZIP that goes too, once nothing is left in it.
    pub emptied: Option<&'a str>,
    pub stop: &'a AtomicBool,
    /// Told how far it is, from 0 to 1.
    pub far: &'a dyn Fn(f64),
    /// Told which item is next.
    pub next: &'a dyn Fn(usize),
}

/// What a ZIP has: its folders, named or not, and its files with their sizes.
pub(super) fn there(z: &Open) -> (HashSet<String>, HashMap<String, u64>) {
    let (mut dirs, mut files) = (HashSet::new(), HashMap::new());
    for (n, e) in z.names.iter().zip(z.zip.entries.iter()) {
        if e.is_dir() {
            dirs.insert(n.clone());
        } else {
            files.entry(n.clone()).or_insert(e.size);
        }
        dirs.extend(folders_of(n).map(str::to_string));
    }
    (dirs, files)
}

/// The folders `path` is in: "a" and "a/b" of "a/b/c".
pub(super) fn folders_of(path: &str) -> impl Iterator<Item = &str> {
    path.match_indices('/').map(|(i, _)| &path[..i])
}

/// Which items can go in, by what's there and what went in before them.
fn plan(
    items: &[Item],
    targets: &[String],
    dirs: &HashSet<String>,
    files: &HashMap<String, u64>,
    how: &Into,
) -> Vec<Went> {
    let skipped = |why: &str| Went::Skipped(why.to_string());
    let mut failed: Vec<String> = vec![];
    let mut new_dirs: HashSet<&str> = HashSet::new();
    let mut new_files: HashSet<&str> = HashSet::new();
    let mut plan = vec![];
    for (it, to) in items.iter().zip(targets) {
        if failed.iter().any(|f| it.from.starts_with(f.as_str())) {
            plan.push(Went::With);
            continue;
        }
        let is_dir = dirs.contains(to) || new_dirs.contains(to.as_str());
        let is_new = new_files.contains(to.as_str());
        let size = files.get(to);
        let went = if to.contains('\\') || super::clean(to) != to {
            skipped("A ZIP can't have a file of this name.")
        } else if it.dir {
            if size.is_some() || is_new {
                skipped("A file with that name is already there.")
            } else {
                Went::Done
            }
        } else if is_dir {
            skipped("A folder with that name is already there.")
        } else if is_new {
            skipped("Already there.")
        } else {
            let replace = how.replace || it.replace;
            match size {
                // The ZIP is written once, at the end: stopped before that, nothing was replaced.
                Some(n) if how.resume && *n == it.size && !replace => Went::Already,
                Some(_) if how.resume && !replace => {
                    skipped("A different file with this name is already there.")
                }
                Some(_) if !replace => skipped("Already there."),
                _ => Went::Done,
            }
        };
        match (&went, it.dir) {
            (Went::Done, true) => drop(new_dirs.insert(to)),
            (Went::Done, false) => drop(new_files.insert(to)),
            (_, true) => failed.push(format!("{}/", it.from)),
            _ => {}
        }
        plan.push(went);
    }
    plan
}

/// The folders of a ZIP being written anew, so none goes only because what was in it did.
struct Folders {
    had: HashSet<String>,
    has: HashSet<String>,
}

impl Folders {
    /// An entry was written.
    fn wrote(&mut self, name: &str, dir: bool) {
        self.has.extend(folders_of(name).map(str::to_string));
        if dir {
            self.has.insert(name.to_string());
        }
    }

    /// Names the folders left with nothing in them, but for those `leaving`.
    fn finish(mut self, z: &mut Open, leaving: &HashSet<String>) -> Result<()> {
        let mut bare: Vec<String> = self
            .had
            .iter()
            .filter(|d| !leaving.contains(*d) && !self.has.contains(*d))
            .cloned()
            .collect();
        // The deepest first: it holds the ones it's in.
        bare.sort_by(|a, b| (b.len(), b).cmp(&(a.len(), a)));
        for d in bare {
            if !self.has.contains(&d) {
                folder(z, &d)?;
                self.wrote(&d, true);
            }
        }
        Ok(())
    }
}

fn folder(z: &mut Open, name: &str) -> Result<()> {
    z.out
        .folder(name, Some(now()))
        .map_err(|e| DevError::Msg(format!("{name}: {e}")))
}

/// Of `wanted`, the folders nothing stays in: `stays` are the files that do.
fn leaving<'a>(
    dirs: &HashSet<String>,
    stays: impl Iterator<Item = &'a String>,
    wanted: &HashSet<&str>,
) -> HashSet<String> {
    let mut held: HashSet<&str> = HashSet::new();
    stays.for_each(|f| held.extend(folders_of(f)));
    for d in dirs.iter().filter(|d| !wanted.contains(d.as_str())) {
        held.extend(folders_of(d));
    }
    wanted
        .iter()
        .filter(|d| !held.contains(**d))
        .map(|d| d.to_string())
        .collect()
}

/// A ZIP that items are copied from as they're packed.
struct From<'a> {
    zip: Zip<RangeReader<'a>>,
    dir: Directory,
    by_name: HashMap<String, usize>,
}

impl<'a> From<'a> {
    fn open(dev: &'a Device, archive: &'a str) -> Result<From<'a>> {
        let bad = |e: ferry_zip::Error| {
            DevError::Msg(format!("Couldn't read {}: {e}", basename(archive)))
        };
        let size = dev
            .stat(archive)?
            .ok_or_else(|| DevError::Msg(format!("No such archive: {archive}")))?
            .size;
        let mut zip = Zip::open(RangeReader::of(dev, archive, size)).map_err(bad)?;
        let dir = zip.directory().map_err(bad)?;
        let mut by_name = HashMap::new();
        for (i, n) in names(&zip).into_iter().enumerate() {
            if !zip.entries[i].is_dir() {
                by_name.entry(n).or_insert(i);
            }
        }
        Ok(From { zip, dir, by_name })
    }
}

/// A file read as it's packed, counted, until `stop`.
struct Counted<'a, R> {
    from: R,
    count: Option<&'a dyn Fn(u64)>,
    stop: &'a AtomicBool,
}

impl<R: Read> Read for Counted<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.stop.load(Ordering::Relaxed) {
            return Err(std::io::Error::other("Stopped."));
        }
        let n = self.from.read(buf)?;
        if let Some(count) = self.count {
            count(n as u64);
        }
        Ok(n)
    }
}

/// Why a file wasn't packed.
enum Failed {
    /// Nothing of it was written, so the others can go on.
    Before(String),
    /// The new ZIP is no good.
    Midway(DevError),
}

/// A small file of this computer read and packed whole, on one of several threads. Or why not:
/// nothing of it was written.
fn pack_small(
    it: &Item,
    stop: &AtomicBool,
    p: &mut Packer,
) -> std::result::Result<(How, Piece), String> {
    if stop.load(Ordering::Relaxed) {
        return Err("Stopped.".into());
    }
    let name = basename(&it.from);
    let path = crate::platform::native(&it.from);
    let text = |e: std::io::Error| e.to_string();
    let was = std::fs::metadata(&path).map_err(text)?;
    let data = std::fs::read(&path).map_err(text)?;
    let is = std::fs::metadata(&path).map_err(text)?;
    if data.len() as u64 != was.len()
        || (is.len(), is.modified().ok()) != (was.len(), was.modified().ok())
    {
        return Err(changed(name));
    }
    let how = zip_how(name, was.len(), mtime(&was).unwrap_or(it.mtime));
    let piece = p.whole(data, how.deflate).map_err(text)?;
    Ok((how, piece))
}

fn changed(name: &str) -> String {
    format!("{name} changed while it was being copied. Try again.")
}

fn mtime(m: &std::fs::Metadata) -> Option<i64> {
    let since = m.modified().ok()?.duration_since(std::time::UNIX_EPOCH);
    Some(since.ok()?.as_secs() as i64)
}

/// Packs the file `it` of `a` as `to`, a block at a time on several threads.
fn pack(
    z: &mut Open,
    crew: &side::Crew,
    a: &Device,
    it: &Item,
    to: &str,
) -> std::result::Result<(), Failed> {
    let name = basename(&it.from);
    let count = z.count;
    let before = |e: std::io::Error| Failed::Before(e.to_string());
    let data = Spooled::of(a, &it.from, z.stop, &mut |n| count(n)).map_err(Failed::Before)?;
    let mut file = std::fs::File::open(&data.path).map_err(before)?;
    let was = file.metadata().map_err(before)?;
    let when = if data.temp { None } else { mtime(&was) };
    let how = zip_how(name, was.len(), when.unwrap_or(it.mtime));
    let bad = |e: std::io::Error| Failed::Midway(DevError::Msg(format!("{name}: {e}")));
    z.out.start(to, how).map_err(bad)?;
    let mut from = Counted {
        from: &mut file,
        // One brought here first was counted then.
        count: (!data.temp).then_some(count),
        stop: z.stop,
    };
    let mut n = 0;
    side::blocks(crew, &mut from, how.deflate, &mut |piece| {
        n += piece.size;
        z.out.write_piece(piece)
    })
    .map_err(bad)?;
    let is = std::fs::metadata(&data.path).map_err(bad)?;
    if n != was.len() || (is.len(), is.modified().ok()) != (was.len(), was.modified().ok()) {
        return Err(Failed::Midway(DevError::Msg(changed(name))));
    }
    Ok(())
}

/// Puts `items` of `a` in the ZIP that `to_dir` is a folder of, on `b`, in one go. `same` when
/// `a` and `b` are one device. What came of each item, and the change, if there was any; an
/// error leaves the ZIP as it was.
pub(crate) fn put_all(
    a: &Device,
    b: &Device,
    same: bool,
    to_dir: &str,
    items: &[Item],
    how: &Into,
) -> Result<(Option<Changed>, Vec<Went>)> {
    let (archive, into) = place(to_dir)?;
    let targets: Vec<String> = items
        .iter()
        .map(|it| split(&it.to).map_or(String::new(), |x| x.1.to_string()))
        .collect();
    // Where each item moved about in the ZIP is now.
    let own: Vec<Option<&str>> = items
        .iter()
        .map(|it| {
            split(&it.from)
                .filter(|(zip, _)| how.moving && same && *zip == archive)
                .map(|x| x.1)
        })
        .collect();
    let mut went = vec![];
    let mut packed_in: Vec<&str> = vec![];
    let nothing = Cell::new(false);
    let more = items.iter().map(|i| i.size).sum();
    let made = side::with(|crew| {
        rewrite_whole(b, archive, more, how.stop, how.far, |z| {
            let (dirs, files) = there(z);
            if !into.is_empty() && !dirs.contains(into) {
                return err(format!("Folder doesn't exist: {}", b.shown(to_dir)));
            }
            went = plan(items, &targets, &dirs, &files, how);
            let done = |went: &[Went], i: usize| went[i] == Went::Done;
            // Moved about in the ZIP: from where, to where.
            let (mut moved, mut wanted) = (HashMap::new(), HashSet::new());
            for (i, from) in own.iter().enumerate() {
                match from {
                    Some(from) if done(&went, i) && items[i].dir => drop(wanted.insert(*from)),
                    Some(from) if done(&went, i) => drop(moved.insert(*from, i)),
                    _ => {}
                }
            }
            wanted.extend(how.emptied);
            let stays = files.keys().filter(|f| !moved.contains_key(f.as_str()));
            let leaving = leaving(&dirs, stays, &wanted);
            let over: HashSet<&str> = (0..items.len())
                .filter(|&i| done(&went, i) && !items[i].dir)
                .map(|i| targets[i].as_str())
                .filter(|to| files.contains_key(*to))
                .collect();
            let mut kept = Folders {
                had: dirs.clone(),
                has: HashSet::new(),
            };
            let mut olds: HashMap<String, Vec<usize>> = HashMap::new();
            let mut seen = HashSet::new();
            for i in 0..z.names.len() {
                let name = z.names[i].clone();
                if z.zip.entries[i].is_dir() {
                    if !leaving.contains(&name) {
                        z.keep(i, None)?;
                        kept.wrote(&name, true);
                    }
                } else if let Some(&item) = moved.get(name.as_str()) {
                    // A name twice is read as the first, so the rest go.
                    if seen.insert(item) {
                        (how.next)(item);
                        z.keep(i, Some(&targets[item]))?;
                        kept.wrote(&targets[item], false);
                    }
                } else if over.contains(name.as_str()) {
                    olds.entry(name).or_default().push(i);
                } else {
                    z.keep(i, None)?;
                    kept.wrote(&name, false);
                }
            }
            // Small files of this computer are read and packed ahead of their turn.
            let several = items.iter().find(|it| !it.dir);
            let several = several.is_some_and(|it| side::takes_several(a, &it.from));
            let small: Vec<bool> = (0..items.len())
                .map(|i| {
                    let it = &items[i];
                    several
                        && done(&went, i)
                        && !it.dir
                        && own[i].is_none()
                        && side::is_small(a, &it.from, it.size)
                })
                .collect();
            let stop = how.stop;
            let jobs = items.iter().zip(&small).filter(|x| *x.1).map(|(it, _)| {
                let job = move |p: &mut Packer| pack_small(it, stop, p);
                (it.size, job)
            });
            let mut ahead = crew.ahead(jobs);
            let mut zips: HashMap<&str, From> = HashMap::new();
            let mut new_dirs: HashSet<&str> = HashSet::new();
            for (i, it) in items.iter().enumerate() {
                let to = targets[i].as_str();
                if !done(&went, i) {
                    continue;
                }
                if it.dir {
                    // A folder that leaves for its own place under another is new there.
                    if !dirs.contains(to) && new_dirs.insert(to) {
                        folder(z, to)?;
                        kept.wrote(to, true);
                    }
                    continue;
                }
                if own[i].is_some() {
                    continue;
                }
                (how.next)(i);
                let from = split(&it.from).filter(|x| !packed::only_read(x.0));
                let added = match from {
                    Some((zip, inner)) => {
                        let open = match zips.entry(zip) {
                            std::collections::hash_map::Entry::Occupied(e) => Ok(e.into_mut()),
                            std::collections::hash_map::Entry::Vacant(e) => {
                                From::open(a, zip).map(|f| e.insert(f))
                            }
                        };
                        match open {
                            Ok(f) => match f.by_name.get(inner) {
                                Some(&n) => {
                                    z.add(&mut f.zip, &f.dir, n, to).map_err(Failed::Midway)
                                }
                                None => Err(Failed::Before("It isn't there any more.".into())),
                            },
                            Err(e) => Err(Failed::Before(e.to_string())),
                        }
                    }
                    None if small[i] => match ahead.next() {
                        Ok((how, piece)) => {
                            let size = piece.size;
                            z.out
                                .add_piece(to, how, piece)
                                .map(|()| {
                                    (z.count)(size);
                                    packed_in.push(to);
                                })
                                .map_err(|e| {
                                    Failed::Midway(DevError::Msg(format!("{}: {e}", basename(to))))
                                })
                        }
                        Err(why) => Err(Failed::Before(why)),
                    },
                    None => pack(z, crew, a, it, to).map(|()| packed_in.push(to)),
                };
                match added {
                    Ok(()) => kept.wrote(to, false),
                    Err(Failed::Midway(e)) => return Err(e),
                    Err(Failed::Before(_)) if how.stop.load(Ordering::Relaxed) => {
                        return err("Stopped.");
                    }
                    Err(Failed::Before(why)) => {
                        went[i] = Went::Skipped(why);
                        // What it was to replace stays.
                        for i in olds.remove(to).unwrap_or_default() {
                            z.keep(i, None)?;
                            kept.wrote(to, false);
                        }
                    }
                }
            }
            let n = (0..items.len())
                .filter(|&i| done(&went, i) && !items[i].dir)
                .count();
            if n == 0 && new_dirs.is_empty() && leaving.is_empty() {
                nothing.set(true);
                return err("Nothing to change.");
            }
            kept.finish(z, &leaving)?;
            Ok(n)
        })
    });
    let changed = match made {
        Err(_) if nothing.get() => return Ok((None, went)),
        made => made?,
    };
    if how.verify && !packed_in.is_empty() {
        check(b, archive, &packed_in).map_err(|e| {
            DevError::Msg(format!(
                "{} didn't read back right ({e}). Nothing was removed; the ZIP as it was before \
                 is in Backups.",
                basename(archive)
            ))
        })?;
    }
    Ok((Some(changed), went))
}

/// Reads the files `inner` back, against their checksums.
fn check(dev: &Device, archive: &str, inner: &[&str]) -> std::result::Result<(), String> {
    let msg = |e: DevError| e.to_string();
    let mut f = From::open(dev, archive).map_err(msg)?;
    for name in inner {
        let bad = |e: &dyn std::fmt::Display| format!("{}: {e}", basename(name));
        let i = *f.by_name.get(*name).ok_or_else(|| bad(&"missing"))?;
        let mut from = f.zip.reader(i, None).map_err(|e| bad(&e))?;
        std::io::copy(&mut from, &mut std::io::sink()).map_err(|e| bad(&e))?;
    }
    Ok(())
}

/// Takes the files `files` out of the ZIP, copied elsewhere since it was at `version`, and those
/// of the folders `dirs` nothing is left in (all as paths in it).
pub(crate) fn take_moved(
    dev: &Device,
    archive: &str,
    version: &str,
    files: &HashSet<&str>,
    dirs: &HashSet<&str>,
    stop: &AtomicBool,
) -> Result<Changed> {
    rewrite_whole(dev, archive, 0, stop, &|_| {}, |z| {
        if dev.version(archive)?.as_deref() != Some(version) {
            return err("It changed meanwhile.");
        }
        let (had, all) = there(z);
        let stays = all.keys().filter(|f| !files.contains(f.as_str()));
        let leaving = leaving(&had, stays, dirs);
        let mut kept = Folders {
            had,
            has: HashSet::new(),
        };
        let mut n = 0;
        for i in 0..z.names.len() {
            let name = z.names[i].clone();
            let dir = z.zip.entries[i].is_dir();
            if dir && leaving.contains(&name) {
                continue;
            }
            if !dir && files.contains(name.as_str()) {
                n += 1;
                continue;
            }
            z.keep(i, None)?;
            kept.wrote(&name, dir);
        }
        kept.finish(z, &leaving)?;
        Ok(n)
    })
}
