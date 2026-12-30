//! Undo: how to take back a file action, and doing it; and Redo, doing it again. Each first checks that things are still
//! as the last one left them; if not, it says what changed and does nothing. Devices are named by
//! their ids in `AppState`.

use crate::device::{Device, basename, dirname, join};
use crate::files::tags::{self, Tag};
use crate::find_in::replace::{self, Left, Swapped};
use crate::state::AppState;
use crate::transfer::{Opts, run_transfer};
use std::sync::atomic::AtomicBool;

#[derive(Clone, Debug, PartialEq)]
pub enum Undo {
    /// Renamed items: (path now, name before).
    Renames {
        src: String,
        items: Vec<(String, String)>,
    },
    /// A new, empty file or folder.
    Create {
        src: String,
        path: String,
        folder: bool,
    },
    /// Deleted items, in the order they went: (path, was a folder, backup of a file).
    Delete {
        src: String,
        items: Vec<(String, bool, Option<String>)>,
    },
    /// What went to the computer's Trash, from these places (app paths).
    Trash { items: Vec<String> },
    /// What a copy made (files, or folders with everything in them).
    Copy { to: String, made: Vec<String> },
    /// Moved items: (path now, folder they came from).
    Move {
        from: String,
        to: String,
        back: Vec<(String, String)>,
    },
    /// Tags set: (path, the tags before, the tags since).
    Tags {
        items: Vec<(String, Vec<Tag>, Vec<Tag>)>,
    },
    /// Files deleted from a ZIP, or added to it, in one go.
    Archive(Zipped),
    /// Text replaced in the computer's files (Replace in folder).
    Replaced { items: Vec<Swapped> },
    /// Files moved into a ZIP or out of one: each part taken back in turn, so nothing is gone
    /// from both places meanwhile.
    Several(Vec<Undo>),
}

/// A change of a whole ZIP, taken back and done again by putting the ZIP as it was in its place.
#[derive(Clone, Debug, PartialEq)]
pub struct Zipped {
    pub src: String,
    /// The folder shown in it, listed again too.
    pub folder: String,
    pub changed: crate::inside::Changed,
}

impl Undo {
    /// How to take back a transfer into `to_dir`, or a move, that changed ZIPs; `from` and `to`
    /// are the devices. None when it changed none, or can't be taken back whole.
    pub fn of_zips(
        r: &crate::transfer::TransferReport,
        from: &str,
        to: &str,
        to_dir: &str,
        moved: usize,
    ) -> Option<Undo> {
        let mut parts = vec![];
        if !r.gone.is_empty() {
            parts.push(Undo::Delete {
                src: from.to_string(),
                items: r.gone.clone(),
            });
        }
        // Where they came from first: they're in both places until the rest is taken back.
        for (at_to, changed) in r.zips.iter().rev() {
            let (src, folder) = if *at_to {
                (to, to_dir.to_string())
            } else {
                (from, crate::inside::folder_of(&changed.archive))
            };
            parts.push(Undo::Archive(Zipped {
                src: src.to_string(),
                folder,
                changed: changed.clone(),
            }));
        }
        if r.zips.is_empty() {
            return None;
        }
        if r.zips.iter().all(|z| !z.0) {
            // Moved out: the copies go too, which can only be told apart in new places.
            let whole = !r.cancelled
                && r.skipped.is_empty()
                && r.already == 0
                && r.left == 0
                && r.made.len() == moved;
            if !whole {
                return None;
            }
            parts.push(Undo::Copy {
                to: to.to_string(),
                made: r.made.clone(),
            });
        }
        match parts.len() {
            1 => parts.pop(),
            _ => Some(Undo::Several(parts)),
        }
    }

    /// The folders it changes, on which device: panes showing them list them again.
    pub fn folders(&self) -> Vec<(String, String)> {
        let mut out: Vec<(String, String)> = match self {
            Undo::Renames { src, items } => items
                .iter()
                .map(|(p, _)| (src.clone(), dirname(p)))
                .collect(),
            Undo::Create { src, path, .. } => vec![(src.clone(), dirname(path))],
            Undo::Delete { src, items } => items
                .iter()
                .map(|(p, _, _)| (src.clone(), dirname(p)))
                .collect(),
            Undo::Trash { items } => items
                .iter()
                .map(|p| ("pc".to_string(), dirname(p)))
                .collect(),
            Undo::Tags { items } => items
                .iter()
                .map(|(p, _, _)| ("pc".to_string(), dirname(p)))
                .collect(),
            Undo::Copy { to, made } => made.iter().map(|p| (to.clone(), dirname(p))).collect(),
            Undo::Move { from, to, back } => back
                .iter()
                .flat_map(|(now, dir)| [(to.clone(), dirname(now)), (from.clone(), dir.clone())])
                .collect(),
            Undo::Archive(z) => {
                let zip = &z.changed.archive;
                [
                    dirname(zip),
                    crate::inside::folder_of(zip),
                    z.folder.clone(),
                ]
                .map(|dir| (z.src.clone(), dir))
                .into()
            }
            Undo::Replaced { items } => items
                .iter()
                .map(|i| ("pc".to_string(), dirname(&i.path)))
                .collect(),
            Undo::Several(parts) => parts.iter().flat_map(Undo::folders).collect(),
        };
        out.sort();
        out.dedup();
        out
    }
}

