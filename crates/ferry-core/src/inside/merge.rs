//! Another archive's files added to a ZIP: what there is to choose from (`picks`), and adding
//! what was chosen (`merge`). A ZIP's are copied as they're packed; any other archive is made a
//! ZIP on the computer first.

use super::change::{Changed, names, rewrite_whole};
use super::into::{folders_of, there};
use super::{Tree, can_change, opened, split};
use crate::device::reader::RangeReader;
use crate::device::{DevError, Device, basename, err};
use crate::files::pack::pack_tmp;
use crate::preview::archive::packed;
use ferry_zip::Zip;
use std::collections::HashSet;
use std::io::{BufReader, Read, Seek};
use std::sync::atomic::AtomicBool;

/// How something of the other archive goes with what's in the ZIP.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    /// Nothing is there by that name (or, for a folder, a folder is: they become one).
    New,
    /// A file of the same contents is there.
    Same,
    /// Another file is there, which this one would replace.
    Replaces,
    /// It can't be added: a folder is there by a file's name, or a file by a folder's.
    Blocked,
}

/// A file or folder that can be added.
#[derive(Clone, Debug, PartialEq)]
pub struct Pick {
    /// Its path in the archive it's from.
    pub path: String,
    pub name: String,
    pub depth: usize,
    pub dir: bool,
    pub size: u64,
    pub state: State,
    pub on: bool,
    /// One past the last item under it, in `Picks::items`.
    pub end: usize,
}

/// The tree to choose from: each folder before what's in it. A folder is on when all in it that
/// can be added is.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Picks {
    pub items: Vec<Pick>,
}

impl Picks {
    /// `from`'s files as they'd go into the folder `into` of `to`. What's new is on.
    fn of(from: &Tree, to: &Tree, into: &str) -> Picks {
        let mut picks = Picks::default();
        picks.folder(from, to, into, "", 0, false);
        picks.follow();
        picks
    }

    fn folder(&mut self, from: &Tree, to: &Tree, into: &str, dir: &str, depth: usize, no: bool) {
        let mut items: Vec<_> = from.dirs.get(dir).into_iter().flatten().collect();
        items.sort_by_cached_key(|i| (!i.dir, i.name.to_lowercase(), i.name.clone()));
        for i in items {
            let path = under(dir, &i.name);
            let there = to.all.get(&under(into, &path));
            let checksum = |i: &super::Item| {
                let mark = i.mark.as_deref()?;
                Some((mark.split('-').next()?.to_string(), i.size))
            };
            let state = match there {
                _ if no => State::Blocked,
                Some(t) if t.dir != i.dir => State::Blocked,
                Some(t) if !i.dir && checksum(i).is_some() && checksum(i) == checksum(t) => {
                    State::Same
                }
                Some(_) if !i.dir => State::Replaces,
                _ => State::New,
            };
            let at = self.items.len();
            self.items.push(Pick {
                path: path.clone(),
                name: i.name.clone(),
                depth,
                dir: i.dir,
                size: i.size,
                state,
                on: state == State::New,
                end: 0,
            });
            if i.dir {
                self.folder(from, to, into, &path, depth + 1, state == State::Blocked);
            }
            self.items[at].end = self.items.len();
        }
    }

    /// Turns `i`, and all in it that can be added, on or off.
    pub fn set(&mut self, i: usize, on: bool) {
        let Some(end) = self.items.get(i).map(|p| p.end) else {
            return;
        };
        for p in &mut self.items[i..end] {
            p.on = on && p.state != State::Blocked;
        }
        self.follow();
    }

    pub fn set_all(&mut self, on: bool) {
        for p in &mut self.items {
            p.on = on && p.state != State::Blocked;
        }
        self.follow();
    }

    /// Each folder with something in it follows that; the deepest first.
    fn follow(&mut self) {
        for i in (0..self.items.len()).rev() {
            if self.items[i].dir && self.items[i].end > i + 1 {
                let all = self.items[i + 1..self.items[i].end]
                    .iter()
                    .filter(|p| p.state != State::Blocked);
                let mut any = false;
                let on = all.inspect(|_| any = true).all(|p| p.on);
                self.items[i].on = any && on;
            }
        }
    }

    /// Whether some of what's in folder `i` is on, but not all.
    pub fn partly(&self, i: usize) -> bool {
        self.items
            .get(i)
            .is_some_and(|p| !p.on && self.items[i + 1..p.end.max(i + 1)].iter().any(|p| p.on))
    }

    /// How many files are on, their bytes, and how many go over one in the ZIP.
    pub fn chosen(&self) -> (usize, u64, usize) {
        let on = self.items.iter().filter(|p| p.on && !p.dir);
        on.fold((0, 0, 0), |(n, size, over), p| {
            let replaces = matches!(p.state, State::Replaces | State::Same);
            (n + 1, size + p.size, over + usize::from(replaces))
        })
    }

    /// The paths that are on, for `merge`.
    pub fn paths(&self) -> Vec<String> {
        let on = self.items.iter().filter(|p| p.on);
        on.map(|p| p.path.clone()).collect()
    }
}

