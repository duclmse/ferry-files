//! Copying and moving between devices (folders too, never replacing a file), comparing two
//! folders and syncing them, with progress and cancel.

use super::*;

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
}

/// One file or folder to make at the target, found by walking the sources.
pub struct Item {
    from: String,
    to: String,
    dir: bool,
    size: u64,
    /// Write over the file at `to` (backed up first), whatever `Opts::replace` says.
    replace: bool,
}

impl Item {
    /// A file to copy from `from` to `to`.
    pub fn file(from: String, to: String, size: u64) -> Item {
        Item {
            from,
            to,
            dir: false,
            size,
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
        replace: false,
    });
    if st.dir {
        let mut kids = dev.listdir(from).map_err(msg)?;
        kids.sort_by(|a, b| a.name.cmp(&b.name));
        for k in kids {
            walk(dev, &k.path, &to, out)?;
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
}

/// What a file copy wrote: the bytes, or (for a big file) a file on this computer holding them.
enum Copied {
    Bytes(Vec<u8>),
    File(Spooled),
    /// Passed straight from one device to the other (`stream`): the hash of what went.
    Streamed(blake3::Hash),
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
                Ok(back.0.finalize() == *hash)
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
struct Spooled {
    path: std::path::PathBuf,
    temp: bool,
}

impl Spooled {
    fn of(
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

    fn temp() -> Spooled {
        static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let n = N.fetch_add(1, Ordering::Relaxed);
        Spooled {
            path: std::env::temp_dir().join(format!("ferry-files-copy-{}-{n}", std::process::id())),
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
#[derive(Clone, Debug, PartialEq, Eq)]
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
    let (stem, ext) = match name.rfind('.') {
        Some(i) if i > 0 => (&name[..i], &name[i..]),
        _ => (name, ""),
    };
    for n in 2..10_000 {
        let candidate = format!("{stem} ({n}){ext}");
        if b.stat(&device::join(dir, &candidate))
            .map_err(msg)?
            .is_none()
        {
            return Ok(candidate);
        }
    }
    Err(format!("No free name for {name} in {}.", b.shown(dir)))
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
        if same && opts.moving && free && !stop.load(Ordering::Relaxed) {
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
                Some(Choice::KeepBoth) => {
                    let dir = device::dirname(&it.to);
                    let name = free_name(b, &dir, device::basename(&it.to))?;
                    it.to = device::join(&dir, &name);
                    if k == from {
                        new.push(it.to.clone());
                    }
                }
                Some(Choice::Named(n)) => {
                    let dir = device::dirname(&it.to);
                    let taken = b.stat(&device::join(&dir, n)).map_err(msg)?.is_some();
                    let name = if taken {
                        free_name(b, &dir, n)?
                    } else {
                        n.clone()
                    };
                    it.to = device::join(&dir, &name);
                    if k == from {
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
    let mut report = run_items_on(a, b, same, job, &items, opts, stop, emit, report)?;
    report.made = new
        .into_iter()
        .filter(|t| b.stat(t).ok().flatten().is_some())
        .collect();
    Ok(report)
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

/// Copies (or moves) each item in turn: folders are made (or merged into), files are written
/// only where nothing is there yet. With `resume` (running a stopped or failed job again), a file
/// already at the target with the same size counts as done instead of skipped; when moving, its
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
    run_items_on(a, b, false, job, items, opts, stop, emit, report)
}

/// As `run_items`; `within` when `a` and `b` are one device: a moved file's original then goes
/// without a backup once its copy reads back the same (`Device::remove_moved`).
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
) -> Result<TransferReport, String> {
    let Opts {
        moving,
        resume,
        verify,
        replace,
        stream,
        direct,
    } = opts;
    // Streamed only between two devices: one device's lock would be taken twice.
    let streams = stream && !within && a.streams() && b.streams();
    // Where the device copied to could fetch the files itself.
    let reach = (direct && !within)
        .then(|| a.reach())
        .flatten()
        .filter(|r| b.fetches(r));
    let files_total = items.iter().filter(|i| !i.dir).count() as u32;
    let bytes_total: u64 = items.iter().map(|i| i.size).sum();
    let mut p = Progress {
        job,
        files_done: 0,
        files_total,
        bytes_done: 0,
        bytes_total,
        current: String::new(),
    };
    // Folders that couldn't be made, so what's inside them is skipped too.
    let mut failed: Vec<String> = vec![];
    // Folders whose contents were all moved, removed afterwards (deepest first).
    let mut emptied: Vec<String> = vec![];
    // The biggest file the disk copied to takes (FAT's 4 GB), asked once, before the first file.
    let mut limit = None::<Option<u64>>;
    for it in items {
        if stop.load(Ordering::Relaxed) {
            report.cancelled = true;
            break;
        }
        let name = device::basename(&it.from).to_string();
        let replace = replace || it.replace;
        if failed.iter().any(|f| it.from.starts_with(&format!("{f}/"))) {
            continue;
        }
        p.current = name.clone();
        emit(p.clone());
        if it.dir {
            match b.stat(&it.to).map_err(msg)? {
                Some(e) if e.dir => {}
                Some(_) => {
                    report
                        .skipped
                        .push((name, "A file with that name is already there.".into()));
                    failed.push(it.from.clone());
                    continue;
                }
                None => {
                    if let Err(e) = b.mkdir(&it.to) {
                        report.skipped.push((name, e.to_string()));
                        failed.push(it.from.clone());
                        continue;
                    }
                }
            }
            if moving {
                emptied.push(it.from.clone());
            }
            continue;
        }
        if resume {
            if let Ok(Some(e)) = b.stat(&it.to) {
                // Replacing: a different file there is what's to be replaced, so it goes on.
                if !e.dir && (e.size == it.size || !replace) {
                    if e.size == it.size {
                        report.already += 1;
                    } else {
                        report.skipped.push((
                            name,
                            "A different file with this name is already there.".into(),
                        ));
                    }
                    // Its original stays, so the folders holding it aren't emptied.
                    emptied.retain(|d| !it.from.starts_with(&format!("{d}/")));
                    p.files_done += 1;
                    p.bytes_done += it.size;
                    continue;
                }
            }
        }
        let max = *limit.get_or_insert_with(|| b.max_file_size(&device::dirname(&it.to)));
        if let Some(max) = max.filter(|m| it.size > *m) {
            report.skipped.push((name, too_big(it.size, max)));
            emptied.retain(|d| !it.from.starts_with(&format!("{d}/")));
            p.files_done += 1;
            p.bytes_done += it.size;
            continue;
        }
        let mut counted = 0u64;
        let done = (|| -> Result<(), String> {
            let mut moved = |n: u64| {
                counted += n;
                p.bytes_done += n;
                emit(p.clone());
            };
            let conflict = |e: DevError| match e {
                DevError::Conflict(_) => "Already there.".to_string(),
                e => e.to_string(),
            };
            let fetched = match &reach {
                Some(r) if !crate::inside::is_inside(&it.from) => b
                    .write_fetched(&it.to, r, &it.from, it.size, None, !replace)
                    .map_err(conflict)?,
                _ => None,
            };
            // A big file goes through a file on this computer rather than memory.
            let (w, copied) = if let Some(w) = fetched {
                moved(it.size);
                (w, Copied::Fetched(it.from.clone()))
            } else if it.size < PIECE {
                let (data, _) = a.read(&it.from).map_err(msg)?;
                moved(data.len() as u64);
                (
                    b.write(&it.to, &data, None, !replace).map_err(conflict)?,
                    Copied::Bytes(data),
                )
            } else if streams && !crate::inside::is_inside(&it.from) {
                let (w, hash) =
                    stream::copy(a, b, it, !replace, stop, &mut moved).map_err(conflict)?;
                (w, Copied::Streamed(hash))
            } else {
                let from = Spooled::of(a, &it.from, stop, &mut moved)?;
                (
                    b.write_from(&it.to, &from.path, None, !replace)
                        .map_err(conflict)?,
                    Copied::File(from),
                )
            };
            if let Some(bk) = w.backup {
                report.backups.push(bk);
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
                    report.backups.push(bk);
                }
            }
            Ok(())
        })();
        match done {
            Ok(()) => report.copied += 1,
            Err(e) => {
                report.skipped.push((name, e));
                // The folders holding it aren't empty, so they stay.
                emptied.retain(|d| !it.from.starts_with(&format!("{d}/")));
            }
        }
        p.files_done += 1;
        p.bytes_done += it.size.saturating_sub(counted);
    }
    if !report.cancelled {
        for d in emptied.iter().rev() {
            // Only empty folders are removed; anything left behind keeps its folder.
            let _ = a.remove(d);
        }
    }
    p.current = String::new();
    emit(p);
    Ok(report)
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
                compare_dirs(a, &e.path, b, &t.path, &r(&e.name), hidden, out)?
            }
            Some(t) if !t.dir && !e.dir && t.size == e.size => out.same += 1,
            Some(t) => {
                if !t.dir && !e.dir {
                    out.changed.push(Item {
                        from: e.path.clone(),
                        to: t.path.clone(),
                        dir: false,
                        size: e.size,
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

/// Whether two files of the same size hold the same bytes, read in parts.
fn same_bytes(
    a: &Device,
    a_path: &str,
    b: &Device,
    b_path: &str,
    size: u64,
) -> Result<bool, String> {
    const PART: u64 = 4 << 20;
    let mut at = 0;
    while at < size {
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
            (false, false) if content && !same_bytes(a, &e.path, b, &t.path, e.size)? => by_date(),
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

mod stream;
