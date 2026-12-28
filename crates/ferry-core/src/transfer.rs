//! Copying and moving between devices (folders too, never replacing a file), comparing two
//! folders and syncing them, with progress and cancel.

use self::packed::STOPPED;
use super::*;
use crate::inside::Held;
use crate::platform::native;
use std::collections::HashSet;
use std::sync::mpsc::{Receiver, Sender};

/// Copies a file between the phone and the Mac (or within one) into folder `to_dir`, keeping its
/// name. Refuses if a file of that name is already there. Returns the new file's path.
/// Progress of a transfer, sent as the "transfer" event after each file.
#[derive(Clone, Serialize)]
pub struct Progress {
    pub job: u32,
    pub files_done: u32,
    pub files_total: u32,
    pub bytes_done: u64,
    pub bytes_total: u64,
    pub current: String,
}

#[derive(Serialize, Default)]
pub struct TransferReport {
    pub copied: u32,
    /// Name and reason, for each item that wasn't copied (or moved).
    pub skipped: Vec<(String, String)>,
    pub cancelled: bool,
    /// Backups of moved files, made when their originals were removed, and of replaced files.
    pub backups: Vec<String>,
    /// Resuming: files already at the target with the same size, left as they are.
    pub already: u32,
    /// Syncing as a mirror: items removed from the target (each file backed up first).
    pub removed: u32,
    /// Items moved whole in one step, on one of the computer's disks (not counted in `copied`).
    pub moved: u32,
    /// Files left where they were, as chosen, because their names were taken (`Choice::Skip`).
    pub left: u32,
    /// What the transfer made at the target's top level that wasn't there before (a file, or a
    /// folder with everything in it): what undoing the copy removes, or the move moves back.
    pub made: Vec<String>,
    /// ZIPs changed whole: whether each is on the device copied to, and what changed.
    #[serde(skip)]
    pub zips: Vec<(bool, crate::inside::Changed)>,
    /// Originals removed with a backup, as they went into a ZIP: (path, was a folder, backup).
    #[serde(skip)]
    pub gone: Vec<(String, bool, Option<String>)>,
}

/// One file or folder to make at the target, found by walking the sources.
pub struct Item {
    pub(crate) from: String,
    pub(crate) to: String,
    pub(crate) dir: bool,
    pub(crate) size: u64,
    /// 0 when it isn't known.
    pub(crate) mtime: i64,
    /// Write over the file at `to` (backed up first), whatever `Opts::replace` says.
    pub(crate) replace: bool,
}

impl Item {
    /// A file to copy from `from` to `to`.
    pub fn file(from: String, to: String, size: u64) -> Item {
        Item {
            from,
            to,
            dir: false,
            size,
            mtime: 0,
            replace: false,
        }
    }
}

impl Progress {
    /// Before any file is copied: what's being done meanwhile.
    pub fn looking(job: u32, current: String) -> Progress {
        Progress {
            job,
            files_done: 0,
            files_total: 0,
            bytes_done: 0,
            bytes_total: 0,
            current,
        }
    }
}

/// Lists everything under `from` (itself first), with where it goes under `to_dir`.
pub fn walk(dev: &Device, from: &str, to_dir: &str, out: &mut Vec<Item>) -> Result<(), String> {
    let st = dev
        .stat(from)
        .map_err(msg)?
        .ok_or_else(|| format!("No such file or folder: {}", dev.shown(from)))?;
    let to = device::join(to_dir, &st.name);
    out.push(Item {
        from: from.to_string(),
        to: to.clone(),
        dir: st.dir,
        size: st.size,
        mtime: st.mtime,
        replace: false,
    });
    if st.dir {
        let mut ahead = ahead::Ahead::under(dev, from);
        walk_in(dev, from, &to, &mut ahead, out)?;
    }
    Ok(())
}

/// `walk` for what's in the folder `from`, which goes to `to`.
fn walk_in(
    dev: &Device,
    from: &str,
    to: &str,
    ahead: &mut ahead::Ahead,
    out: &mut Vec<Item>,
) -> Result<(), String> {
    let mut kids = ahead.listdir(dev, from).map_err(msg)?;
    kids.sort_by(|a, b| a.name.cmp(&b.name));
    for k in kids {
        let to = device::join(to, &k.name);
        out.push(Item {
            from: k.path.clone(),
            to: to.clone(),
            dir: k.dir,
            size: k.size,
            mtime: k.mtime,
            replace: false,
        });
        if k.dir {
            walk_in(dev, &k.path, &to, ahead, out)?;
        }
    }
    Ok(())
}

/// How a transfer runs.
#[derive(Clone, Copy, Default)]
pub struct Opts {
    /// Remove each original once its copy is made (and checked, with `verify`): backed up when
    /// the copy went to another device; on the same device (another disk), the copy is always
    /// checked and the original goes without a backup.
    pub moving: bool,
    /// Running a stopped job again: files already at the target with the same size count as done.
    pub resume: bool,
    /// Read each copy back and compare it with the original.
    pub verify: bool,
    /// Write over files already at the target (each backed up first) instead of skipping them.
    pub replace: bool,
    /// Between two devices that stream (servers), pass a big file from one to the other as it's
    /// read, rather than through a file on this computer: about twice as fast, but a dropped
    /// connection means copying the file again, and `verify` reads the copy back to hash it.
    pub stream: bool,
    /// Let the device copied to fetch the file from the other itself, where they can (two S3
    /// buckets on one account, two fsd servers), with nothing passing through this computer.
    pub direct: bool,
    /// How many small files to copy at once on this computer; None: as many as its disks take
    /// well (`platform::copy_threads`), fewer while the computer is busy (`pace`).
    pub at_once: Option<usize>,
}

/// What a file copy wrote: the bytes, or (for a big file) a file on this computer holding them.
enum Copied {
    Bytes(Vec<u8>),
    File(Spooled),
    /// Passed straight from one device to the other (`stream`), or out of a ZIP (`unzip`): the hash
    /// of what went, None when it isn't to be checked.
    Streamed(Option<blake3::Hash>),
    /// Fetched by the device copied to itself (`direct`), from this file on the other.
    Fetched(String),
}

impl Copied {
    /// Whether the copy at `path` on `b` holds what was written. adb writes are already checked
    /// against an md5 of the data on the phone (`Adb::replace`), so they aren't read back again.
    fn matches(
        &self,
        a: &Device,
        b: &Device,
        path: &str,
        stop: &std::sync::atomic::AtomicBool,
    ) -> Result<bool, String> {
        if b.kind() == "adb" {
            return Ok(true);
        }
        match self {
            Copied::Bytes(data) => {
                let (back, _) = b.read(path).map_err(msg)?;
                Ok(back == *data)
            }
            Copied::File(from) => {
                let back = Spooled::temp();
                b.read_to(path, &back.path, &mut |_| {}, stop)
                    .map_err(msg)?;
                same_files(&from.path, &back.path)
                    .map_err(|e| format!("Couldn't compare the copy: {e}"))
            }
            Copied::Streamed(hash) => {
                let mut back = stream::HashOut(blake3::Hasher::new());
                b.read_into(path, &mut back, &mut |_| {}, stop)
                    .map_err(msg)?;
                Ok(Some(back.0.finalize()) == *hash)
            }
            Copied::Fetched(from) => {
                let (mut there, mut here) = (
                    stream::HashOut(blake3::Hasher::new()),
                    stream::HashOut(blake3::Hasher::new()),
                );
                a.read_into(from, &mut there, &mut |_| {}, stop)
                    .map_err(msg)?;
                b.read_into(path, &mut here, &mut |_| {}, stop)
                    .map_err(msg)?;
                Ok(there.0.finalize() == here.0.finalize())
            }
        }
    }
}

