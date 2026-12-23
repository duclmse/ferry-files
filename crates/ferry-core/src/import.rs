//! Importing photos and videos from a folder (a phone's DCIM, say) into folders by the date each
//! was taken. Files already there with the same name and size count as imported before.

use crate::device::{self, Device};
use crate::msg;
use crate::transfer::{Item, Opts, Progress, TransferReport, run_items};
use std::sync::atomic::Ordering;

/// Photos and videos, by extension.
const MEDIA: [&str; 20] = [
    "jpg", "jpeg", "heic", "heif", "avif", "png", "gif", "webp", "dng", "raw", "cr2", "cr3", "nef",
    "arw", "mp4", "mov", "m4v", "3gp", "avi", "mkv",
];

fn is_media(name: &str) -> bool {
    name.rsplit_once('.')
        .is_some_and(|(_, x)| MEDIA.contains(&x.to_ascii_lowercase().as_str()))
}

/// The folder (under the target) for a date: `pattern` is "y/m" (2024/05), "ymd" (2024-05-14),
/// "y/ymd" (2024/2024-05-14) or "none" (all in the target).
pub fn folder_for(pattern: &str, date: Option<(i32, u32, u32)>) -> String {
    let Some((y, m, d)) = date else {
        return if pattern == "none" {
            String::new()
        } else {
            "Undated".into()
        };
    };
    match pattern {
        "none" => String::new(),
        "ymd" => format!("{y}-{m:02}-{d:02}"),
        "y/ymd" => format!("{y}/{y}-{m:02}-{d:02}"),
        _ => format!("{y}/{m:02}"),
    }
}

/// A file's own date, for one whose contents don't say when it was taken.
fn file_date(mtime: i64) -> Option<(i32, u32, u32)> {
    use chrono::Datelike;
    let d = chrono::DateTime::from_timestamp(mtime, 0)
        .filter(|_| mtime > 0)?
        .with_timezone(&chrono::Local)
        .date_naive();
    Some((d.year(), d.month(), d.day()))
}

/// Makes `dir` on `b`, and the folders it's in, as needed.
fn make_dirs(b: &Device, dir: &str) -> Result<(), String> {
    if b.stat(dir).map_err(msg)?.is_some() {
        return Ok(());
    }
    make_dirs(b, &device::dirname(dir))?;
    b.mkdir(dir).map_err(msg)
}

/// The folders a camera's photos may be in on a device: DCIM in its first folder, then in each
/// of its storages (an SD card's too), in that order.
pub fn camera_places(default_dir: &str, quick: &[(String, String)]) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    let tops = std::iter::once(default_dir).chain(quick.iter().map(|(_, d)| d.as_str()));
    for top in tops {
        let d = if top.trim_end_matches('/').ends_with("/DCIM") {
            top.trim_end_matches('/').to_string()
        } else {
            device::join(top, "DCIM")
        };
        if !out.contains(&d) {
            out.push(d);
        }
    }
    out
}

/// The camera folders device `d` has (`camera_places` that are there).
pub fn camera_dirs(d: &Device) -> Vec<String> {
    camera_places(&d.default_dir(), &d.quick_dirs())
        .into_iter()
        .filter(|p| matches!(d.stat(p), Ok(Some(e)) if e.dir))
        .collect()
}

