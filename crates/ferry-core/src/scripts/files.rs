//! Copying, moving, deleting and making folders for scripts, a file at a time through `Device`.

use super::*;
use crate::files::pack::{Kind, made};

/// Counts what a script changed.
pub(super) type Changed = Arc<std::sync::atomic::AtomicU32>;

pub(super) fn stopped(stop: &AtomicBool) -> Result<(), String> {
    if stop.load(Ordering::Relaxed) {
        Err("Stopped.".into())
    } else {
        Ok(())
    }
}

/// A file copied on its device through a file on this computer, so it needn't fit in memory.
pub(super) fn copy_file(d: &Device, from: &str, to: &str, stop: &AtomicBool) -> Result<(), String> {
    static N: AtomicU32 = AtomicU32::new(0);
    let tmp = std::env::temp_dir().join(format!(
        "ferry-script-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    let r = d
        .read_to(from, &tmp, &mut |_| {}, stop)
        .and_then(|_| d.write_from(to, &tmp, None, true));
    let _ = std::fs::remove_file(&tmp);
    r.map(|_| ()).map_err(|e| e.to_string())
}

/// Copies file or folder `from` to `to` on `d`. A folder's contents go into a folder already at
/// `to`; a file already there isn't replaced (the copy stops, saying so).
pub(super) fn copy_tree(
    d: &Device,
    from: &str,
    to: &str,
    stop: &AtomicBool,
    changed: &Changed,
) -> Result<(), String> {
    stopped(stop)?;
    let e = d
        .stat(from)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("No such file or folder: {from}"))?;
    if e.dir && (to == from || to.starts_with(&format!("{}/", from.trim_end_matches('/')))) {
        return Err(format!("{from} can't be copied into itself."));
    }
    let there = d.stat(to).map_err(|e| e.to_string())?;
    if !e.dir {
        if there.is_some() {
            return Err(format!("{to} is already there. Not replaced."));
        }
        copy_file(d, from, to, stop)?;
        changed.fetch_add(1, Ordering::Relaxed);
        return Ok(());
    }
    match there {
        Some(t) if t.dir => {}
        Some(_) => {
            return Err(format!(
                "A file is already at {to}, where the folder would go."
            ));
        }
        None => {
            d.mkdir(to).map_err(|e| e.to_string())?;
            changed.fetch_add(1, Ordering::Relaxed);
        }
    }
    for c in d.listdir(from).map_err(|e| e.to_string())? {
        copy_tree(d, &c.path, &device::join(to, &c.name), stop, changed)?;
    }
    Ok(())
}

/// Deletes file or folder `path` on `d`, a folder with everything in it: each file backed up,
/// each folder deleted once it's empty.
pub(super) fn remove_tree(
    d: &Device,
    path: &str,
    stop: &AtomicBool,
    changed: &Changed,
) -> Result<(), String> {
    stopped(stop)?;
    let e = d
        .stat(path)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("No such file or folder: {path}"))?;
    if e.dir {
        for c in d.listdir(path).map_err(|e| e.to_string())? {
            remove_tree(d, &c.path, stop, changed)?;
        }
    }
    d.remove(path).map_err(|e| e.to_string())?;
    changed.fetch_add(1, Ordering::Relaxed);
    Ok(())
}

/// Moves file or folder `from` to `to` on `d`, which must be free: in one step where the device
/// can (within one of the computer's disks), otherwise a file at a time (`move_by_copy`).
pub(super) fn move_tree(
    d: &Device,
    from: &str,
    to: &str,
    stop: &AtomicBool,
    changed: &Changed,
) -> Result<(), String> {
    if d.stat(to).map_err(|e| e.to_string())?.is_some() {
        return Err(format!("{to} is already there. Nothing was moved."));
    }
    if d.move_to(from, to).map_err(|e| e.to_string())? {
        changed.fetch_add(1, Ordering::Relaxed);
        return Ok(());
    }
    move_by_copy(d, from, to, stop, changed)
}