/// A file's contents on this computer, for copying a big file without holding it in memory: the
/// file itself when it's on this computer, otherwise a copy in the temporary folder, deleted when
/// this is dropped.
pub(crate) struct Spooled {
    pub(crate) path: std::path::PathBuf,
    pub(crate) temp: bool,
}

impl Spooled {
    pub(crate) fn of(
        a: &Device,
        path: &str,
        stop: &std::sync::atomic::AtomicBool,
        read: &mut dyn FnMut(u64),
    ) -> Result<Spooled, String> {
        if a.kind() == "pc" && !crate::inside::is_inside(path) {
            return Ok(Spooled {
                path: crate::platform::native(path),
                temp: false,
            });
        }
        let s = Spooled::temp();
        a.read_to(path, &s.path, read, stop).map_err(msg)?;
        Ok(s)
    }

    /// Not named as `device::TempFile`'s, which are counted apart: two at once would be one file.
    fn temp() -> Spooled {
        static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let n = N.fetch_add(1, Ordering::Relaxed);
        Spooled {
            path: std::env::temp_dir()
                .join(format!("ferry-files-transfer-{}-{n}", std::process::id())),
            temp: true,
        }
    }
}

impl Drop for Spooled {
    fn drop(&mut self) {
        if self.temp {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

/// Whether two files on this computer hold the same bytes, read a piece at a time.
pub(crate) fn same_files(a: &std::path::Path, b: &std::path::Path) -> std::io::Result<bool> {
    use std::io::Read;
    let (mut fa, mut fb) = (std::fs::File::open(a)?, std::fs::File::open(b)?);
    if fa.metadata()?.len() != fb.metadata()?.len() {
        return Ok(false);
    }
    let (mut ba, mut bb) = (vec![0u8; 1 << 20], vec![0u8; 1 << 20]);
    loop {
        let n = fa.read(&mut ba)?;
        if n == 0 {
            return Ok(true);
        }
        fb.read_exact(&mut bb[..n])?;
        if ba[..n] != bb[..n] {
            return Ok(false);
        }
    }
}

/// The work of `transfer`, apart from the app, so it can be tested.
#[allow(clippy::too_many_arguments)]
pub fn run_transfer(
    a: &Device,
    b: &Device,
    same: bool,
    job: u32,
    paths: &[String],
    to_dir: &str,
    opts: Opts,
    stop: &std::sync::atomic::AtomicBool,
    emit: impl Fn(Progress),
) -> Result<TransferReport, String> {
    run_transfer_choosing(
        a,
        b,
        same,
        job,
        paths,
        to_dir,
        opts,
        &Choices::new(),
        stop,
        emit,
    )
}

/// What's done with a file whose name is taken where it goes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, serde::Deserialize)]
pub enum Choice {
    /// The one coming goes over the one there, which is backed up first.
    Replace,
    /// Both stay: the one coming takes a free name beside it ("name (2).ext").
    KeepBoth,
    /// It isn't copied or moved, and the one there stays.
    Skip,
    /// Both stay: the one coming takes this name (a `conflict` rule's), or a free name beside
    /// it when that's taken too.
    Named(String),
}

/// The choice for each file whose name is taken, by the path it comes from. A file not in it is
/// skipped (or replaced, with `Opts::replace`), as before.
pub type Choices = std::collections::HashMap<String, Choice>;

/// A file going where a file of its name already is: the two, to compare and choose from.
#[derive(Clone, Debug)]
pub struct Clash {
    /// The one coming.
    pub from: device::Entry,
    /// The one there.
    pub there: device::Entry,
}

/// The files `paths` would put where a file of the same name already is, in folders that are
/// merged too: only the folders already there are looked into, so a copy into new places
/// lists nothing. Stops early, with what it found, when `stop` is set.
pub fn clashes(
    a: &Device,
    b: &Device,
    same: bool,
    paths: &[String],
    to_dir: &str,
    stop: &std::sync::atomic::AtomicBool,
) -> Result<Vec<Clash>, String> {
    fn look(
        a: &Device,
        b: &Device,
        from: device::Entry,
        to: &str,
        out: &mut Vec<Clash>,
        stop: &std::sync::atomic::AtomicBool,
    ) -> Result<(), String> {
        if stop.load(Ordering::Relaxed) {
            return Ok(());
        }
        let Some(there) = b.stat(to).map_err(msg)? else {
            return Ok(());
        };
        match (from.dir, there.dir) {
            (false, false) => out.push(Clash { from, there }),
            (true, true) => {
                let mut kids = a.listdir(&from.path).map_err(msg)?;
                kids.sort_by(|x, y| device::name_order(&x.name, &y.name));
                for k in kids {
                    let to = device::join(to, &k.name);
                    look(a, b, k, &to, out, stop)?;
                }
            }
            // A file and a folder: never one over the other; the copy says it skipped it.
            _ => {}
        }
        Ok(())
    }
    let mut out = vec![];
    for p in paths {
        if same
            && (device::dirname(p) == to_dir || to_dir == p || to_dir.starts_with(&format!("{p}/")))
        {
            continue;
        }
        let Some(from) = a.stat(p).map_err(msg)? else {
            continue;
        };
        let to = device::join(to_dir, &from.name);
        look(a, b, from, &to, &mut out, stop)?;
    }
    Ok(out)
}

/// A name in `dir` on `b` free for a file called `name`: "name (2).ext", "name (3).ext"...
pub fn free_name(b: &Device, dir: &str, name: &str) -> Result<String, String> {
    for candidate in numbered(name) {
        if b.stat(&device::join(dir, &candidate))
            .map_err(msg)?
            .is_none()
        {
            return Ok(candidate);
        }
    }
    Err(format!("No free name for {name} in {}.", b.shown(dir)))
}

/// "name (2).ext", "name (3).ext"...
fn numbered(name: &str) -> impl Iterator<Item = String> {
    let (stem, ext) = match name.rfind('.') {
        Some(i) if i > 0 => (&name[..i], &name[i..]),
        _ => (name, ""),
    };
    (2..10_000).map(move |n| format!("{stem} ({n}){ext}"))
}

/// Where `it` goes when it's kept beside the file there, and whether that's free: under the name
/// `given`, or else the first free one numbered. When `resume`, one of those that this copy made
/// before it was stopped, so it isn't made twice.
fn beside(
    a: &Device,
    b: &Device,
    it: &Item,
    given: Option<&str>,
    resume: bool,
    stop: &std::sync::atomic::AtomicBool,
) -> Result<(String, bool), String> {
    let dir = device::dirname(&it.to);
    let name = given.unwrap_or(device::basename(&it.to));
    for name in given.map(String::from).into_iter().chain(numbered(name)) {
        let to = device::join(&dir, &name);
        let Some(there) = b.stat(&to).map_err(msg)? else {
            return Ok((to, true));
        };
        if !resume || there.dir || there.size > it.size {
            continue;
        }
        let made = if crate::inside::is_inside(&it.from) && it.size <= AT_ONCE {
            let whole = a.read(&it.from).map_err(msg)?.0;
            There::of(&b.read(&to).map_err(msg)?.0, &whole) != There::Other
        } else {
            there.size == it.size && same_bytes(a, &it.from, b, &to, it.size, Some(stop))?
        };
        if made {
            return Ok((to, false));
        }
    }
    Err(format!("No free name for {name} in {}.", b.shown(&dir)))
}

/// `run_transfer`, with `choices` saying what's done with each file whose name is taken.
#[allow(clippy::too_many_arguments)]
pub fn run_transfer_choosing(
    a: &Device,
    b: &Device,
    same: bool,
    job: u32,
    paths: &[String],
    to_dir: &str,
    opts: Opts,
    choices: &Choices,
    stop: &std::sync::atomic::AtomicBool,
    emit: impl Fn(Progress),
) -> Result<TransferReport, String> {
    let combined = None;
    transfer_all(
        a, b, same, job, paths, to_dir, opts, choices, combined, stop, emit,
    )
}

/// Moves what's in the folder `from` of `dev` into its folder `into`, then removes `from` if
/// nothing is left in it. `choices` as in `run_transfer_choosing`.
#[allow(clippy::too_many_arguments)]
pub fn run_combine(
    dev: &Device,
    job: u32,
    from: &str,
    into: &str,
    opts: Opts,
    choices: &Choices,
    stop: &std::sync::atomic::AtomicBool,
    emit: impl Fn(Progress),
) -> Result<TransferReport, String> {
    let kids = dev.listdir(from).map_err(msg)?;
    let paths: Vec<String> = kids.into_iter().map(|k| k.path).collect();
    let opts = Opts {
        moving: true,
        ..opts
    };
    let combined = Some(from);
    let r = transfer_all(
        dev, dev, true, job, &paths, into, opts, choices, combined, stop, emit,
    )?;
    // One in a ZIP went as the ZIP was written.
    if !r.cancelled
        && !crate::inside::is_inside(from)
        && dev.listdir(from).is_ok_and(|k| k.is_empty())
    {
        let _ = dev.remove(from);
    }
    Ok(r)
}

/// `run_transfer_choosing`; `combined` is the folder `paths` are all of, going too when it's in
/// a ZIP and nothing is left in it.
#[allow(clippy::too_many_arguments)]
fn transfer_all(
    a: &Device,
    b: &Device,
    same: bool,
    job: u32,
    paths: &[String],
    to_dir: &str,
    opts: Opts,
    choices: &Choices,
    combined: Option<&str>,
    stop: &std::sync::atomic::AtomicBool,
    emit: impl Fn(Progress),
) -> Result<TransferReport, String> {
    let into_zip = zips::may_go(same, paths, to_dir, opts.moving)?;
    let mut report = TransferReport::default();
    let mut items = vec![];
    let mut new = vec![];
    for p in paths {
        if same
            && (device::dirname(p) == to_dir || to_dir == p || to_dir.starts_with(&format!("{p}/")))
        {
            let why = if device::dirname(p) == to_dir {
                "It's already in this folder."
            } else {
                "A folder can't go inside itself."
            };
            report
                .skipped
                .push((device::basename(p).to_string(), why.into()));
            continue;
        }
        let target = device::join(to_dir, device::basename(p));
        let free = b.stat(&target).map_err(msg)?.is_none();
        if free {
            new.push(target.clone());
        }
        // Moving to a free place on the same disk: the file system moves it whole, at once, as
        // Finder and File Explorer do. Otherwise (another disk, a phone) it's copied, then removed.
        let on_disk = !into_zip && !crate::inside::is_inside(p);
        if same && opts.moving && free && on_disk && !stop.load(Ordering::Relaxed) {
            match a.move_to(p, &target) {
                Ok(true) => {
                    report.moved += 1;
                    continue;
                }
                Ok(false) => {}
                Err(e) => {
                    report
                        .skipped
                        .push((device::basename(p).to_string(), e.to_string()));
                    continue;
                }
            }
        }
        let from = items.len();
        walk(a, p, to_dir, &mut items)?;
        // The files whose names are taken, as chosen: replaced, kept both under a free name
        // (made, for undoing it), or left out (so the folders holding them aren't emptied).
        let mut kept = vec![];
        for (k, it) in items.iter_mut().enumerate().skip(from) {
            if it.dir {
                continue;
            }
            match choices.get(&it.from) {
                Some(Choice::Replace) => it.replace = true,
                Some(c @ (Choice::KeepBoth | Choice::Named(_))) => {
                    let given = match c {
                        Choice::Named(n) => Some(n.as_str()),
                        _ => None,
                    };
                    let (to, free) = match beside(a, b, it, given, opts.resume, stop) {
                        Ok(found) => found,
                        Err(_) if stop.load(Ordering::Relaxed) => {
                            // Nothing's copied yet; some may have moved whole.
                            report.cancelled = true;
                            report.made = there_now(b, new);
                            return Ok(report);
                        }
                        Err(e) => return Err(e),
                    };
                    it.to = to;
                    if k == from && free {
                        new.push(it.to.clone());
                    }
                }
                Some(Choice::Skip) => kept.push(k),
                None => {}
            }
        }
        for k in kept.into_iter().rev() {
            let it = items.remove(k);
            report.left += 1;
            let _ = it;
        }
    }
    let from_zip = opts.moving && paths.iter().any(|p| crate::inside::is_inside(p));
    let mut report = if into_zip {
        let emptied = combined.and_then(crate::inside::split).map(|x| x.1);
        zips::into(
            a, b, same, job, to_dir, &items, opts, emptied, stop, emit, report,
        )?
    } else if from_zip {
        zips::out(a, b, same, job, &items, opts, stop, emit, report)?
    } else {
        let mut undone = vec![];
        run_items_on(
            a,
            b,
            same,
            job,
            &items,
            opts,
            stop,
            emit,
            report,
            &mut undone,
        )?
    };
    report.made = there_now(b, new);
    Ok(report)
}

/// Those of `paths` that are on `b`.
fn there_now(b: &Device, paths: Vec<String>) -> Vec<String> {
    let there = |t: &String| b.stat(t).ok().flatten().is_some();
    paths.into_iter().filter(there).collect()
}

/// Files at least this big are copied through a file on this computer instead of memory.
const PIECE: u64 = 8 * 1024 * 1024;

/// Why a file of `size` bytes isn't copied to a disk that takes files of `max` bytes at most.
fn too_big(size: u64, max: u64) -> String {
    let gb = |n: u64| format!("{:.1} GB", n as f64 / 1e9);
    format!(
        "It's {}; FAT32 disks take files up to {}. Use an exFAT or NTFS disk.",
        gb(size),
        if max == u32::MAX as u64 {
            "4 GB".to_string()
        } else {
            gb(max)
        }
    )
}

/// Copies (or moves) each item: folders are made (or merged into), files are written only where
/// nothing is there yet. In turn, but for many small files between this computer's own disks
/// (`at_once`). With `resume` (running a stopped or failed job again), a file
/// already at the target with the same size counts as done instead of skipped (a small one out of
/// a ZIP, with the same contents: one a crash cut short is written again, with a backup; one to be replaced, too, only when its
/// contents are the same); when moving, its
/// original is kept, since it isn't known that this copy is the one made from it. With `verify`,
/// a copy that reads back different is removed and reported, and its original is kept.
#[allow(clippy::too_many_arguments)]
pub fn run_items(
    a: &Device,
    b: &Device,
    job: u32,
    items: &[Item],
    opts: Opts,
    stop: &std::sync::atomic::AtomicBool,
    emit: impl Fn(Progress),
    report: TransferReport,
) -> Result<TransferReport, String> {
    let mut undone = vec![];
    run_items_on(
        a,
        b,
        false,
        job,
        items,
        opts,
        stop,
        emit,
        report,
        &mut undone,
    )
}

/// As `run_items`; `within` when `a` and `b` are one device: a moved file's original then goes
/// without a backup once its copy reads back the same (`Device::remove_moved`). The items not
/// done, by their place in the list, go in `undone`.
#[allow(clippy::too_many_arguments)]
fn run_items_on(
    a: &Device,
    b: &Device,
    within: bool,
    job: u32,
    items: &[Item],
    opts: Opts,
    stop: &std::sync::atomic::AtomicBool,
    emit: impl Fn(Progress),
    mut report: TransferReport,
    undone: &mut Vec<usize>,
) -> Result<TransferReport, String> {
    let moving = opts.moving;
    let run = Run {
        a,
        b,
        within,
        opts,
        // Streamed only between two devices: one device's lock would be taken twice.
        streams: opts.stream && !within && a.streams() && b.streams(),
        // Where the device copied to could fetch the files itself.
        reach: (opts.direct && !within)
            .then(|| a.reach())
            .flatten()
            .filter(|r| b.fetches(r)),
        here: a.kind() == "pc" && b.kind() == "pc",
        limit: Default::default(),
        // A move changes the ZIP, which can't be open then.
        held: (!moving).then(Held::default),
        stop,
    };
    let at_once = at_once(a, b, items, opts);
    let mut t = Tally {
        p: Progress {
            job,
            files_done: 0,
            files_total: items.iter().filter(|i| !i.dir).count() as u32,
            bytes_done: 0,
            bytes_total: items.iter().map(|i| i.size).sum(),
            current: String::new(),
        },
        skipped: vec![],
        backups: vec![],
        emptied: vec![],
        already: vec![],
    };
    // Folders that couldn't be made, so what's inside them is skipped too.
    let mut failed: Vec<String> = vec![];
    // Folders made here for those on this computer's disks.
    let mut new_folders: Vec<usize> = vec![];
    // With several at once, the folders are made first, and the files wait for them.
    let (mut small, mut rest) = (vec![], vec![]);
    // Those of an archive gone through once wait for the folders too.
    let passes = packed::passes(a, items);
    let in_pass: HashSet<usize> = passes.iter().flat_map(|p| &p.which).copied().collect();
    let mut waiting: HashSet<usize> = HashSet::new();
    for (i, it) in items.iter().enumerate() {
        if stop.load(Ordering::Relaxed) {
            report.cancelled = true;
            break;
        }
        if failed.iter().any(|f| it.from.starts_with(&format!("{f}/"))) {
            undone.push(i);
            continue;
        }
        if !it.dir {
            if in_pass.contains(&i) {
                waiting.insert(i);
            } else if at_once > 1 && (is_small(it) || run.held(it).is_some()) {
                small.push(i);
            } else if at_once > 1 {
                rest.push(i);
            } else {
                run.one_by_one(i, it, &mut t, &mut report, &emit);
            }
            continue;
        }
        let name = device::basename(&it.from).to_string();
        t.p.current = name.clone();
        emit(t.p.clone());
        match b.stat(&it.to).map_err(msg)? {
            Some(e) if e.dir => {}
            Some(_) => {
                let why = "A file with that name is already there.".into();
                t.skipped.push((i, name, why));
                failed.push(it.from.clone());
                continue;
            }
            None => {
                if let Err(e) = b.mkdir(&it.to) {
                    t.skipped.push((i, name, e.to_string()));
                    failed.push(it.from.clone());
                    continue;
                }
                if run.keeps(it) {
                    let (from, to) = (native(&it.from), native(&it.to));
                    if let Err(e) = crate::platform::begin_folder(&from, &to) {
                        t.skipped.push((i, name, format!("{}: {e}", it.to)));
                        failed.push(it.from.clone());
                        continue;
                    }
                    new_folders.push(i);
                }
            }
        }
        if moving {
            t.emptied.push(it.from.clone());
        }
    }
    if !report.cancelled && !small.is_empty() {
        let small = spread(items, &small);
        let at = std::sync::atomic::AtomicUsize::new(0);
        let next = || {
            let i = *small.get(at.fetch_add(1, Ordering::Relaxed))?;
            Some((i, None))
        };
        let threads = at_once.min(small.len());
        let tell = std::sync::mpsc::channel();
        run.together(threads, items, &next, tell, &mut t, &mut report, &emit);
    }
    for pass in passes {
        // Those there already, resuming, are only counted.
        let there = |i: &usize| {
            let it = &items[*i];
            let same = |e: &Entry| !e.dir && e.size == it.size;
            opts.resume && matches!(b.stat(&it.to), Ok(Some(e)) if same(&e))
        };
        let (mut left, which): (Vec<usize>, Vec<usize>) = pass
            .which
            .iter()
            .copied()
            .filter(|i| waiting.contains(i))
            .partition(there);
        if !report.cancelled && !which.is_empty() {
            let threads = match opts.at_once {
                _ if !(a.writes_together() && b.writes_together()) => 1,
                Some(n) => n.max(1),
                None => crate::platform::copy_threads(&[device::dirname(&items[which[0]].to)]),
            };
            let threads = threads.min(which.len());
            left.extend(run.pass(&pass, &which, threads, items, &mut t, &mut report, &emit));
        }
        rest.extend(left);
    }
    for i in rest {
        if report.cancelled || stop.load(Ordering::Relaxed) {
            report.cancelled = true;
            break;
        }
        run.one_by_one(i, &items[i], &mut t, &mut report, &emit);
    }
    // Those being copied when it was stopped, with none left to start after them.
    report.cancelled |= stop.load(Ordering::Relaxed) && t.skipped.iter().any(|s| s.2 == STOPPED);
    // What the folders made have besides, once their files are in (deepest first): permissions
    // may forbid writing there, and each file changed the date.
    for &i in new_folders.iter().rev() {
        let it = &items[i];
        if let Err(e) = crate::platform::finish_folder(&native(&it.from), &native(&it.to)) {
            let name = device::basename(&it.from).to_string();
            t.emptied.retain(|d| *d != it.from);
            t.skipped
                .push((i, name, format!("Its permissions weren't kept: {e}")));
        }
    }
    // In the items' order, whichever was done first.
    t.skipped.sort_by_key(|(i, _, _)| *i);
    t.backups.sort_by_key(|(i, _)| *i);
    undone.extend(t.skipped.iter().map(|s| s.0));
    undone.extend(t.already);
    let skipped = t.skipped.into_iter().map(|(_, name, why)| (name, why));
    report.skipped.extend(skipped);
    report.backups.extend(t.backups.into_iter().map(|(_, b)| b));
    if !report.cancelled {
        for d in t.emptied.iter().rev() {
            // Only empty folders are removed; anything left behind keeps its folder.
            let _ = a.remove(d);
        }
    }
    t.p.current = String::new();
    emit(t.p);
    Ok(report)
}

/// The most bytes a new file out of a ZIP has to be written under its own name at once.
const AT_ONCE: u64 = 1 << 20;

/// What's at a file's place when a stopped copy is run again.
#[derive(Debug, PartialEq)]
enum There {
    Whole,
    /// The copy, as a crash or a power cut leaves it: it ends early, or parts are still zeros.
    Cut,
    /// Another file, which isn't the copy's to write over.
    Other,
}

impl There {
    fn of(there: &[u8], whole: &[u8]) -> There {
        /// What disks write at a time.
        const BLOCK: usize = 4096;
        if there == whole {
            return There::Whole;
        }
        let cut = there.len() <= whole.len()
            && there.chunks(BLOCK).zip(whole.chunks(BLOCK)).all(|(t, w)| {
                let same = t.iter().zip(w).take_while(|(t, w)| t == w).count();
                t[same..].iter().all(|b| *b == 0)
            });
        if cut { There::Cut } else { There::Other }
    }
}

/// Why a file wasn't written.
fn conflict(e: DevError) -> String {
    match e {
        DevError::Conflict(_) => "Already there.".to_string(),
        e => e.to_string(),
    }
}

/// Whether the file may be copied beside others: held in memory whole, and in no archive but a
/// ZIP on the disk, where each file is unpacked on its own (another archive would be read from
/// its start for each).
fn is_small(it: &Item) -> bool {
    use crate::{inside, preview::archive::packed};
    it.size < PIECE
        && inside::split(&it.from)
            .is_none_or(|(zip, _)| !packed::only_read(zip) && !inside::is_inside(zip))
}

/// How many small files to copy at once: more than one only when both ends are this computer's
/// and take it, and there are enough of them to be worth asking what the disks are.
fn at_once(a: &Device, b: &Device, items: &[Item], opts: Opts) -> usize {
    const WORTH_IT: usize = 200;
    if !(a.writes_together() && b.writes_together()) {
        return 1;
    }
    if let Some(n) = opts.at_once {
        return n.max(1);
    }
    let small = items.iter().filter(|i| !i.dir && is_small(i)).count();
    // Big files unpacked keep a processor busy each, so two are enough.
    let big = |i: &&Item| !i.dir && i.size >= PIECE && Held::takes(a, &i.from);
    if small < WORTH_IT && (opts.moving || items.iter().filter(big).take(2).count() < 2) {
        return 1;
    }
    // The folders the items were picked in and go to; what's inside those is on the same disks.
    let inner: HashSet<&str> = items
        .iter()
        .filter(|i| i.dir)
        .map(|i| i.from.as_str())
        .collect();
    let mut dirs: Vec<String> = items
        .iter()
        .filter(|i| !inner.contains(device::dirname(&i.from).as_str()))
        .flat_map(|i| {
            let from = if i.dir {
                i.from.clone()
            } else {
                device::dirname(&i.from)
            };
            [from, device::dirname(&i.to)]
        })
        .collect();
    dirs.sort();
    dirs.dedup();
    crate::platform::copy_threads(&dirs)
}

/// The files at `which`, one from each folder in turn: threads writing in one folder hold each
/// other up.
fn spread(items: &[Item], which: &[usize]) -> Vec<usize> {
    let mut seen: HashMap<String, usize> = HashMap::new();
    let mut turns: Vec<(usize, usize)> = which
        .iter()
        .map(|&i| {
            let n = seen.entry(device::dirname(&items[i].to)).or_default();
            *n += 1;
            (*n, i)
        })
        .collect();
    turns.sort();
    turns.into_iter().map(|(_, i)| i).collect()
}

/// What `run_items_on` keeps count of. What was skipped and backed up goes by the item's place
/// in the list, as several copied at once don't finish in order.
struct Tally {
    p: Progress,
    skipped: Vec<(usize, String, String)>,
    backups: Vec<(usize, String)>,
    /// Folders whose contents were all moved, removed afterwards (deepest first).
    emptied: Vec<String>,
    /// Resuming: the items that were there already.
    already: Vec<usize>,
}

/// What came of one file.
enum Done {
    Copied,
    /// Resuming: it was there already.
    Already,
    Skipped(String),
}

impl Tally {
    /// Counts a file as finished; `counted` of its bytes were counted as they were read.
    fn finished(
        &mut self,
        i: usize,
        it: &Item,
        done: Done,
        backups: Vec<String>,
        counted: u64,
        report: &mut TransferReport,
    ) {
        if !matches!(done, Done::Copied) {
            // Its original stays, so the folders holding it aren't emptied.
            self.emptied
                .retain(|d| !it.from.starts_with(&format!("{d}/")));
        }
        match done {
            Done::Copied => report.copied += 1,
            Done::Already => {
                report.already += 1;
                self.already.push(i);
            }
            Done::Skipped(why) => {
                let name = device::basename(&it.from).to_string();
                self.skipped.push((i, name, why));
            }
        }
        self.backups.extend(backups.into_iter().map(|b| (i, b)));
        self.p.files_done += 1;
        self.p.bytes_done += it.size.saturating_sub(counted);
    }
}

/// What the threads of `Run::together` tell the one that started them.
enum Told {
    Started(usize),
    Read(u64),
    Finished(usize, Done, Vec<String>, u64),
    Stopped,
}

/// One run of `run_items_on`: what each of its files needs.
struct Run<'a> {
    a: &'a Device,
    b: &'a Device,
    within: bool,
    opts: Opts,
    streams: bool,
    reach: Option<device::Reach>,
    /// Whether both ends are this computer's own disks.
    here: bool,
    /// The biggest file the disk copied to takes (FAT's 4 GB), asked once, for the first file.
    limit: std::sync::OnceLock<Option<u64>>,
    /// The ZIPs copied out of, open until the run ends.
    held: Option<Held>,
    stop: &'a std::sync::atomic::AtomicBool,
}

impl Run<'_> {
    /// Whether folder `it` is copied between this computer's own disks, from no archive.
    fn keeps(&self, it: &Item) -> bool {
        self.here && !crate::inside::is_inside(&it.from) && !crate::inside::is_inside(&it.to)
    }

    fn one_by_one(
        &self,
        i: usize,
        it: &Item,
        t: &mut Tally,
        report: &mut TransferReport,
        emit: &impl Fn(Progress),
    ) {
        t.p.current = device::basename(&it.from).to_string();
        emit(t.p.clone());
        let (mut backups, mut counted) = (vec![], 0);
        let done = self.file(it, None, &mut backups, &mut |n| {
            counted += n;
            t.p.bytes_done += n;
            emit(t.p.clone());
        });
        t.finished(i, it, done, backups, counted, report);
    }

    /// Copies the files that `next` gives, until there are no more, on `threads` threads: each
    /// by its place in the list, unpacked already when it comes from an archive gone through
    /// once. They only copy: this thread counts and calls `emit`.
    #[allow(clippy::too_many_arguments)]
    fn together(
        &self,
        threads: usize,
        items: &[Item],
        next: &(impl Fn() -> Option<(usize, Option<packed::Given>)> + Sync),
        (tell, told): (Sender<Told>, Receiver<Told>),
        t: &mut Tally,
        report: &mut TransferReport,
        emit: &impl Fn(Progress),
    ) {
        let over = std::sync::atomic::AtomicBool::new(false);
        // A number asked for is kept to.
        let pace = pace::Pace::new(threads, self.opts.at_once.is_none());
        std::thread::scope(|s| {
            for n in 0..threads {
                let (tell, over, pace) = (tell.clone(), &over, &pace);
                s.spawn(move || {
                    loop {
                        // One too many for now waits, unless there's nothing left to wait for.
                        while !pace.lets(n) {
                            if over.load(Ordering::Relaxed) || self.stop.load(Ordering::Relaxed) {
                                return;
                            }
                            std::thread::sleep(std::time::Duration::from_millis(20));
                        }
                        let Some((i, given)) = next() else {
                            over.store(true, Ordering::Relaxed);
                            return;
                        };
                        if self.stop.load(Ordering::Relaxed) {
                            let _ = tell.send(Told::Stopped);
                            // Whoever hands them on isn't left waiting for them to be taken.
                            while next().is_some() {}
                            return;
                        }
                        let _ = tell.send(Told::Started(i));
                        let before = given.as_ref().map_or(0, |g| g.counted);
                        let (mut backups, mut counted) = (vec![], before);
                        let done = self.file(&items[i], given, &mut backups, &mut |n| {
                            counted += n;
                            let _ = tell.send(Told::Read(n));
                        });
                        let _ = tell.send(Told::Finished(i, done, backups, counted));
                        pace.look();
                    }
                });
            }
            // The threads hold the others, so this ends when they do.
            drop(tell);
            for m in told {
                match m {
                    Told::Started(i) => {
                        t.p.current = device::basename(&items[i].from).to_string();
                        emit(t.p.clone());
                    }
                    Told::Read(n) => {
                        t.p.bytes_done += n;
                        emit(t.p.clone());
                    }
                    Told::Finished(i, done, backups, counted) => {
                        t.finished(i, &items[i], done, backups, counted, report);
                    }
                    Told::Stopped => report.cancelled = true,
                }
            }
        });
    }

    /// Copies (or moves) one file; `moved` is told of the bytes as they're read. A backup made is
    /// added to `backups` even when the copy then fails. `given`: its contents, unpacked already.
    fn file(
        &self,
        it: &Item,
        given: Option<packed::Given>,
        backups: &mut Vec<String>,
        moved: &mut dyn FnMut(u64),
    ) -> Done {
        let b = self.b;
        let mut again = false;
        if self.opts.resume
            && let Ok(Some(e)) = b.stat(&it.to)
        {
            // Replacing: a different file there is what's to be replaced, so it goes on.
            let found = match e.size == it.size {
                _ if e.dir => None,
                same if same || e.size < it.size => self.left_by_a_crash(it).or(Some(match same {
                    true => There::Whole,
                    false => There::Other,
                })),
                _ => Some(There::Other),
            };
            let replace = self.opts.replace || it.replace;
            match found {
                // One to be replaced can be as long as the one coming: only the same bytes say
                // it was done.
                Some(There::Whole) if replace && it.size > 0 => {
                    let stop = Some(self.stop);
                    match same_bytes(self.a, &it.from, b, &it.to, it.size, stop) {
                        Ok(true) => return Done::Already,
                        Err(_) if self.stop.load(Ordering::Relaxed) => {
                            return Done::Skipped(STOPPED.into());
                        }
                        _ => {}
                    }
                }
                Some(There::Whole) => return Done::Already,
                Some(There::Cut) => again = true,
                Some(There::Other) if !replace => {
                    let why = "A different file with this name is already there.";
                    return Done::Skipped(why.into());
                }
                _ => {}
            }
        }
        let cut;
        let it = if again {
            cut = Item {
                replace: true,
                ..Item::file(it.from.clone(), it.to.clone(), it.size)
            };
            &cut
        } else {
            it
        };
        let max = *self
            .limit
            .get_or_init(|| b.max_file_size(&device::dirname(&it.to)));
        if let Some(max) = max.filter(|m| it.size > *m) {
            return Done::Skipped(too_big(it.size, max));
        }
        match self.copy(it, given, backups, moved) {
            Ok(()) => Done::Copied,
            Err(e) => Done::Skipped(e),
        }
    }

    /// The ZIPs held open, when the file is copied out of one to a disk of this computer's.
    fn held(&self, it: &Item) -> Option<&Held> {
        let held = self.held.as_ref()?;
        (self.here && Held::takes(self.a, &it.from) && !crate::inside::is_inside(&it.to))
            .then_some(held)
    }

    /// What the file at `it.to` is, by its contents: only for those written under their own name
    /// at once (`Device::write_copy`), which a crash can leave cut short. None for the others, or
    /// when either can't be read.
    fn left_by_a_crash(&self, it: &Item) -> Option<There> {
        if it.size > AT_ONCE {
            return None;
        }
        let whole = self.held(it)?.read(self.a, &it.from, AT_ONCE)?;
        let there = self.b.read(&it.to).ok()?.0;
        Some(There::of(&there, &whole))
    }

    /// Unpacks a big file in a ZIP straight to its place; None, with nothing done, when it can't
    /// be read that way.
    fn unzip(
        &self,
        it: &Item,
        create: bool,
        moved: &mut dyn FnMut(u64),
    ) -> Option<Result<(device::WriteResult, Copied), String>> {
        self.held(it)?.unpack(self.a, &it.from, |from| {
            let mut from = unzip::Watched {
                from,
                name: device::basename(&it.from),
                stop: self.stop,
                moved,
                hash: self.opts.verify.then(blake3::Hasher::new),
                failed: None,
            };
            let w = self
                .b
                .write_reader(&it.to, &mut from, it.size, None, create);
            if let Some(why) = from.failed {
                return Err(why);
            }
            let hash = from.hash.map(|h| h.finalize());
            Ok((w.map_err(conflict)?, Copied::Streamed(hash)))
        })
    }

    fn copy(
        &self,
        it: &Item,
        given: Option<packed::Given>,
        backups: &mut Vec<String>,
        mut moved: &mut dyn FnMut(u64),
    ) -> Result<(), String> {
        let Run {
            a, b, within, stop, ..
        } = *self;
        let Opts { moving, verify, .. } = self.opts;
        let replace = self.opts.replace || it.replace;
        let fetched = match &self.reach {
            Some(r) if !crate::inside::is_inside(&it.from) => b
                .write_fetched(&it.to, r, &it.from, it.size, None, !replace)
                .map_err(conflict)?,
            _ => None,
        };
        // A big file goes through a file on this computer rather than memory.
        let (w, copied) = if let Some(packed::Given { copied, counted }) = given {
            let w = match &copied {
                Copied::File(f) => b.write_from(&it.to, &f.path, None, !replace),
                Copied::Bytes(data) => b.write(&it.to, data, None, !replace),
                _ => return Err("It wasn't unpacked.".into()),
            }
            .map_err(conflict)?;
            moved(it.size.saturating_sub(counted));
            (w, copied)
        } else if let Some(w) = fetched {
            moved(it.size);
            (w, Copied::Fetched(it.from.clone()))
        } else if self.here && !crate::inside::is_inside(&it.from) {
            // The system's own copy, which takes along what a file has besides its contents. A
            // link in its place is replaced: writing through one that leads to the original
            // would leave a move with neither.
            let from = Spooled::of(a, &it.from, stop, &mut moved)?;
            let w = b
                .write_whole(&it.to, &from.path, None, !replace, false)
                .map_err(conflict)?;
            moved(it.size);
            (w, Copied::File(from))
        } else if it.size < PIECE {
            // Small enough to be written in one go, before anything could stop it half way.
            let held = self.held(it).and_then(|h| h.read(a, &it.from, PIECE));
            let straight = held.as_ref().is_some_and(|d| d.len() as u64 <= AT_ONCE) && !replace;
            let data = match held {
                Some(data) => data,
                None => a.read(&it.from).map_err(msg)?.0,
            };
            moved(data.len() as u64);
            let w = if straight {
                b.write_copy(&it.to, &data)
            } else {
                b.write(&it.to, &data, None, !replace)
            };
            (w.map_err(conflict)?, Copied::Bytes(data))
        } else if self.streams && !crate::inside::is_inside(&it.from) {
            let (w, hash) = stream::copy(a, b, it, !replace, stop, &mut moved).map_err(conflict)?;
            (w, Copied::Streamed(Some(hash)))
        } else if let Some(done) = self.unzip(it, !replace, moved) {
            done?
        } else {
            let from = Spooled::of(a, &it.from, stop, &mut moved)?;
            (
                b.write_from(&it.to, &from.path, None, !replace)
                    .map_err(conflict)?,
                Copied::File(from),
            )
        };
        if let Some(bk) = w.backup {
            backups.push(bk);
        }
        // A move on one device checks its copy whatever `verify` says: its original then
        // goes without a backup, as the file is still on the device, at its new place.
        if (verify || (moving && within)) && !copied.matches(a, b, &it.to, stop)? {
            if replace {
                return Err("The copy didn't match the original. The file it replaced is in Backups; try again.".into());
            }
            // Not left looking like a finished copy (a retry would count it as done).
            let _ = b.remove(&it.to);
            return Err(
                "The copy didn't match the original, so it was removed. Try again; if it keeps happening, the cable or the device may be faulty.".into()
            );
        }
        if moving && within {
            a.remove_moved(&it.from, &it.to)
                .map_err(|e| format!("Copied, but the original wasn't removed: {e}"))?;
        } else if moving {
            // Between devices the original is backed up on the computer, whatever happens to
            // the device the copy went to.
            if let Some(bk) = a
                .remove(&it.from)
                .map_err(|e| format!("Copied, but the original wasn't removed: {e}"))?
            {
                backups.push(bk);
            }
        }
        Ok(())
    }
}

/// How a folder differs from another, by relative path. Files are compared by size only (times
/// aren't kept the same across devices).
#[derive(Default)]
pub struct Comparison {
    /// What's missing from the target, ready to copy: whole missing folders, with their contents.
    missing: Vec<Item>,
    /// Files on both sides with different sizes, or a file on one side and a folder on the other.
    differ: Vec<String>,
    /// The files of `differ` that are files on both sides, ready to replace the target's.
    changed: Vec<Item>,
    /// Only in the target.
    extra: Vec<String>,
    same: u32,
}

pub fn compare_dirs(
    a: &Device,
    a_dir: &str,
    b: &Device,
    b_dir: &str,
    rel: &str,
    hidden: bool,
    out: &mut Comparison,
) -> Result<(), String> {
    let shown = |e: &device::Entry| hidden || !e.is_hidden();
    let mut ahead = ahead::Ahead::of_both(a, a_dir, b, b_dir, shown);
    compare_in(a, a_dir, b, b_dir, rel, hidden, &mut ahead, out)
}

#[allow(clippy::too_many_arguments)]
fn compare_in(
    a: &Device,
    a_dir: &str,
    b: &Device,
    b_dir: &str,
    rel: &str,
    hidden: bool,
    ahead: &mut (ahead::Ahead, ahead::Ahead),
    out: &mut Comparison,
) -> Result<(), String> {
    let shown = |e: &device::Entry| hidden || !e.is_hidden();
    let mine: Vec<_> = ahead
        .0
        .listdir(a, a_dir)
        .map_err(msg)?
        .into_iter()
        .filter(shown)
        .collect();
    let theirs: HashMap<String, device::Entry> = ahead
        .1
        .listdir(b, b_dir)
        .map_err(msg)?
        .into_iter()
        .filter(shown)
        .map(|e| (e.name.clone(), e))
        .collect();
    let r = |name: &str| {
        if rel.is_empty() {
            name.to_string()
        } else {
            format!("{rel}/{name}")
        }
    };
    for e in &mine {
        match theirs.get(&e.name) {
            None => walk(a, &e.path, b_dir, &mut out.missing)?,
            Some(t) if t.dir && e.dir => {
                compare_in(a, &e.path, b, &t.path, &r(&e.name), hidden, ahead, out)?
            }
            Some(t) if !t.dir && !e.dir && t.size == e.size => out.same += 1,
            Some(t) => {
                if !t.dir && !e.dir {
                    out.changed.push(Item {
                        from: e.path.clone(),
                        to: t.path.clone(),
                        dir: false,
                        size: e.size,
                        mtime: e.mtime,
                        replace: true,
                    });
                }
                out.differ.push(r(&e.name));
            }
        }
    }
    let names: std::collections::HashSet<&str> = mine.iter().map(|e| e.name.as_str()).collect();
    let mut extra: Vec<_> = theirs
        .keys()
        .filter(|n| !names.contains(n.as_str()))
        .map(|n| r(n))
        .collect();
    extra.sort();
    out.extra.extend(extra);
    Ok(())
}

#[derive(Serialize, Clone)]
pub struct CompareReport {
    /// Files and folders to copy (counting everything in missing folders).
    pub files: u32,
    pub folders: u32,
    pub bytes: u64,
    pub differ: Vec<String>,
    /// Of `differ`, the files an update would replace, and their size.
    pub changed: u32,
    pub changed_bytes: u64,
    pub extra: Vec<String>,
    pub same: u32,
}

/// How each item in one folder stands against the item of the same name in the other: "only"
/// (nothing of that name there), "same", "newer" or "older" (by date modified, when they differ),
/// or "differs" (different but just as new, or a file against a folder).
#[derive(Serialize, Default)]
pub struct Marks {
    pub a: HashMap<String, &'static str>,
    pub b: HashMap<String, &'static str>,
}

/// Whether two files of the same size hold the same bytes, read in parts. An error when `stop`
/// is set before that's known.
fn same_bytes(
    a: &Device,
    a_path: &str,
    b: &Device,
    b_path: &str,
    size: u64,
    stop: Option<&std::sync::atomic::AtomicBool>,
) -> Result<bool, String> {
    const PART: u64 = 4 << 20;
    let mut at = 0;
    while at < size {
        if stop.is_some_and(|s| s.load(Ordering::Relaxed)) {
            return Err(STOPPED.into());
        }
        let len = PART.min(size - at);
        if a.read_range(a_path, at, len).map_err(msg)?
            != b.read_range(b_path, at, len).map_err(msg)?
        {
            return Ok(false);
        }
        at += len;
    }
    Ok(true)
}

pub fn mark_dirs(
    a: &Device,
    a_dir: &str,
    b: &Device,
    b_dir: &str,
    hidden: bool,
    content: bool,
) -> Result<Marks, String> {
    let shown = |e: &device::Entry| hidden || !e.is_hidden();
    let mine: Vec<_> = a
        .listdir(a_dir)
        .map_err(msg)?
        .into_iter()
        .filter(shown)
        .collect();
    let theirs: HashMap<String, device::Entry> = b
        .listdir(b_dir)
        .map_err(msg)?
        .into_iter()
        .filter(shown)
        .map(|e| (e.name.clone(), e))
        .collect();
    let mut m = Marks::default();
    for e in &mine {
        let Some(t) = theirs.get(&e.name) else {
            m.a.insert(e.name.clone(), "only");
            continue;
        };
        let by_date = || match e.mtime.cmp(&t.mtime) {
            std::cmp::Ordering::Greater => ("newer", "older"),
            std::cmp::Ordering::Less => ("older", "newer"),
            std::cmp::Ordering::Equal => ("differs", "differs"),
        };
        let (x, y) = match (e.dir, t.dir) {
            (true, true) => {
                let mut c = Comparison::default();
                compare_dirs(a, &e.path, b, &t.path, "", hidden, &mut c)?;
                if c.missing.is_empty() && c.differ.is_empty() && c.extra.is_empty() {
                    ("same", "same")
                } else {
                    ("differs", "differs")
                }
            }
            (false, false) if e.size != t.size => by_date(),
            (false, false) if content && !same_bytes(a, &e.path, b, &t.path, e.size, None)? => {
                by_date()
            }
            (false, false) => ("same", "same"),
            _ => ("differs", "differs"),
        };
        m.a.insert(e.name.clone(), x);
        m.b.insert(t.name.clone(), y);
    }
    for name in theirs.keys() {
        m.b.entry(name.clone()).or_insert("only");
    }
    Ok(m)
}

pub fn refuse_nested(same: bool, from_dir: &str, to_dir: &str) -> Result<(), String> {
    let inside =
        |x: &str, y: &str| x == y || x.starts_with(&format!("{}/", y.trim_end_matches('/')));
    if same && (inside(from_dir, to_dir) || inside(to_dir, from_dir)) {
        return Err("Pick two separate folders: one is inside the other.".into());
    }
    Ok(())
}

/// How `sync` treats the target.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum SyncMode {
    /// Only copy what's missing.
    Copy,
    /// Also replace files that differ (each backed up first).
    Update,
    /// Also remove what's only in the target (backed up first): the target ends up like the source.
    Mirror,
}

