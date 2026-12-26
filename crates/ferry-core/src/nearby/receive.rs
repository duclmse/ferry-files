//! Saving the files another computer sends. Nothing there already is touched: a name that's taken
//! gets a number, and every file goes in with `Device::write_from`, which won't replace one.

use super::tls::Watch;
use super::wire::{self, Body, Checked};
use crate::device::{Device, basename, join};
use crate::msg;
use crate::platform;
use crate::transfer::{Progress, free_name};
use std::collections::{HashMap, HashSet};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

/// What became of an offer that was taken.
#[derive(Default, Clone, Debug)]
pub struct Report {
    /// The folder they went to.
    pub to: String,
    /// The files and folders in it, by path.
    pub tops: Vec<String>,
    pub saved: u32,
    /// Name and reason.
    pub failed: Vec<(String, String)>,
    /// Why it ended before all had come.
    pub lost: Option<String>,
}

/// A folder of this run's for the file that's coming, which only this user can open.
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> std::io::Result<Self> {
        static N: AtomicU64 = AtomicU64::new(0);
        let n = N.fetch_add(1, Ordering::Relaxed);
        let at =
            std::env::temp_dir().join(format!("ferry-files-nearby-{}-{n}", std::process::id()));
        platform::create_private_dir(&at)?;
        Ok(Scratch(at))
    }

    fn file(&self) -> PathBuf {
        self.0.join("coming")
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(self.file());
        let _ = std::fs::remove_dir(&self.0);
    }
}

/// Why `offer` can't go into `to`, looked at before it's taken.
pub fn room(pc: &Device, to: &str, offer: &Checked) -> Result<(), String> {
    if crate::inside::is_inside(to) {
        return Err("Pick a folder on the disk, not one in an archive.".into());
    }
    match pc.stat(to).map_err(msg)? {
        Some(e) if e.dir => {}
        _ => return Err(format!("There's no folder {}.", pc.shown(to))),
    }
    // Each file comes into the temporary folder first.
    let largest = offer.items.iter().map(|i| i.size).max().unwrap_or(0);
    let short =
        |dir: &str, need: u64| platform::free_space(dir).is_some_and(|(free, _)| free < need);
    if short(to, offer.bytes) {
        return Err(format!("There isn't room for them in {}.", pc.shown(to)));
    }
    if short(&platform::app_path(&std::env::temp_dir()), largest) {
        return Err("The disk with the temporary folder is too full for the largest one.".into());
    }
    Ok(())
}