#[cfg(test)]
impl Redo {
    /// The backups taking a replacement back made, for the tests to remove.
    pub(crate) fn backups(&self) -> Vec<String> {
        match &self.act {
            Act::Replaced { items } => items.iter().map(|i| i.backup.clone()).collect(),
            _ => vec![],
        }
    }
}

/// How to do an action again that was taken back.
#[derive(Clone, Debug, PartialEq)]
pub struct Redo {
    act: Act,
    /// What undo left: (device, path, what was there).
    left: Vec<(String, String, Seen)>,
}

#[derive(Clone, Debug, PartialEq)]
enum Act {
    /// (path now, name to have again)
    Renames {
        src: String,
        items: Vec<(String, String)>,
    },
    Create {
        src: String,
        path: String,
        folder: bool,
    },
    /// (path, is a folder), in the order they go.
    Delete {
        src: String,
        items: Vec<(String, bool)>,
    },
    Trash {
        items: Vec<String>,
    },
    /// The copies come back from the backups undo made of them, so they're what they were even if
    /// the originals have changed or their device is gone.
    Copy {
        to: String,
        made: Vec<String>,
        items: Vec<(String, bool, Option<String>)>,
    },
    /// `back` as in `Undo::Move`: (path it had, folder it's in again).
    Move {
        from: String,
        to: String,
        back: Vec<(String, String)>,
    },
    /// As in `Undo::Tags`, the other way round.
    Tags {
        items: Vec<(String, Vec<Tag>, Vec<Tag>)>,
    },
    Archive(Zipped),
    /// As in `Undo::Replaced`, the other way round.
    Replaced {
        items: Vec<Swapped>,
    },
    /// In the order undo took them back: done again from the last.
    Several(Vec<Act>),
}

/// What's at a path, as far as redo has to know: a folder by what's directly in it.
#[derive(Clone, Debug, PartialEq)]
enum Seen {
    Nothing,
    File(u64, i64),
    Folder(Vec<(String, bool, u64, i64)>),
}

fn seen(d: &Device, path: &str) -> Result<Seen, String> {
    let msg = |e: crate::device::DevError| e.to_string();
    Ok(match d.stat(path).map_err(msg)? {
        None => Seen::Nothing,
        Some(e) if !e.dir => Seen::File(e.size, e.mtime),
        Some(_) => {
            let mut items: Vec<_> = d
                .listdir(path)
                .map_err(msg)?
                .into_iter()
                // Finder writes its own when a folder is only looked at.
                .filter(|e| e.name != ".DS_Store")
                // A folder's time changes with what's in it, also by being looked at.
                .map(|e| match e.dir {
                    true => (e.name, true, 0, 0),
                    false => (e.name, false, e.size, e.mtime),
                })
                .collect();
            items.sort();
            Seen::Folder(items)
        }
    })
}

/// "1 file", or "3 files".
fn files(n: usize) -> String {
    match n {
        1 => "1 file".to_string(),
        n => format!("{n} files"),
    }
}

/// The files a replacement couldn't be taken back (or made again) in, named, and why.
fn left_as_is(left: &[Left]) -> Option<String> {
    const NAMED: usize = 5;
    let mut said: Vec<String> = left
        .iter()
        .take(NAMED)
        .map(|l| format!("{} {}", basename(&l.item.path), l.why))
        .collect();
    if left.len() > NAMED {
        said.push(format!("{} more couldn't be either", left.len() - NAMED));
    }
    (!said.is_empty()).then(|| format!("Left as it is: {}.", said.join("; ")))
}

/// "a.txt", or "3 items".
fn named<'a>(mut paths: impl ExactSizeIterator<Item = &'a String>) -> String {
    match (paths.len(), paths.next()) {
        (1, Some(p)) => basename(p).to_string(),
        (n, _) => format!("{n} items"),
    }
}

