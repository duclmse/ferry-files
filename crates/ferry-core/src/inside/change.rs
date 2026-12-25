//! Changing what's in a ZIP. A ZIP can't be changed in place safely, so each change writes a new
//! one, with every other entry copied as it's packed (`ferry_zip::Writer::copy`), and puts it in
//! the old one's place through `Device::write_from`, which refuses if the ZIP changed meanwhile
//! and backs it up. A ZIP in another ZIP is put in its place there the same way.

use super::{NOT_MOVED, READ_ONLY, can_change, clean, folder_of, split};
use crate::device::reader::RangeReader;
use crate::device::{DevError, Device, Result, WriteResult, basename, err};
use crate::files::pack::{pack_tmp, zip_how};
use ferry_zip::{Directory, Writer, Zip};
use std::fs::File;
use std::io::{BufReader, BufWriter, Read, Seek};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

/// What a change of a whole ZIP did, to take it back with.
#[derive(Clone, Debug, PartialEq)]
pub struct Changed {
    /// The ZIP.
    pub archive: String,
    /// It, as it was just before.
    pub backup: String,
    /// Its version now.
    pub version: String,
    /// How many files were deleted or added.
    pub files: usize,
}

/// A ZIP being written anew: what's kept of the old one is copied to `out`.
pub(super) struct Open<'a> {
    pub zip: Zip<RangeReader<'a>>,
    dir: Directory,
    /// Each entry's path, as `split` gives it.
    pub names: Vec<String>,
    pub out: Writer<BufWriter<File>>,
    pub count: &'a dyn Fn(u64),
    pub stop: &'a AtomicBool,
}

pub(super) fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

pub(super) fn same_or_under(path: &str, folder: &str) -> bool {
    path.strip_prefix(folder)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

fn stopped(stop: &AtomicBool) -> std::io::Result<()> {
    if stop.load(Ordering::Relaxed) {
        return Err(std::io::Error::other("Stopped."));
    }
    Ok(())
}

pub(super) fn names<R: Read + Seek>(zip: &Zip<R>) -> Vec<String> {
    let clean = |e: &ferry_zip::Entry| clean(&e.name.replace('\\', "/")).to_string();
    zip.entries.iter().map(clean).collect()
}

impl Open<'_> {
    /// Copies entry `i` of the old ZIP, under another name with `name`.
    pub fn keep(&mut self, i: usize, name: Option<&str>) -> Result<()> {
        copy(
            &mut self.out,
            &mut self.zip,
            &self.dir,
            i,
            name,
            self.count,
            self.stop,
        )
    }

    /// Copies entry `i` of another ZIP as `name`.
    pub fn add<R: Read + Seek>(
        &mut self,
        zip: &mut Zip<R>,
        dir: &Directory,
        i: usize,
        name: &str,
    ) -> Result<()> {
        copy(
            &mut self.out,
            zip,
            dir,
            i,
            Some(name),
            self.count,
            self.stop,
        )
    }

    /// Whether an entry is at `path` or, for a folder, under it.
    fn has(&self, path: &str, kept: &dyn Fn(&str) -> bool) -> bool {
        self.names.iter().any(|n| kept(n) && same_or_under(n, path))
    }
}

fn copy<R: Read + Seek>(
    out: &mut Writer<BufWriter<File>>,
    zip: &mut Zip<R>,
    dir: &Directory,
    i: usize,
    name: Option<&str>,
    count: &dyn Fn(u64),
    stop: &AtomicBool,
) -> Result<()> {
    let mut read = |n| {
        count(n);
        stopped(stop)
    };
    read(0)
        .and_then(|()| out.copy(zip, dir, i, name, &mut read).map_err(Into::into))
        .map_err(|e| {
            if stop.load(Ordering::Relaxed) {
                return DevError::Msg("Stopped.".into());
            }
            DevError::Msg(format!("{}: {e}", zip.entries[i].name))
        })
}

/// Holds off other changes of archives on `dev` while `f` makes one.
fn alone<T>(dev: &Device, f: impl FnOnce() -> Result<T>) -> Result<T> {
    let _held = dev
        .inside
        .changing
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    f()
}