/// The work of `sync`, apart from the app. In `Mirror` mode only the `remove` paths (relative to
/// `to_dir`, as `compare` listed them) that are still only in the target are removed, so nothing
/// goes that wasn't shown first.
#[allow(clippy::too_many_arguments)]
pub fn run_sync(
    a: &Device,
    b: &Device,
    from_dir: &str,
    to_dir: &str,
    hidden: bool,
    mode: SyncMode,
    remove: &[String],
    job: u32,
    opts: Opts,
    stop: &std::sync::atomic::AtomicBool,
    emit: impl Fn(Progress),
) -> Result<TransferReport, String> {
    let mut c = Comparison::default();
    compare_dirs(a, from_dir, b, to_dir, "", hidden, &mut c)?;
    let mut items = c.missing;
    if mode != SyncMode::Copy {
        items.append(&mut c.changed);
    }
    let mut report = run_items(
        a,
        b,
        job,
        &items,
        opts,
        stop,
        emit,
        TransferReport::default(),
    )?;
    if mode == SyncMode::Mirror && !report.cancelled {
        for rel in remove.iter().filter(|r| c.extra.contains(r)) {
            if stop.load(Ordering::Relaxed) {
                report.cancelled = true;
                break;
            }
            match crate::files::remove_all(b, &device::join(to_dir, rel)) {
                Ok(_) => report.removed += 1,
                Err(e) => report
                    .skipped
                    .push((rel.clone(), format!("Not removed: {e}"))),
            }
        }
    }
    Ok(report)
}

/// What syncing `to_dir` (on `b`) from `from_dir` (on `a`) would copy, and what differs.
pub fn compare_report(
    a: &Device,
    from_dir: &str,
    b: &Device,
    to_dir: &str,
    hidden: bool,
) -> Result<CompareReport, String> {
    let mut c = Comparison::default();
    compare_dirs(a, from_dir, b, to_dir, "", hidden, &mut c)?;
    Ok(CompareReport {
        files: c.missing.iter().filter(|i| !i.dir).count() as u32,
        folders: c.missing.iter().filter(|i| i.dir).count() as u32,
        bytes: c.missing.iter().map(|i| i.size).sum(),
        differ: c.differ,
        changed: c.changed.len() as u32,
        changed_bytes: c.changed.iter().map(|i| i.size).sum(),
        extra: c.extra,
        same: c.same,
    })
}

#[cfg(test)]
mod tests;

mod ahead;
mod pace;
// Without `archive` no archive is gone through once, so what does it is never used.
#[cfg_attr(not(feature = "archive"), allow(dead_code))]
mod packed;
mod stream;
mod unzip;
mod zips;