impl Act {
    /// The paths undo left something at, or took it from: (device, path).
    fn paths(&self) -> Vec<(String, String)> {
        let on = |src: &String, p: &String| (src.clone(), p.clone());
        match self {
            Act::Renames { src, items } => items.iter().map(|(p, _)| on(src, p)).collect(),
            Act::Create { src, path, .. } => vec![on(src, path)],
            Act::Delete { src, items } => items.iter().map(|(p, _)| on(src, p)).collect(),
            Act::Trash { items } => items.iter().map(|p| on(&"pc".into(), p)).collect(),
            Act::Copy { to, made, .. } => made.iter().map(|p| on(to, p)).collect(),
            Act::Move { from, to, back } => back
                .iter()
                .flat_map(|(was, dir)| [on(from, &join(dir, basename(was))), on(to, was)])
                .collect(),
            Act::Tags { items } => items.iter().map(|x| on(&"pc".into(), &x.0)).collect(),
            Act::Archive(z) => vec![on(&z.src, &z.changed.archive)],
            Act::Replaced { items } => items.iter().map(|i| on(&"pc".into(), &i.path)).collect(),
            Act::Several(parts) => parts.iter().flat_map(Act::paths).collect(),
        }
    }
}

/// The files left that can be tried again: not those whose backup is gone.
fn to_try(left: Vec<Left>) -> Vec<Swapped> {
    left.into_iter()
        .map(|l| l.item)
        .filter(|i| std::path::Path::new(&i.backup).is_file())
        .collect()
}

/// How undoing went (`Back` is `Redo`, `Same` is `Undo`), or doing again (the other way round).
#[derive(Debug)]
pub struct Went<Back, Same> {
    /// What it did, or why it didn't, or not all of it.
    pub said: Result<String, String>,
    /// How to turn round what was done, also when that's a part.
    pub back: Option<Back>,
    /// What wasn't done and can be tried again: files of a replacement, as one that's open
    /// elsewhere or edited doesn't stop the others.
    pub left: Option<Same>,
}

/// Does the opposite of `u`; says what it did, and how to do `u`'s action again when that can be
/// told. Slow: on a background thread.
pub fn run(st: &AppState, u: &Undo) -> Went<Redo, Undo> {
    if let Undo::Replaced { items } = u {
        let (done, left) = replace::put_back(&st.pc, items);
        let n = done.len();
        let said = match (left_as_is(&left), n) {
            (None, 0) => Ok("The text was as it was already.".into()),
            (None, _) => Ok(format!("Put the text back in {}.", files(n))),
            (Some(why), 0) => Err(why),
            (Some(why), _) => Err(format!("put the text back in {}. {why}", files(n))),
        };
        let left = to_try(left);
        return Went {
            said,
            // Doing it again looks at each file's text, so nothing more has to be known.
            back: (n > 0).then_some(Redo {
                act: Act::Replaced { items: done },
                left: vec![],
            }),
            left: (!left.is_empty()).then_some(Undo::Replaced { items: left }),
        };
    }
    let (said, back) = match whole(st, u) {
        Ok((said, redo)) => (Ok(said), redo),
        Err(e) => (Err(e), None),
    };
    Went {
        said,
        back,
        left: None,
    }
}

fn whole(st: &AppState, u: &Undo) -> Result<(String, Option<Redo>), String> {
    let (said, act) = take_back(st, u)?;
    let left: Result<Vec<_>, String> = act
        .paths()
        .into_iter()
        .map(|(src, p)| {
            let is = seen(&*st.source(Some(&src))?, &p)?;
            Ok((src, p, is))
        })
        .collect();
    let redo = left.ok().map(|left| Redo { act, left });
    Ok((said, redo))
}

/// Does again what undo took back. Slow: on a background thread.
pub fn redo(st: &AppState, r: &Redo) -> Went<Undo, Redo> {
    if let Act::Replaced { items } = &r.act {
        let (done, left) = replace::put_back(&st.pc, items);
        let n = done.len();
        let said = match (left_as_is(&left), n) {
            (None, 0) => Ok("The text was replaced already.".into()),
            (None, _) => Ok(format!("Replaced the text again in {}.", files(n))),
            (Some(why), 0) => Err(why),
            (Some(why), _) => Err(format!("replaced the text again in {}. {why}", files(n))),
        };
        let left = to_try(left);
        return Went {
            said,
            back: (n > 0).then_some(Undo::Replaced { items: done }),
            left: (!left.is_empty()).then_some(Redo {
                act: Act::Replaced { items: left },
                left: vec![],
            }),
        };
    }
    let mut back = None;
    let said = again(st, r, &mut back);
    Went {
        said,
        back,
        left: None,
    }
}

fn again(st: &AppState, r: &Redo, undo: &mut Option<Undo>) -> Result<String, String> {
    let dev = |src: &str| st.source(Some(src));
    for (src, path, left) in &r.left {
        let name = basename(path);
        match (left, seen(&*dev(src)?, path)?) {
            (left, now) if *left == now => {}
            (_, Seen::Nothing) => return Err(format!("{name} isn't there any more.")),
            (Seen::Nothing, _) => return Err(format!("Something called {name} is there again.")),
            _ => return Err(format!("{name} has changed since.")),
        }
    }
    do_again(st, &r.act, undo)
}