/// Reads the files of `offer` from `from` and saves them in `to`.
pub fn receive(
    from: &mut dyn Read,
    watch: &Watch,
    offer: &Checked,
    pc: &Device,
    to: &str,
    mut emit: impl FnMut(Progress),
) -> Report {
    let mut r = Report {
        to: to.to_string(),
        ..Report::default()
    };
    let scratch = match Scratch::new() {
        Ok(s) => s,
        Err(e) => {
            r.lost = Some(format!("Couldn't make a temporary folder: {e}"));
            return r;
        }
    };
    let mut progress = Progress {
        job: 0,
        files_done: 0,
        files_total: offer.files,
        bytes_done: 0,
        bytes_total: offer.bytes,
        current: String::new(),
    };
    // What each thing at the top is called here, and the names used, whatever their case.
    let mut tops: HashMap<&str, Result<String, String>> = HashMap::new();
    let mut used = HashSet::new();
    // Folders that couldn't be made: nothing goes into what may be there under that name.
    let mut missing: HashSet<&str> = HashSet::new();
    for item in &offer.items {
        let (top, rest) = match item.path.split_once('/') {
            Some((t, rest)) => (t, Some(rest)),
            None => (&item.path[..], None),
        };
        if rest.is_none() {
            let name = top_name(pc, to, top, &mut used);
            tops.insert(top, name);
        }
        let target = match tops.get(top) {
            Some(Ok(name)) => Ok(match rest {
                Some(rest) => join(&join(to, name), rest),
                None => join(to, name),
            }),
            Some(Err(why)) => Err(why.clone()),
            None => Err("Its folder didn't come.".to_string()),
        }
        .and_then(|t| match crate::inside::is_inside(&t) {
            true => Err("Its name is that of a folder in an archive.".to_string()),
            false => Ok(t),
        })
        .and_then(|t| match missing.contains(parent(&item.path)) {
            true => Err("Its folder couldn't be made.".to_string()),
            false => Ok(t),
        });
        if item.dir {
            match target.and_then(|t| pc.mkdir(&t).map_err(msg).map(|_| t)) {
                Ok(t) if rest.is_none() => r.tops.push(t),
                Ok(_) => {}
                Err(why) => {
                    missing.insert(&item.path);
                    r.failed.push((item.path.clone(), why));
                }
            }
            continue;
        }
        progress.current = basename(&item.path).to_string();
        emit(progress.clone());
        let before = progress.bytes_done;
        let mut body = Body::new(from, item.size);
        let saved = target.and_then(|t| {
            let at = scratch.file();
            spool(&mut body, &at, item.size, |n| {
                progress.bytes_done += n;
                emit(progress.clone());
            })?;
            pc.write_from(&t, &at, None, true).map_err(msg)?;
            finish(&platform::native(&t), item.mtime);
            Ok(t)
        });
        match saved {
            Ok(t) => {
                r.saved += 1;
                if rest.is_none() {
                    r.tops.push(t);
                }
            }
            Err(why) if !body.lost => r.failed.push((item.path.clone(), why)),
            Err(_) => {}
        }
        if let Err(e) = body.skip() {
            r.lost = Some(watch.why(&e));
            return r;
        }
        progress.files_done += 1;
        progress.bytes_done = before.saturating_add(item.size);
        emit(progress.clone());
    }
    r
}

/// The folder `path` is in; "" at the top.
fn parent(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(p, _)| p)
}

/// The name `top` gets in `to`: its own, or one with a number where that's taken.
fn top_name(
    pc: &Device,
    to: &str,
    top: &str,
    used: &mut HashSet<String>,
) -> Result<String, String> {
    let mut name = top.to_string();
    if used.contains(&name.to_lowercase()) || pc.stat(&join(to, &name)).map_err(msg)?.is_some() {
        name = free_name(pc, to, top)?;
    }
    used.insert(name.to_lowercase());
    Ok(name)
}

/// Writes the file that's coming to `at`.
fn spool(body: &mut Body, at: &Path, size: u64, mut came: impl FnMut(u64)) -> Result<(), String> {
    let disk = |e: std::io::Error| format!("Couldn't save it: {e}");
    let mut f = std::fs::File::create(at).map_err(disk)?;
    let mut buf = vec![0; 256 * 1024];
    let mut got = 0u64;
    loop {
        let n = match body.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e.to_string()),
        };
        f.write_all(&buf[..n]).map_err(disk)?;
        got += n as u64;
        came(n as u64);
    }
    match got == size {
        true => Ok(()),
        false => Err("It's shorter than the other computer said.".into()),
    }
}

/// Gives a saved file its date, and the mark of one from another computer.
fn finish(at: &Path, mtime: i64) {
    platform::mark_received(at);
    if let Ok(secs) = u64::try_from(mtime)
        && secs > 0
        && let Some(when) = SystemTime::UNIX_EPOCH.checked_add(Duration::from_secs(secs))
        && let Ok(f) = std::fs::File::options().write(true).open(at)
    {
        let _ = f.set_modified(when);
    }
}

/// What the sender is told of it.
pub fn done(r: &Report) -> wire::Done {
    // Only as many reasons as fit in a message.
    let failed = r.failed.iter().take(50);
    wire::Done {
        saved: r.saved,
        failed: failed
            .map(|(n, why)| (wire::shown(n, 60), wire::shown(why, 120)))
            .collect(),
    }
}