/// Moves `from` to `to` on `d` a file at a time where it can't be moved in one step (another
/// disk): each file copied, read back, and its original deleted only when the copy is the same.
/// The file is still on the device, so the original goes without a backup
/// (`Device::remove_moved`); a folder goes once it's empty. Stops at the first file that fails,
/// leaving its original where it was.
fn move_by_copy(
    d: &Device,
    from: &str,
    to: &str,
    stop: &AtomicBool,
    changed: &Changed,
) -> Result<(), String> {
    stopped(stop)?;
    let e = d
        .stat(from)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("No such file or folder: {from}"))?;
    if e.dir && to.starts_with(&format!("{}/", from.trim_end_matches('/'))) {
        return Err(format!("{from} can't be moved into itself."));
    }
    let there = d.stat(to).map_err(|e| e.to_string())?;
    if !e.dir {
        if there.is_some() {
            return Err(format!("{to} is already there. Not replaced."));
        }
        copy_checked(d, from, to, stop)?;
        d.remove_moved(from, to).map_err(|e| e.to_string())?;
        changed.fetch_add(1, Ordering::Relaxed);
        return Ok(());
    }
    match there {
        Some(t) if t.dir => {}
        Some(_) => {
            return Err(format!(
                "A file is already at {to}, where the folder would go."
            ));
        }
        None => {
            d.mkdir(to).map_err(|e| e.to_string())?;
            changed.fetch_add(1, Ordering::Relaxed);
        }
    }
    for c in d.listdir(from).map_err(|e| e.to_string())? {
        move_by_copy(d, &c.path, &device::join(to, &c.name), stop, changed)?;
    }
    // Empty now: no backup is made of a folder.
    d.remove(from).map_err(|e| e.to_string())?;
    Ok(())
}

/// Copies file `from` to `to` (free) on `d` through a file on this computer, then reads the copy
/// back: one that differs is deleted again, and it's an error.
fn copy_checked(d: &Device, from: &str, to: &str, stop: &AtomicBool) -> Result<(), String> {
    static N: AtomicU32 = AtomicU32::new(0);
    let tmp = |what: &str| {
        std::env::temp_dir().join(format!(
            "ferry-move-{}-{}-{what}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ))
    };
    let (out, back) = (tmp("out"), tmp("back"));
    let r = (|| {
        d.read_to(from, &out, &mut |_| {}, stop)
            .and_then(|_| d.write_from(to, &out, None, true))
            .map_err(|e| e.to_string())?;
        d.read_to(to, &back, &mut |_| {}, stop)
            .map_err(|e| e.to_string())?;
        let same = crate::transfer::same_files(&out, &back)
            .map_err(|e| format!("Couldn't compare the copy: {e}"))?;
        if !same {
            let _ = d.remove(to);
            return Err(format!(
                "The copy of {} didn't match it, so it was removed and the original kept.",
                device::basename(from)
            ));
        }
        Ok(())
    })();
    let _ = std::fs::remove_file(&out);
    let _ = std::fs::remove_file(&back);
    r
}

/// Makes folder `path`, and with `parents` the folders above it that aren't there; a folder
/// that's there already is fine then.
pub(super) fn make_dirs(
    d: &Device,
    path: &str,
    parents: bool,
    changed: &Changed,
) -> Result<(), String> {
    match d.stat(path).map_err(|e| e.to_string())? {
        Some(e) if e.dir && parents => return Ok(()),
        Some(_) => return Err(format!("{path} is already there.")),
        None => {}
    }
    let up = device::dirname(path);
    if parents && up != path && d.stat(&up).map_err(|e| e.to_string())?.is_none() {
        make_dirs(d, &up, true, changed)?;
    }
    d.mkdir(path).map_err(|e| e.to_string())?;
    changed.fetch_add(1, Ordering::Relaxed);
    Ok(())
}

/// Packs each of `from` (files, and folders with everything in them, each under its own name)
/// into a new archive at `to` on `d`: a ZIP, or the tar its name asks for (`Kind::of`). It's
/// made in a file on this computer, a file at a time, then written to `to`, which must be free.
/// Returns how many files went in.
pub(super) fn pack(
    d: &Device,
    from: &[String],
    to: &str,
    stop: &AtomicBool,
    changed: &Changed,
) -> Result<u32, String> {
    if from.is_empty() {
        return Err("Nothing to pack: give a file or folder.".into());
    }
    if d.stat(to).map_err(|e| e.to_string())?.is_some() {
        return Err(format!("{to} is already there. Not replaced."));
    }
    let mut items = vec![];
    for f in from {
        let e = d
            .stat(f)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| format!("No such file or folder: {f}"))?;
        let name = e.name.clone();
        items.push((e, name));
    }
    let r = made(d, &items, Kind::of(to), stop, &|_| {}, |tmp| {
        d.write_from(to, tmp, None, true)
            .map(|_| ())
            .map_err(|e| e.to_string())
    })
    .map(|((), n)| n);
    if r.is_ok() {
        changed.fetch_add(1, Ordering::Relaxed);
    }
    r
}