fn do_again(st: &AppState, act: &Act, undo: &mut Option<Undo>) -> Result<String, String> {
    let msg = |e: crate::device::DevError| e.to_string();
    let dev = |src: &str| st.source(Some(src));
    match act {
        Act::Several(parts) => {
            let mut done = vec![];
            let mut said = Ok(String::new());
            for part in parts.iter().rev() {
                let mut one = None;
                said = do_again(st, part, &mut one);
                // What's taken back first is what's done last.
                done.splice(0..0, one);
                if said.is_err() {
                    break;
                }
            }
            *undo = (!done.is_empty()).then_some(Undo::Several(done));
            said.map(|_| "Moved them again.".to_string())
        }
        Act::Renames { src, items } => {
            let (done, err) = crate::rename::rename_all(&*dev(src)?, items.clone());
            let n = done.len();
            if n > 0 {
                *undo = Some(Undo::Renames {
                    src: src.clone(),
                    items: done,
                });
            }
            match (err, items.as_slice()) {
                (Some(e), _) => Err(e),
                (None, [(_, name)]) => Ok(format!("Renamed to {name} again.")),
                _ => Ok(format!("Renamed {n} items again.")),
            }
        }
        Act::Create { src, path, folder } => {
            let d = dev(src)?;
            if *folder {
                d.mkdir(path).map_err(msg)?;
            } else {
                d.write(path, b"", None, true).map_err(msg)?;
            }
            *undo = Some(Undo::Create {
                src: src.clone(),
                path: path.clone(),
                folder: *folder,
            });
            Ok(format!("Made {} again.", basename(path)))
        }
        Act::Delete { src, items } => {
            let d = dev(src)?;
            let mut gone = vec![];
            let mut failed = None;
            for (path, dir) in items {
                match d.remove(path) {
                    Ok(backup) => gone.push((path.clone(), *dir, backup)),
                    Err(e) => {
                        failed = Some(e.to_string());
                        break;
                    }
                }
            }
            if !gone.is_empty() {
                *undo = Some(Undo::Delete {
                    src: src.clone(),
                    items: gone,
                });
            }
            match failed {
                Some(e) => Err(e),
                None => Ok(format!(
                    "Deleted {} again.",
                    named(items.iter().map(|x| &x.0))
                )),
            }
        }
        Act::Trash { items } => {
            let trash = crate::platform::trash_label();
            let mut gone = vec![];
            let mut failed = None;
            for path in items {
                match st.pc.trash(path) {
                    Ok(true) => gone.push(path.clone()),
                    Ok(false) => {
                        failed = Some(format!("There's no {trash} for {}.", basename(path)));
                        break;
                    }
                    Err(e) => {
                        failed = Some(e.to_string());
                        break;
                    }
                }
            }
            if !gone.is_empty() {
                *undo = Some(Undo::Trash { items: gone });
            }
            match failed {
                Some(e) => Err(e),
                None => Ok(format!(
                    "Moved {} to the {trash} again.",
                    named(items.iter())
                )),
            }
        }
        Act::Tags { items } => {
            *undo = Some(Undo::Tags {
                items: retag(st, items)?,
            });
            let what = named(items.iter().map(|x| &x.0));
            Ok(format!("Changed the tags of {what} again."))
        }
        // `redo` does it; it's never a part of another.
        Act::Replaced { .. } => Err("This can't be done again.".into()),
        Act::Archive(z) => {
            *undo = Some(Undo::Archive(swap(st, z)?));
            Ok(format!("Changed {} again.", basename(&z.changed.archive)))
        }
        Act::Copy { to, made, items } => {
            put_back(st, to, items)?;
            *undo = Some(Undo::Copy {
                to: to.clone(),
                made: made.clone(),
            });
            Ok(format!("Copied {} again.", named(made.iter())))
        }
        Act::Move { from, to, back } => {
            let (a, b) = (dev(from)?, dev(to)?);
            let mut groups: Vec<(String, Vec<String>)> = vec![];
            for (was, dir) in back {
                let (now, into) = (join(dir, basename(was)), dirname(was));
                match groups.iter_mut().find(|g| g.0 == into) {
                    Some(g) => g.1.push(now),
                    None => groups.push((into, vec![now])),
                }
            }
            let stop = AtomicBool::new(false);
            let opts = Opts {
                moving: true,
                ..Opts::default()
            };
            let mut there: Vec<(String, String)> = vec![];
            let mut failed = None;
            for (into, items) in groups {
                match run_transfer(&a, &b, from == to, 0, &items, &into, opts, &stop, |_| {}) {
                    Ok(r) => {
                        there.extend(back.iter().filter(|(p, _)| r.made.contains(p)).cloned());
                        failed = r.skipped.first().map(|(n, why)| format!("{n}: {why}"));
                    }
                    Err(e) => failed = Some(e),
                }
                if failed.is_some() {
                    break;
                }
            }
            if !there.is_empty() {
                *undo = Some(Undo::Move {
                    from: from.clone(),
                    to: to.clone(),
                    back: there,
                });
            }
            match failed {
                Some(e) => Err(e),
                None => Ok(format!("Moved {} again.", named(back.iter().map(|x| &x.0)))),
            }
        }
    }
}