/// Writes the ZIP `archive` anew with the entries `fill` copies and adds, in place of the old
/// one. `far` is told how much of `more` bytes and the ZIP's own were read, from 0 to 1.
fn rewrite(
    dev: &Device,
    archive: &str,
    more: u64,
    stop: &AtomicBool,
    far: &dyn Fn(f64),
    fill: impl FnOnce(&mut Open) -> Result<()>,
) -> Result<WriteResult> {
    if !can_change(&folder_of(archive)) {
        return err(READ_ONLY);
    }
    if dev.only_read() {
        return err(format!("{} can only be read here.", basename(archive)));
    }
    let gone = || DevError::Msg(format!("No such archive: {archive}"));
    // Before anything is read of it, so a change by another program meanwhile is noticed.
    let version = dev.version(archive)?.ok_or_else(gone)?;
    let size = dev.stat(archive)?.ok_or_else(gone)?.size;
    let bad = |e: &dyn std::fmt::Display| {
        DevError::Msg(format!("Couldn't change {}: {e}", basename(archive)))
    };
    let done = std::cell::Cell::new(0u64);
    let total = (size + more).max(1) as f64;
    let count = |n| {
        done.set(done.get() + n);
        far((done.get() as f64 / total).min(1.0));
    };
    let tmp = pack_tmp("change");
    let made = (|| {
        let mut zip = Zip::open(RangeReader::of(dev, archive, size)).map_err(|e| bad(&e))?;
        let mut out =
            BufWriter::with_capacity(256 * 1024, File::create(&tmp).map_err(|e| bad(&e))?);
        zip.copy_front(&mut out).map_err(|e| bad(&e))?;
        let mut out = Writer::new(out).map_err(|e| bad(&e))?;
        out.comment(zip.comment());
        let dir = zip.directory().map_err(|e| bad(&e))?;
        let names = names(&zip);
        let mut open = Open {
            zip,
            dir,
            names,
            out,
            count: &count,
            stop,
        };
        fill(&mut open)?;
        let out = open.out.finish().map_err(|e| bad(&e))?;
        out.into_inner()
            .map_err(|e| bad(&e))?
            .sync_all()
            .map_err(|e| bad(&e))?;
        stopped(stop).map_err(|_| DevError::Msg("Stopped.".into()))?;
        // Read back before it goes over the old one.
        Zip::open(BufReader::new(File::open(&tmp).map_err(|e| bad(&e))?)).map_err(|e| bad(&e))?;
        store(dev, archive, &tmp, &version)
    })();
    let _ = std::fs::remove_file(&tmp);
    made
}

/// Puts the file `from` in place of the archive, which is itself in another one or not.
fn store(dev: &Device, archive: &str, from: &Path, version: &str) -> Result<WriteResult> {
    let Some((outer, inner)) = split(archive) else {
        return dev.write_from(archive, from, Some(version), false);
    };
    let bad = |e: std::io::Error| DevError::Msg(format!("{}: {e}", from.display()));
    let mut file = File::open(from).map_err(bad)?;
    let size = file.metadata().map_err(bad)?.len();
    put_now(dev, outer, inner, &mut file, size, Some(version), false)
}

static NEVER: AtomicBool = AtomicBool::new(false);

fn inside(archive: &str, inner: &str) -> String {
    format!("{archive}!/{inner}")
}

fn parent(inner: &str) -> &str {
    super::parent(inner)
}

/// Refuses a path a ZIP can't have, and one whose folder isn't there.
fn fits(dev: &Device, archive: &str, inner: &str) -> Result<()> {
    if inner.contains('\\') {
        return err("A name in a ZIP can't have \\ in it.");
    }
    if clean(inner) != inner || inner.is_empty() || inner.split('/').any(|n| n == ".") {
        return err(format!("{inner} isn't a name a ZIP can have."));
    }
    let folder = super::stat(dev, archive, parent(inner))?;
    if !folder.is_some_and(|e| e.dir) {
        let folder = inside(archive, parent(inner));
        return err(format!("Folder doesn't exist: {}", dev.shown(&folder)));
    }
    Ok(())
}

/// Writes the `size` bytes `data` gives as the file `inner` of the ZIP, as `Device::write` does.
pub(crate) fn put(
    dev: &Device,
    archive: &str,
    inner: &str,
    data: &mut dyn Read,
    size: u64,
    base_version: Option<&str>,
    create: bool,
) -> Result<WriteResult> {
    alone(dev, || {
        put_now(dev, archive, inner, data, size, base_version, create)
    })
}

