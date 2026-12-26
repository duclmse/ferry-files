//! Transfers into a ZIP and moves out of one. The ZIP is written anew once for all the files
//! (`inside::put_all`, `inside::take_moved`), and backed up, so undo puts it back whole. What's
//! moved leaves where it was only after it's stored, always with a backup.

use super::*;
use crate::inside::{self, Changed, Into, Went, split};
use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::sync::atomic::AtomicBool;

/// Whether `to_dir` is in a ZIP. An error when `paths` can't go there, or leave where they are.
pub(super) fn may_go(
    same: bool,
    paths: &[String],
    to_dir: &str,
    moving: bool,
) -> Result<bool, String> {
    let into = inside::is_inside(to_dir);
    if into && !inside::can_change(to_dir) {
        return Err(inside::not_into(to_dir).into());
    }
    let zip = |p: &str| split(p).map(|x| inside::folder_of(x.0));
    let within = |p: &str, folder: &str| p.starts_with(&format!("{folder}/"));
    for p in paths {
        if into && same && to_dir.starts_with(&format!("{p}!")) {
            return Err("A ZIP can't go inside itself.".into());
        }
        if !moving {
            continue;
        }
        if let Some(why) = inside::fixed(p) {
            return Err(why.into());
        }
        // Each would be written for the other's change.
        if same
            && let (Some(from), Some(to)) = (zip(p), zip(to_dir))
            && (within(&from, &to) || within(&to, &from))
        {
            return Err(
                "Files can't be moved between a ZIP and one inside it. Copy them, then delete \
                 them where they were."
                    .into(),
            );
        }
    }
    Ok(into)
}

/// The version of each ZIP that `items` are in.
fn versions(a: &Device, items: &[Item]) -> Result<HashMap<String, String>, String> {
    let mut out = HashMap::new();
    for (zip, _) in items.iter().filter_map(|it| split(&it.from)) {
        if !out.contains_key(zip) {
            let v = a.version(zip).map_err(msg)?.unwrap_or_default();
            out.insert(zip.to_string(), v);
        }
    }
    Ok(out)
}

/// Copies (or moves) `items` into the ZIP `to_dir` is in. `emptied` is the folder of it they're
/// all from, when it's to go too.
#[allow(clippy::too_many_arguments)]
pub(super) fn into(
    a: &Device,
    b: &Device,
    same: bool,
    job: u32,
    to_dir: &str,
    items: &[Item],
    opts: Opts,
    emptied: Option<&str>,
    stop: &AtomicBool,
    emit: impl Fn(Progress),
    mut report: TransferReport,
) -> Result<TransferReport, String> {
    if items.is_empty() && emptied.is_none() {
        return Ok(report);
    }
    let versions = versions(a, items)?;
    let zip = split(to_dir).map_or("", |x| x.0);
    let size = b.stat(zip).map_err(msg)?.map_or(0, |e| e.size);
    // The ZIP's own bytes are read and written too, so they count.
    let total = size + items.iter().map(|i| i.size).sum::<u64>();
    let p = RefCell::new(Progress {
        job,
        files_done: 0,
        files_total: items.iter().filter(|i| !i.dir).count() as u32,
        bytes_done: 0,
        bytes_total: total,
        current: device::basename(zip).to_string(),
    });
    let begun = Cell::new(0);
    emit(p.borrow().clone());
    let how = Into {
        moving: opts.moving,
        replace: opts.replace,
        resume: opts.resume,
        verify: opts.verify || opts.moving,
        emptied,
        stop,
        far: &|f| {
            p.borrow_mut().bytes_done = (f * total as f64) as u64;
            emit(p.borrow().clone());
        },
        next: &|i| {
            {
                let mut p = p.borrow_mut();
                p.files_done = begun.replace(begun.get() + 1);
                p.current = device::basename(&items[i].from).to_string();
            }
            emit(p.borrow().clone());
        },
    };
    let (changed, went) = match inside::put_all(a, b, same, to_dir, items, &how) {
        Ok(done) => done,
        Err(_) if stop.load(Ordering::Relaxed) => {
            report.cancelled = true;
            return Ok(report);
        }
        Err(e) => return Err(e.to_string()),
    };
    if let Some(changed) = changed {
        report.backups.push(changed.backup.clone());
        report.zips.push((true, changed));
    }
    let mut done = vec![];
    for (it, went) in items.iter().zip(went) {
        match went {
            Went::Done => {
                report.copied += u32::from(!it.dir);
                // Moved about in the ZIP: it's gone from where it was.
                if !(same && split(&it.from).is_some_and(|x| x.0 == zip)) {
                    done.push(it);
                }
            }
            Went::Already => report.already += 1,
            Went::Skipped(why) => {
                let name = device::basename(&it.from).to_string();
                report.skipped.push((name, why));
            }
            Went::With => {}
        }
    }
    if opts.moving {
        remove_originals(a, &done, &versions, stop, &mut report);
    }
    p.borrow_mut().files_done = begun.get();
    p.borrow_mut().current = String::new();
    emit(p.borrow().clone());
    Ok(report)
}