/// Gives each file the tags it had before; how to take that back. All are looked at first, and one
/// tagged since is refused.
#[allow(clippy::type_complexity)]
fn retag(
    st: &AppState,
    items: &[(String, Vec<Tag>, Vec<Tag>)],
) -> Result<Vec<(String, Vec<Tag>, Vec<Tag>)>, String> {
    for (path, _, now) in items {
        if tags::read(path) != *now {
            return Err(format!("{}'s tags have changed since.", basename(path)));
        }
    }
    let mut out = vec![];
    for (path, before, now) in items {
        st.pc.set_tags(path, before).map_err(|e| e.to_string())?;
        out.push((path.clone(), now.clone(), before.clone()));
    }
    Ok(out)
}

/// Refuses if the ZIP isn't as the change `z` left it.
fn unchanged(d: &Device, z: &Zipped) -> Result<(), String> {
    let zip = &z.changed.archive;
    if d.version(zip).map_err(|e| e.to_string())?.as_deref() != Some(&*z.changed.version) {
        return Err(format!("{} has changed since.", basename(zip)));
    }
    Ok(())
}

/// Puts the ZIP as it was before the change `z` in its place; how to take that back.
fn swap(st: &AppState, z: &Zipped) -> Result<Zipped, String> {
    let d = st.source(Some(&z.src))?;
    let zip = &z.changed.archive;
    unchanged(&d, z)?;
    d.backup_anew(zip);
    let w = crate::safety::restore(&d, z.src == "pc", &z.changed.backup, zip, &st.dbs)?;
    let mut now = z.clone();
    now.changed.backup = w.backup.unwrap_or_default();
    now.changed.version = w.version;
    Ok(now)
}

/// Puts deleted items back from their backups.
fn put_back(
    st: &AppState,
    src: &str,
    items: &[(String, bool, Option<String>)],
) -> Result<(), String> {
    let d = st.source(Some(src))?;
    // Folders first (outermost first), then the files back into them.
    let mut dirs: Vec<&String> = items.iter().filter(|x| x.1).map(|x| &x.0).collect();
    dirs.sort_by_key(|d| d.matches('/').count());
    for p in dirs {
        d.mkdir(p).map_err(|e| e.to_string())?;
    }
    for (path, _, backup) in items.iter().filter(|x| !x.1) {
        let Some(file) = backup else {
            return Err(format!("There's no backup of {}.", basename(path)));
        };
        crate::safety::restore(&d, src == "pc", file, path, &st.dbs)?;
    }
    Ok(())
}

/// Removes `path`, a folder with everything in it, noting what went in `gone`.
fn take_out(
    d: &Device,
    path: &str,
    gone: &mut Vec<(String, bool, Option<String>)>,
) -> Result<(), String> {
    let msg = |e: crate::device::DevError| e.to_string();
    let Some(e) = d.stat(path).map_err(msg)? else {
        return Err(format!("{path} isn't there any more."));
    };
    if e.dir {
        for e in d.listdir(path).map_err(msg)? {
            take_out(d, &e.path, gone)?;
        }
    }
    let backup = d.remove(path).map_err(msg)?;
    gone.push((path.to_string(), e.dir, backup));
    Ok(())
}