fn under(folder: &str, path: &str) -> String {
    match folder {
        "" => path.to_string(),
        f => format!("{f}/{path}"),
    }
}

/// The ZIP and the folder in it that `folder` is ("/a/b.zip!/docs").
pub(super) fn place(folder: &str) -> crate::device::Result<(&str, &str)> {
    if !can_change(folder) {
        return err("Files can only be added to a ZIP.");
    }
    split(folder).ok_or_else(|| DevError::Msg(format!("{folder} isn't in an archive.")))
}

/// What the archive at `from_path` on `from` has to add to `folder`, a ZIP's top
/// ("/a/b.zip!") or a folder in it, on `dev`.
pub fn picks(
    dev: &Device,
    folder: &str,
    from: &Device,
    from_path: &str,
) -> crate::device::Result<Picks> {
    let (archive, into) = place(folder)?;
    if dev.key() == from.key() && archive == from_path {
        return err("That's the same archive.");
    }
    let (_, to) = opened(dev, archive)?;
    let (_, tree) = opened(from, from_path)?;
    Ok(Picks::of(&tree, &to, into))
}

/// Adds `chosen` (`Picks::paths`) of the archive at `from_path` on `from` to `folder`, as
/// `picks` takes it. One over a file of the same name replaces it.
pub fn merge(
    dev: &Device,
    folder: &str,
    from: &Device,
    from_path: &str,
    chosen: &[String],
    stop: &AtomicBool,
    far: &dyn Fn(f64),
) -> crate::device::Result<Changed> {
    let (archive, into) = place(folder)?;
    if dev.key() == from.key() && archive == from_path {
        return err("That's the same archive.");
    }
    let name = basename(from_path);
    let bad = |e: ferry_zip::Error| DevError::Msg(format!("Couldn't read {name}: {e}"));
    let size = from
        .stat(from_path)?
        .filter(|e| !e.dir)
        .ok_or_else(|| DevError::Msg(format!("No such archive: {from_path}")))?
        .size;
    let chosen: HashSet<&str> = chosen.iter().map(String::as_str).collect();
    if !packed::reads(from, from_path, size) {
        let mut zip = Zip::open(RangeReader::of(from, from_path, size)).map_err(bad)?;
        return add(dev, archive, into, &mut zip, &chosen, stop, far);
    }
    let tmp = pack_tmp("merge");
    // Unpacking it is most of the work.
    let made = packed::zip_at(from, from_path, size, &tmp, stop, &|f| far(f * 0.8))
        .map_err(DevError::Msg)
        .and_then(|_| {
            let io = |e: std::io::Error| DevError::Msg(format!("{}: {e}", tmp.display()));
            let file = std::fs::File::open(&tmp).map_err(io)?;
            let mut zip = Zip::open(BufReader::new(file)).map_err(bad)?;
            let far = |f| far(0.8 + f * 0.2);
            add(dev, archive, into, &mut zip, &chosen, stop, &far)
        });
    let _ = std::fs::remove_file(&tmp);
    made
}

fn add<R: Read + Seek>(
    dev: &Device,
    archive: &str,
    into: &str,
    from: &mut Zip<R>,
    chosen: &HashSet<&str>,
    stop: &AtomicBool,
    far: &dyn Fn(f64),
) -> crate::device::Result<Changed> {
    let bad = |e: ferry_zip::Error| DevError::Msg(e.to_string());
    let dir = from.directory().map_err(bad)?;
    // (entry, its path in the ZIP it goes to); a name twice counts once, as it's read.
    let mut seen = HashSet::new();
    let new: Vec<(usize, String)> = names(from)
        .into_iter()
        .enumerate()
        .filter(|(_, n)| chosen.contains(n.as_str()) && seen.insert(n.clone()))
        .map(|(i, n)| (i, under(into, &n)))
        .collect();
    if new.is_empty() {
        return err("Nothing was chosen to add.");
    }
    let more = new.iter().map(|(i, _)| from.entries[*i].packed).sum();
    rewrite_whole(dev, archive, more, stop, far, |z| {
        let (dirs, files) = there(z);
        for (i, to) in &new {
            let is_dir = from.entries[*i].is_dir();
            let clash = if is_dir {
                files.contains_key(to)
            } else {
                dirs.contains(to)
            };
            if clash || folders_of(to).any(|f| files.contains_key(f)) {
                return err(format!(
                    "{to} can't be added: a file and a folder would have one name."
                ));
            }
        }
        let over: HashSet<&str> = new
            .iter()
            .filter(|(i, _)| !from.entries[*i].is_dir())
            .map(|(_, to)| to.as_str())
            .collect();
        for i in 0..z.names.len() {
            if !over.contains(z.names[i].as_str()) {
                z.keep(i, None)?;
            }
        }
        for (i, to) in &new {
            if !from.entries[*i].is_dir() {
                z.add(from, &dir, *i, to)?;
            } else if !dirs.contains(to) {
                z.add(from, &dir, *i, &format!("{to}/"))?;
            }
        }
        Ok(over.len())
    })
}