fn put_now(
    dev: &Device,
    archive: &str,
    inner: &str,
    data: &mut dyn Read,
    size: u64,
    base_version: Option<&str>,
    create: bool,
) -> Result<WriteResult> {
    if !can_change(&folder_of(archive)) {
        return err(READ_ONLY);
    }
    let path = inside(archive, inner);
    let there = super::stat(dev, archive, inner)?;
    if there.as_ref().is_some_and(|e| e.dir) {
        return err(format!("{} is a folder.", dev.shown(&path)));
    }
    let current = match there {
        Some(_) => super::version(dev, archive, inner)?,
        None => None,
    };
    if create && current.is_some() {
        return Err(DevError::Conflict(format!(
            "{} already exists on the device.",
            dev.shown(&path)
        )));
    }
    if base_version.is_some() && current.as_deref() != base_version {
        return Err(DevError::Conflict(format!(
            "{} changed on the device since it was opened. Not overwritten.",
            dev.shown(&path)
        )));
    }
    if current.is_none() {
        fits(dev, archive, inner)?;
    }
    let name = basename(inner);
    let mut backup = None;
    rewrite(dev, archive, 0, &NEVER, &|_| {}, |z| {
        let bad = |e: std::io::Error| DevError::Msg(format!("{name}: {e}"));
        let mut left = Some(data);
        let mut write = |z: &mut Open, as_: &str, how| {
            let Some(data) = left.take() else {
                return Ok(());
            };
            z.out.start(as_, how).map_err(bad)?;
            let n = std::io::copy(&mut data.take(size), &mut z.out).map_err(bad)?;
            if n < size {
                return err(format!("{name}: it ended too soon."));
            }
            Ok(())
        };
        let how = zip_how(name, size, now());
        let old: Vec<_> = (0..z.names.len())
            .filter(|&i| z.names[i] == inner && !z.zip.entries[i].is_dir())
            .collect();
        if old.iter().any(|&i| z.zip.entries[i].encrypted()) {
            return err(format!(
                "{name} is locked with a password, and Ferry can't lock files: saved here, it \
                 would be open to anyone. Copy it out of the ZIP to change it."
            ));
        }
        if !old.is_empty() {
            backup = Some(dev.backup_inside(&path, "replaced")?);
        }
        for i in 0..z.names.len() {
            if !old.contains(&i) {
                z.keep(i, None)?;
                continue;
            }
            // In the old one's place, packed as it was.
            let e = z.zip.entries[i].clone();
            let how = ferry_zip::How {
                deflate: e.method != 0,
                attributes: Some(e.attributes),
                ..how
            };
            write(z, &e.name, how)?;
        }
        write(z, inner, how)
    })?;
    Ok(WriteResult {
        version: super::version(dev, archive, inner)?.unwrap_or_default(),
        backup: backup.map(|p| p.display().to_string()),
    })
}

/// Deletes a file of the ZIP (backed up first) or an empty folder, as `Device::remove` does.
pub(crate) fn remove(dev: &Device, archive: &str, inner: &str) -> Result<Option<String>> {
    if inner.is_empty() {
        return err(NOT_MOVED);
    }
    if !can_change(&folder_of(archive)) {
        return err(READ_ONLY);
    }
    alone(dev, || {
        let path = inside(archive, inner);
        let Some(e) = super::stat(dev, archive, inner)? else {
            return err(format!("No such file or folder: {}", dev.shown(&path)));
        };
        if e.dir && !super::listdir(dev, archive, inner)?.is_empty() {
            return err(format!(
                "{} isn't empty. Only empty folders can be removed.",
                dev.shown(&path)
            ));
        }
        let backup = match e.dir {
            true => None,
            false => Some(dev.backup_inside(&path, "deleted")?),
        };
        take_out(dev, archive, &[inner], &NEVER, &|_| {})?;
        Ok(backup.map(|p| p.display().to_string()))
    })
}

/// Writes the ZIP without `gone` and what's under them; how many files that was.
fn take_out(
    dev: &Device,
    archive: &str,
    gone: &[&str],
    stop: &AtomicBool,
    far: &dyn Fn(f64),
) -> Result<(WriteResult, usize)> {
    let mut files = 0;
    let w = rewrite(dev, archive, 0, stop, far, |z| {
        let kept = |n: &str| !gone.iter().any(|g| same_or_under(n, g));
        for i in 0..z.names.len() {
            if kept(&z.names[i]) {
                z.keep(i, None)?;
            } else {
                files += usize::from(!z.zip.entries[i].is_dir());
            }
        }
        // A folder there only by the files in it stays, empty, as it would on a disk.
        let mut made: Vec<&str> = vec![];
        for folder in gone.iter().map(|g| parent(g)) {
            if !folder.is_empty()
                && kept(folder)
                && !z.has(folder, &kept)
                && !made.iter().any(|m| same_or_under(m, folder))
            {
                made.push(folder);
                z.out
                    .folder(folder, Some(now()))
                    .map_err(|e| DevError::Msg(e.to_string()))?;
            }
        }
        Ok(())
    })?;
    Ok((w, files))
}

