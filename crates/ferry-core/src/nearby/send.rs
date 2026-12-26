//! What's sent: the files and folders picked, on any device, as an offer, then their bytes.

use super::wire::{self, DEEPEST, Item, MOST_ITEMS};
use crate::device::{Device, basename, join, reader::RangeReader};
use crate::msg;
use crate::platform;
use crate::transfer::Progress;
use std::collections::HashSet;
use std::io::{self, Read, Write};

/// A file or folder to send, and where it is.
pub struct Source {
    pub item: Item,
    from: String,
}

#[derive(Default)]
pub struct Picked {
    pub all: Vec<Source>,
    /// What's left out, and why.
    pub skipped: Vec<(String, String)>,
}

/// Everything under `paths` on `dev`. A link is left out: what it points to may be anywhere.
pub fn pick(dev: &Device, paths: &[String], stopped: &dyn Fn() -> bool) -> Result<Picked, String> {
    let mut out = Picked::default();
    let mut used = HashSet::new();
    for path in paths {
        let Some(e) = dev.stat(path).map_err(msg)? else {
            return Err(format!("{} isn't there any more.", dev.shown(path)));
        };
        // Two picked from different folders can have one name.
        let own = crate::inside::shown_name(basename(path));
        let mut name = own.to_string();
        for n in 2.. {
            if used.insert(name.to_lowercase()) {
                break;
            }
            name = match own.rfind('.').filter(|i| *i > 0 && !e.dir) {
                Some(i) => format!("{} ({n}){}", &own[..i], &own[i..]),
                None => format!("{own} ({n})"),
            };
        }
        add(
            dev,
            path,
            name,
            (e.dir, e.size, e.mtime),
            1,
            &mut out,
            stopped,
        )?;
    }
    if out.all.is_empty() {
        return Err(match out.skipped.first() {
            Some((name, why)) => format!("Nothing to send. {name}: {why}"),
            None => "Nothing to send.".into(),
        });
    }
    Ok(out)
}

fn add(
    dev: &Device,
    from: &str,
    path: String,
    (dir, size, mtime): (bool, u64, i64),
    depth: usize,
    out: &mut Picked,
    stopped: &dyn Fn() -> bool,
) -> Result<(), String> {
    if stopped() {
        return Err("Stopped.".into());
    }
    let mut skip = |why: &str| out.skipped.push((path.clone(), why.to_string()));
    let name = basename(&path);
    if name.len() > 255 || name.chars().any(char::is_control) {
        skip("Its name can't be sent.");
        return Ok(());
    }
    if depth > DEEPEST {
        skip("It's in too many folders.");
        return Ok(());
    }
    if dev.kind() == "pc" && !crate::inside::is_inside(from) {
        let m = match std::fs::symlink_metadata(platform::native(from)) {
            Ok(m) => m,
            Err(e) => {
                skip(&e.to_string());
                return Ok(());
            }
        };
        if m.is_symlink() {
            skip("It's a link.");
            return Ok(());
        }
        if !m.is_dir() && !m.is_file() {
            skip("It isn't a file.");
            return Ok(());
        }
    }
    let inside = match dir {
        true => match dev.listdir(from) {
            Ok(l) => l,
            Err(e) => {
                skip(&msg(e));
                return Ok(());
            }
        },
        false => Vec::new(),
    };
    if out.all.len() >= MOST_ITEMS {
        return Err(wire::too_many());
    }
    out.all.push(Source {
        item: Item {
            path: path.clone(),
            dir,
            size: if dir { 0 } else { size },
            mtime,
        },
        from: from.to_string(),
    });
    for e in inside {
        let to = join(&path, &e.name);
        let what = (e.dir, e.size, e.mtime);
        add(dev, &join(from, &e.name), to, what, depth + 1, out, stopped)?;
    }
    Ok(())
}

/// Sends the files of `all`, in order. Returns those that couldn't be read; an error is the
/// connection's.
pub fn send(
    to: &mut dyn Write,
    dev: &Device,
    all: &[Source],
    mut emit: impl FnMut(Progress),
) -> io::Result<Vec<(String, String)>> {
    let files = || all.iter().filter(|s| !s.item.dir);
    let mut p = Progress {
        job: 0,
        files_done: 0,
        files_total: files().count() as u32,
        bytes_done: 0,
        bytes_total: files().map(|s| s.item.size).sum(),
        current: String::new(),
    };
    let mut failed = Vec::new();
    for s in files() {
        p.current = basename(&s.item.path).to_string();
        emit(p.clone());
        let before = p.bytes_done;
        let sent = one(to, dev, s, |n| {
            p.bytes_done += n;
            emit(p.clone());
        })?;
        if let Err(why) = sent {
            failed.push((s.item.path.clone(), why));
        }
        p.files_done += 1;
        p.bytes_done = before + s.item.size;
        emit(p.clone());
    }
    to.flush()?;
    Ok(failed)
}

const CHANGED: &str = "It changed while it was sent.";

fn one(
    to: &mut dyn Write,
    dev: &Device,
    s: &Source,
    sent: impl FnMut(u64),
) -> io::Result<Result<(), String>> {
    let size = s.item.size;
    if dev.kind() == "pc" && !crate::inside::is_inside(&s.from) {
        let at = platform::native(&s.from);
        let open = || -> io::Result<_> {
            let f = std::fs::File::open(&at)?;
            let m = f.metadata()?;
            Ok((f, m))
        };
        let (mut f, m) = match open() {
            Ok(o) => o,
            Err(e) => {
                wire::send_failed(to)?;
                return Ok(Err(e.to_string()));
            }
        };
        if !m.is_file() || m.len() != size {
            wire::send_failed(to)?;
            return Ok(Err(CHANGED.into()));
        }
        let same = f.try_clone();
        let whole = || match same.and_then(|f| f.metadata()) {
            Ok(now) if now.len() == size && now.modified().ok() == m.modified().ok() => Ok(()),
            Ok(_) => Err(CHANGED.into()),
            Err(e) => Err(e.to_string()),
        };
        return wire::send_file(to, &mut f, size, whole, sent);
    }
    let mut from = RangeReader::of(dev, &s.from, size).take(size);
    let whole = || match dev.stat(&s.from) {
        Ok(Some(now)) if now.size == size && now.mtime == s.item.mtime => Ok(()),
        Ok(_) => Err(CHANGED.into()),
        Err(e) => Err(msg(e)),
    };
    wire::send_file(to, &mut from, size, whole, sent)
}