/// Copies (or, with `opts.moving`, moves: originals backed up) the photos and videos under
/// `from_dir` into folders under `to_dir` by the date each was taken (see `folder_for`).
#[allow(clippy::too_many_arguments)]
pub fn run_import(
    a: &Device,
    b: &Device,
    from_dir: &str,
    to_dir: &str,
    pattern: &str,
    hidden: bool,
    job: u32,
    opts: Opts,
    stop: &std::sync::atomic::AtomicBool,
    emit: impl Fn(Progress),
) -> Result<TransferReport, String> {
    let mut files = vec![];
    let mut queue = std::collections::VecDeque::from([from_dir.to_string()]);
    while let Some(d) = queue.pop_front() {
        if stop.load(Ordering::Relaxed) {
            return Ok(TransferReport {
                cancelled: true,
                ..Default::default()
            });
        }
        let items = a.listdir(&d).map_err(msg)?;
        for e in items {
            if !hidden && e.is_hidden() {
                continue;
            }
            if e.dir {
                queue.push_back(e.path.clone());
            } else if is_media(&e.name) {
                files.push(e);
            }
        }
        emit(Progress::looking(
            job,
            format!("finding photos: {}", files.len()),
        ));
    }
    files.sort_by(|x, y| x.path.cmp(&y.path));
    let mut items = vec![];
    let mut made: Vec<String> = vec![];
    let mut report = TransferReport::default();
    for (i, e) in files.iter().enumerate() {
        if stop.load(Ordering::Relaxed) {
            report.cancelled = true;
            return Ok(report);
        }
        if i % 20 == 0 {
            emit(Progress::looking(
                job,
                format!("reading dates: {} of {}", i, files.len()),
            ));
        }
        let date = crate::preview::media::taken(&e.name, &mut |at, len| {
            a.read_range(&e.path, at, len).map_err(msg)
        })
        .or_else(|| file_date(e.mtime));
        let sub = folder_for(pattern, date);
        let dir = if sub.is_empty() {
            to_dir.to_string()
        } else {
            device::join(to_dir, &sub)
        };
        if !made.contains(&dir) {
            // A folder that can't be made shows as each of its files skipped.
            let _ = make_dirs(b, &dir);
            made.push(dir.clone());
        }
        items.push(Item::file(
            e.path.clone(),
            device::join(&dir, &e.name),
            e.size,
        ));
    }
    // Resuming: what's already there with the same size counts as imported before.
    run_items(
        a,
        b,
        job,
        &items,
        Opts {
            resume: true,
            replace: false,
            ..opts
        },
        stop,
        emit,
        report,
    )
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_camera_is_looked_for_in_each_storage() {
        let q = |v: &[(&str, &str)]| -> Vec<(String, String)> {
            v.iter()
                .map(|(a, b)| (a.to_string(), b.to_string()))
                .collect()
        };
        let android = q(&[("Storage", "/sdcard"), ("Documents", "/sdcard/Documents")]);
        assert_eq!(
            super::camera_places("/sdcard", &android),
            ["/sdcard/DCIM", "/sdcard/Documents/DCIM"]
        );
        let iphone = q(&[("Photos", "/DCIM"), ("Books", "/Books")]);
        assert_eq!(super::camera_places("/", &iphone), ["/DCIM", "/Books/DCIM"]);
        let mtp = q(&[("Internal", "/Internal"), ("Card", "/Card")]);
        assert_eq!(
            super::camera_places("/Internal", &mtp),
            ["/Internal/DCIM", "/Card/DCIM"]
        );
    }

    #[test]
    fn imports_into_dated_folders() {
        use std::fs;
        let root = std::env::temp_dir().join(format!("ff-import-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let (a, b) = (root.join("DCIM"), root.join("Pictures"));
        fs::create_dir_all(a.join("Camera")).unwrap();
        fs::create_dir_all(&b).unwrap();
        fs::write(a.join("Camera/one.jpg"), b"not really a jpeg").unwrap();
        fs::write(a.join("Camera/notes.txt"), b"skip").unwrap();
        fs::write(a.join(".hidden.jpg"), b"x").unwrap();
        let s = |p: &std::path::Path| crate::platform::app_path(p);
        let mac = crate::device::Device::new(Box::new(crate::local::Local));
        let stop = std::sync::atomic::AtomicBool::new(false);
        let run = || {
            super::run_import(
                &mac,
                &mac,
                &s(&a),
                &s(&b),
                "ymd",
                false,
                1,
                super::Opts::default(),
                &stop,
                |_| {},
            )
            .unwrap()
        };
        let r = run();
        assert_eq!((r.copied, r.already), (1, 0));
        // No date inside: the file's own date names the folder.
        let day: Vec<_> = fs::read_dir(&b)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        assert_eq!(day.len(), 1);
        assert_eq!(day[0].len(), 10, "YYYY-MM-DD: {day:?}");
        assert!(b.join(&day[0]).join("one.jpg").exists());
        let r = run();
        assert_eq!((r.copied, r.already), (0, 1), "imported before");
        assert_eq!(super::folder_for("y/m", Some((2024, 5, 4))), "2024/05");
        assert_eq!(
            super::folder_for("y/ymd", Some((2024, 5, 4))),
            "2024/2024-05-04"
        );
        assert_eq!(super::folder_for("y/m", None), "Undated");
        let _ = fs::remove_dir_all(&root);
    }
}