/// Moves `items`, some of them in a ZIP, to a folder that isn't in one: copied and read back,
/// then taken out of the ZIP in one go.
#[allow(clippy::too_many_arguments)]
pub(super) fn out(
    a: &Device,
    b: &Device,
    same: bool,
    job: u32,
    items: &[Item],
    opts: Opts,
    stop: &AtomicBool,
    emit: impl Fn(Progress),
    report: TransferReport,
) -> Result<TransferReport, String> {
    let versions = versions(a, items)?;
    let copying = Opts {
        moving: false,
        verify: true,
        ..opts
    };
    let mut undone = vec![];
    let mut report = run_items_on(
        a,
        b,
        same,
        job,
        items,
        copying,
        stop,
        emit,
        report,
        &mut undone,
    )?;
    // Stopped: they're all still in the ZIP, and copied again or not as the user likes.
    if report.cancelled || stop.load(Ordering::Relaxed) {
        report.cancelled = true;
        return Ok(report);
    }
    let undone: HashSet<usize> = undone.into_iter().collect();
    let done: Vec<&Item> = (0..items.len())
        .filter(|i| !undone.contains(i))
        .map(|i| &items[i])
        .collect();
    remove_originals(a, &done, &versions, stop, &mut report);
    Ok(report)
}

/// Removes the originals of `done`, stored where they went: files with a backup, folders if
/// they're empty then; those in a ZIP all at once, with a backup of it.
fn remove_originals(
    a: &Device,
    done: &[&Item],
    versions: &HashMap<String, String>,
    stop: &AtomicBool,
    report: &mut TransferReport,
) {
    let mut zips: Vec<(&str, HashSet<&str>, HashSet<&str>)> = vec![];
    let mut loose = vec![];
    for it in done {
        let Some((zip, inner)) = split(&it.from) else {
            loose.push(it);
            continue;
        };
        let at = zips.iter().position(|z| z.0 == zip).unwrap_or_else(|| {
            zips.push((zip, HashSet::new(), HashSet::new()));
            zips.len() - 1
        });
        if it.dir {
            zips[at].2.insert(inner);
        } else {
            zips[at].1.insert(inner);
        }
    }
    let stays = |e: device::DevError| format!("Copied, but the original wasn't removed: {e}");
    for it in loose.iter().filter(|it| !it.dir) {
        if stop.load(Ordering::Relaxed) {
            report.cancelled = true;
            break;
        }
        match a.remove(&it.from) {
            Ok(backup) => {
                report.backups.extend(backup.clone());
                report.gone.push((it.from.clone(), false, backup));
            }
            Err(e) => {
                let name = device::basename(&it.from).to_string();
                report.skipped.push((name, stays(e)));
            }
        }
    }
    if !report.cancelled {
        // The deepest first; anything left behind keeps its folder.
        for it in loose.iter().rev().filter(|it| it.dir) {
            if a.remove(&it.from).is_ok() {
                report.gone.push((it.from.clone(), true, None));
            }
        }
    }
    for (zip, files, dirs) in zips {
        let version = versions.get(zip).map_or("", String::as_str);
        let taken: device::Result<Changed> =
            inside::take_moved(a, zip, version, &files, &dirs, stop);
        match taken {
            Ok(changed) => {
                report.backups.push(changed.backup.clone());
                report.zips.push((false, changed));
            }
            Err(_) if stop.load(Ordering::Relaxed) => report.cancelled = true,
            Err(e) => {
                let name = device::basename(zip).to_string();
                report.skipped.push((name, stays(e)));
            }
        }
    }
}