/// Deletes files and folders of one ZIP, with everything in the folders, in one go: `paths` as
/// `listdir` gives them. The ZIP is backed up as it is just before.
pub fn remove_all(
    dev: &Device,
    paths: &[String],
    stop: &AtomicBool,
    far: &dyn Fn(f64),
) -> Result<Changed> {
    let all: Vec<_> = paths.iter().filter_map(|p| split(p)).collect();
    let Some(&(archive, _)) = all.first() else {
        return err("Nothing to delete.");
    };
    if all.len() < paths.len() || all.iter().any(|(a, i)| *a != archive || i.is_empty()) {
        return err("These aren't all in one archive.");
    }
    alone(dev, || {
        for (_, inner) in &all {
            if super::stat(dev, archive, inner)?.is_none() {
                return err(format!("{} isn't there any more.", basename(inner)));
            }
        }
        let gone: Vec<&str> = all.iter().map(|x| x.1).collect();
        dev.backup_anew(archive);
        let (w, files) = take_out(dev, archive, &gone, stop, far)?;
        Ok(changed(archive, w, files))
    })
}

fn changed(archive: &str, w: WriteResult, files: usize) -> Changed {
    Changed {
        archive: archive.to_string(),
        backup: w.backup.unwrap_or_default(),
        version: w.version,
        files,
    }
}

/// Makes an empty folder in the ZIP.
pub(crate) fn mkdir(dev: &Device, archive: &str, inner: &str) -> Result<()> {
    alone(dev, || {
        if super::stat(dev, archive, inner)?.is_some() {
            let path = inside(archive, inner);
            return err(format!("{} already exists.", dev.shown(&path)));
        }
        fits(dev, archive, inner)?;
        rewrite(dev, archive, 0, &NEVER, &|_| {}, |z| {
            for i in 0..z.names.len() {
                z.keep(i, None)?;
            }
            z.out
                .folder(inner, Some(now()))
                .map_err(|e| DevError::Msg(e.to_string()))
        })
        .map(drop)
    })
}

/// Renames a file or folder of the ZIP in place; its new path.
pub(crate) fn rename(dev: &Device, archive: &str, inner: &str, name: &str) -> Result<String> {
    if inner.is_empty() {
        return err(NOT_MOVED);
    }
    let to = match parent(inner) {
        "" => name.to_string(),
        folder => format!("{folder}/{name}"),
    };
    alone(dev, || {
        if super::stat(dev, archive, inner)?.is_none() {
            let path = inside(archive, inner);
            return err(format!("No such file or folder: {}", dev.shown(&path)));
        }
        if to == inner {
            return Ok(());
        }
        fits(dev, archive, &to)?;
        if super::stat(dev, archive, &to)?.is_some() {
            return Err(DevError::Conflict(format!("{name} already exists there.")));
        }
        rewrite(dev, archive, 0, &NEVER, &|_| {}, |z| {
            for i in 0..z.names.len() {
                let was = z.names[i].clone();
                if !same_or_under(&was, inner) {
                    z.keep(i, None)?;
                    continue;
                }
                let end = if z.zip.entries[i].is_dir() { "/" } else { "" };
                z.keep(i, Some(&format!("{to}{}{end}", &was[inner.len()..])))?;
            }
            Ok(())
        })
        .map(drop)
    })?;
    Ok(inside(archive, &to))
}

/// As `rewrite`, with a backup of the ZIP just as it is and no other change meanwhile, for
/// `merge`: `fill` says how many files it added.
pub(super) fn rewrite_whole(
    dev: &Device,
    archive: &str,
    more: u64,
    stop: &AtomicBool,
    far: &dyn Fn(f64),
    fill: impl FnOnce(&mut Open) -> Result<usize>,
) -> Result<Changed> {
    alone(dev, || {
        let mut files = 0;
        dev.backup_anew(archive);
        let w = rewrite(dev, archive, more, stop, far, |z| {
            files = fill(z)?;
            Ok(())
        })?;
        Ok(changed(archive, w, files))
    })
}