/// Whether a part of `Undo::Several` can be taken back, before any is.
fn can_take_back(st: &AppState, u: &Undo) -> Result<(), String> {
    let msg = |e: crate::device::DevError| e.to_string();
    match u {
        Undo::Archive(z) => unchanged(&*st.source(Some(&z.src))?, z),
        Undo::Delete { src, items } => {
            let d = st.source(Some(src))?;
            for (path, _, _) in items {
                if d.stat(path).map_err(msg)?.is_some() {
                    return Err(format!(
                        "Something called {} is there again.",
                        basename(path)
                    ));
                }
            }
            Ok(())
        }
        Undo::Copy { to, made } => {
            let d = st.source(Some(to))?;
            for path in made {
                if d.stat(path).map_err(msg)?.is_none() {
                    return Err(format!("{} isn't there any more.", basename(path)));
                }
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

fn take_back(st: &AppState, u: &Undo) -> Result<(String, Act), String> {
    let msg = |e: crate::device::DevError| e.to_string();
    let dev = |src: &str| st.source(Some(src));
    match u {
        Undo::Renames { src, items } => {
            let d = dev(src)?;
            for (now, _) in items {
                if d.stat(now).map_err(msg)?.is_none() {
                    return Err(format!("{} isn't there any more.", basename(now)));
                }
            }
            // In an order that works again: names that were swapped, folders and items in them.
            let (now, err) = crate::rename::rename_all(&d, items.clone());
            if let Some(e) = err {
                return Err(e);
            }
            let said = match items.as_slice() {
                [(_, old)] => format!("Renamed back to {old}."),
                _ => format!("Renamed {} items back.", items.len()),
            };
            let src = src.clone();
            Ok((said, Act::Renames { src, items: now }))
        }
        Undo::Several(parts) => {
            for part in parts {
                can_take_back(st, part)?;
            }
            let mut acts = vec![];
            for part in parts {
                acts.push(take_back(st, part)?.1);
            }
            Ok(("Moved them back.".into(), Act::Several(acts)))
        }
        Undo::Tags { items } => {
            let now = retag(st, items)?;
            let what = named(items.iter().map(|x| &x.0));
            let said = format!(
                "{what} {} the tags from before.",
                match items.len() {
                    1 => "has",
                    _ => "have",
                }
            );
            Ok((said, Act::Tags { items: now }))
        }
        // `run` does it; it's never a part of another.
        Undo::Replaced { .. } => Err("This can't be undone.".into()),
        Undo::Archive(z) => {
            let now = swap(st, z)?;
            let said = format!("{} is as it was before.", basename(&z.changed.archive));
            Ok((said, Act::Archive(now)))
        }
        Undo::Create { src, path, folder } => {
            let d = dev(src)?;
            match d.stat(path).map_err(msg)? {
                None => return Err(format!("{} isn't there any more.", basename(path))),
                Some(e) if !folder && e.size > 0 => {
                    return Err(format!(
                        "{} has been written to since. Delete it yourself if you mean to.",
                        basename(path)
                    ));
                }
                Some(_) => {}
            }
            d.remove(path).map_err(msg)?;
            let act = Act::Create {
                src: src.clone(),
                path: path.clone(),
                folder: *folder,
            };
            Ok((format!("Removed {}.", basename(path)), act))
        }
        Undo::Delete { src, items } => {
            can_take_back(st, u)?;
            put_back(st, src, items)?;
            let act = Act::Delete {
                src: src.clone(),
                items: items.iter().map(|x| (x.0.clone(), x.1)).collect(),
            };
            Ok((
                format!("Put {} back.", named(items.iter().map(|x| &x.0))),
                act,
            ))
        }
        Undo::Trash { items } => {
            // Last in, first out: a folder trashed after what was in it comes back first.
            for path in items.iter().rev() {
                crate::platform::put_back(&crate::platform::native(path))?;
            }
            let said = format!("Put {} back.", named(items.iter()));
            let items = items.clone();
            Ok((said, Act::Trash { items }))
        }
        Undo::Copy { to, made } => {
            can_take_back(st, u)?;
            let d = dev(to)?;
            let mut items = vec![];
            for path in made {
                take_out(&d, path, &mut items)?;
            }
            let said = format!(
                "Removed the copies. Their files are in Backups on {}.",
                crate::platform::COMPUTER
            );
            let act = Act::Copy {
                to: to.clone(),
                made: made.clone(),
                items,
            };
            Ok((said, act))
        }
        Undo::Move { from, to, back } => {
            let (a, b) = (dev(to)?, dev(from)?);
            for (now, _) in back {
                if a.stat(now).map_err(msg)?.is_none() {
                    return Err(format!("{} isn't there any more.", basename(now)));
                }
            }
            // One move back per folder they came from.
            let mut groups: Vec<(String, Vec<String>)> = vec![];
            for (now, dir) in back {
                match groups.iter_mut().find(|g| g.0 == *dir) {
                    Some(g) => g.1.push(now.clone()),
                    None => groups.push((dir.clone(), vec![now.clone()])),
                }
            }
            let stop = AtomicBool::new(false);
            let opts = Opts {
                moving: true,
                ..Opts::default()
            };
            let mut moved = 0;
            for (dir, items) in groups {
                let r = run_transfer(&a, &b, from == to, 0, &items, &dir, opts, &stop, |_| {})?;
                moved += r.copied + r.moved;
                if let Some((name, why)) = r.skipped.first() {
                    return Err(format!("Moved {moved} back, then {name}: {why}"));
                }
            }
            let act = Act::Move {
                from: from.clone(),
                to: to.clone(),
                back: back.clone(),
            };
            Ok((format!("Moved {moved} back."), act))
        }
    }
}

/// Where a renamed item is now: `path`'s folder, with `name`.
pub fn renamed(path: &str, name: &str) -> String {
    join(&dirname(path), name)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// How to take it back, and what's said.
    fn redo(st: &AppState, r: &Redo) -> (Option<Undo>, Result<String, String>) {
        let went = super::redo(st, r);
        assert_eq!(went.left, None);
        (went.back, went.said)
    }

    /// Undone, redone, undone and redone again: each time what it was before, or after.
    #[track_caller]
    fn there_and_back(st: &AppState, u: Undo, look: &dyn Fn() -> Vec<String>, before: &[&str]) {
        let after = look();
        let mut u = u;
        for _ in 0..2 {
            let redo = whole(st, &u).unwrap().1.expect("nothing to redo with");
            assert_eq!(look(), before);
            let again = super::redo(st, &redo);
            again.said.unwrap();
            assert_eq!(look(), after);
            u = again.back.unwrap();
        }
        whole(st, &u).unwrap();
        assert_eq!(look(), before);
    }

    /// Everything in `dir`, with what's in the files.
    fn tree(dir: &std::path::Path) -> Vec<String> {
        let mut out = vec![];
        let mut left = vec![dir.to_path_buf()];
        while let Some(d) = left.pop() {
            for e in std::fs::read_dir(d).unwrap() {
                let p = e.unwrap().path();
                let rel = p
                    .strip_prefix(dir)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/");
                if p.is_dir() {
                    out.push(format!("{rel}/"));
                    left.push(p);
                } else {
                    out.push(format!("{rel}={}", std::fs::read_to_string(p).unwrap()));
                }
            }
        }
        out.sort();
        out
    }

    #[test]
    fn each_action_is_undone_and_redone() {
        let tmp = tempfile::tempdir().unwrap();
        let (st, dir) = (AppState::default(), tmp.path());
        let top = crate::platform::app_path(dir);
        let at = |p: &str| join(&top, p);
        let pc = || "pc".to_string();
        std::fs::create_dir_all(dir.join("a/in")).unwrap();
        std::fs::create_dir_all(dir.join("b")).unwrap();
        std::fs::write(dir.join("a/1"), "one").unwrap();
        std::fs::write(dir.join("a/in/2"), "two").unwrap();
        let before = ["a/", "a/1=one", "a/in/", "a/in/2=two", "b/"];
        let look = || tree(dir);
        assert_eq!(look(), before);

        let (items, err) =
            crate::rename::rename_all(&st.pc, vec![(at("a"), "c".into()), (at("a/1"), "x".into())]);
        assert_eq!(err, None);
        there_and_back(&st, Undo::Renames { src: pc(), items }, &look, &before);

        for folder in [true, false] {
            let path = at("new");
            if folder {
                st.pc.mkdir(&path).unwrap();
            } else {
                st.pc.write(&path, b"", None, true).unwrap();
            }
            let u = Undo::Create {
                src: pc(),
                path,
                folder,
            };
            there_and_back(&st, u, &look, &before);
        }

        let mut items = vec![];
        take_out(&st.pc, &at("a"), &mut items).unwrap();
        there_and_back(&st, Undo::Delete { src: pc(), items }, &look, &before);

        let stop = AtomicBool::new(false);
        for moving in [false, true] {
            let opts = Opts {
                moving,
                ..Opts::default()
            };
            let (a, to) = (vec![at("a")], at("b"));
            let r = run_transfer(&st.pc, &st.pc, true, 0, &a, &to, opts, &stop, |_| {}).unwrap();
            assert_eq!(r.made, [at("b/a")]);
            let u = if moving {
                Undo::Move {
                    from: pc(),
                    to: pc(),
                    back: vec![(at("b/a"), top.clone())],
                }
            } else {
                Undo::Copy {
                    to: pc(),
                    made: r.made,
                }
            };
            there_and_back(&st, u, &look, &before);
        }

        // It ends undone, so nothing of the test stays in the Trash.
        if cfg!(target_os = "macos") {
            assert!(st.pc.trash(&at("a")).unwrap());
            there_and_back(
                &st,
                Undo::Trash {
                    items: vec![at("a")],
                },
                &look,
                &before,
            );
        }
    }

    #[test]
    fn nothing_is_redone_after_a_change() {
        let tmp = tempfile::tempdir().unwrap();
        let (st, dir) = (AppState::default(), tmp.path());
        let top = crate::platform::app_path(dir);
        let at = |p: &str| join(&top, p);
        let pc = || "pc".to_string();
        std::fs::create_dir_all(dir.join("a")).unwrap();
        std::fs::write(dir.join("a/1"), "one").unwrap();
        let refused = |r: &Redo, why: &str| {
            let was = tree(dir);
            assert_eq!(redo(&st, r), (None, Err(why.to_string())));
            assert_eq!(tree(dir), was);
        };
        let deleted = || {
            let mut items = vec![];
            take_out(&st.pc, &at("a"), &mut items).unwrap();
            let u = Undo::Delete { src: pc(), items };
            whole(&st, &u).unwrap().1.unwrap()
        };
        let r = deleted();
        std::fs::write(dir.join("a/1"), "longer").unwrap();
        refused(&r, "1 has changed since.");
        // A file that came into the folder isn't deleted with it.
        let r = deleted();
        std::fs::write(dir.join("a/new"), "").unwrap();
        refused(&r, "a has changed since.");
        std::fs::remove_file(dir.join("a/new")).unwrap();

        st.pc.mkdir(&at("b")).unwrap();
        let u = Undo::Create {
            src: pc(),
            path: at("b"),
            folder: true,
        };
        let r = whole(&st, &u).unwrap().1.unwrap();
        std::fs::write(dir.join("b"), "mine").unwrap();
        refused(&r, "Something called b is there again.");

        let now = st.pc.rename(&at("b"), "c").unwrap();
        let u = Undo::Renames {
            src: pc(),
            items: vec![(now, "b".into())],
        };
        let r = whole(&st, &u).unwrap().1.unwrap();
        std::fs::remove_file(dir.join("b")).unwrap();
        refused(&r, "b isn't there any more.");
    }

    #[test]
    fn a_rename_and_a_new_folder_are_taken_back() {
        let dir = std::env::temp_dir().join(format!("ferry-undo-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let st = AppState::default();
        let mac: &Device = &st.pc;
        let top = crate::platform::app_path(&dir);
        let a = join(&top, "a.txt");
        mac.write(&a, b"hi", None, true).unwrap();
        let b = mac.rename(&a, "b.txt").unwrap();
        let u = Undo::Renames {
            src: "pc".into(),
            items: vec![(b.clone(), "a.txt".into())],
        };
        assert_eq!(whole(&st, &u).unwrap().0, "Renamed back to a.txt.");
        assert!(mac.stat(&a).unwrap().is_some());
        // Not again: it isn't there to rename any more.
        assert!(whole(&st, &u).is_err());
        let made = join(&top, "made");
        mac.mkdir(&made).unwrap();
        let u = Undo::Create {
            src: "pc".into(),
            path: made.clone(),
            folder: true,
        };
        whole(&st, &u).unwrap();
        assert!(mac.stat(&made).unwrap().is_none());
        assert_eq!(renamed(&a, "c.txt"), join(&top, "c.txt"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn renames_in_a_renamed_folder_and_swapped_names_are_taken_back() {
        let dir = std::env::temp_dir().join(format!("ferry-undo-deep-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("a")).unwrap();
        for n in ["1", "2", "3", "4"] {
            std::fs::write(dir.join("a").join(n), n).unwrap();
        }
        let st = AppState::default();
        let top = crate::platform::app_path(&dir);
        let at = |p: &str| join(&top, p);
        // 1 and 2 swap; 3 takes the name 4 had.
        let (items, err) = crate::rename::rename_all(
            &st.pc,
            vec![
                (at("a"), "b".into()),
                (at("a/1"), "2".into()),
                (at("a/2"), "1".into()),
                (at("a/3"), "4".into()),
                (at("a/4"), "5".into()),
            ],
        );
        assert!(err.is_none(), "{err:?}");
        let read = |p: &str| std::fs::read_to_string(dir.join(p)).unwrap();
        assert_eq!((read("b/2"), read("b/4")), ("1".into(), "3".into()));
        let u = Undo::Renames {
            src: "pc".into(),
            items,
        };
        assert_eq!(whole(&st, &u).unwrap().0, "Renamed 5 items back.");
        for n in ["1", "2", "3", "4"] {
            assert_eq!(read(&format!("a/{n}")), n);
        }
        assert!(!dir.join("b").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn tags_are_undone_unless_changed_since() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("a.txt");
        std::fs::write(&file, "x").unwrap();
        if xattr::set(&file, "user.ferry.test", b"1").is_err() {
            return;
        }
        let path = crate::platform::app_path(&file);
        let st = AppState::default();
        let red = vec![tags::named("Red")];
        st.pc.set_tags(&path, &red).unwrap();
        let u = Undo::Tags {
            items: vec![(path.clone(), vec![], red.clone())],
        };
        let look = || {
            let names = tags::read(&path).into_iter().map(|t| t.name);
            names.collect::<Vec<_>>()
        };
        there_and_back(&st, u.clone(), &look, &[]);
        st.pc.set_tags(&path, &[tags::named("Work")]).unwrap();
        let said = whole(&st, &u).unwrap_err();
        assert_eq!(said, "a.txt's tags have changed since.");
        assert_eq!(look(), ["Work"]);
    }
}
