//! Files and folders packed into a new ZIP: Archive as ZIP in the pane's menu (`to_zip`),
//! and scripts' `ferry.pack`.

use crate::device::{self, Device, Entry};
use crate::preview::packed::untaken;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

/// Where a ZIP of `paths` goes, and the name to offer for it: the folder that holds them all, and
/// its name (`Trip.zip`), or for one item the item's own (`photos.zip`); "x (2).zip" when `taken`
/// says that's there.
pub fn zip_place(paths: &[String], taken: impl Fn(&str) -> bool) -> (String, String) {
    let dir = holds(paths);
    let of = match paths {
        [one] => device::basename(one),
        _ => device::basename(&dir),
    };
    // The top of a disk has no name, or on Windows "C:", which a file can't have.
    let of = if of.is_empty() || of.ends_with(':') {
        "Archive"
    } else {
        of
    };
    let name = format!("{of}.zip");
    let free = untaken(&name, |n| Ok(taken(n))).unwrap_or(name);
    (dir, free)
}

/// The name of the ZIP for what was typed, with `.zip` added when it isn't there; or what's wrong
/// with it, as the UI says it.
pub fn zip_called(typed: &str) -> Result<String, String> {
    let typed = typed.trim();
    let stem = match typed.len().checked_sub(4) {
        Some(at) if typed.is_char_boundary(at) && typed[at..].eq_ignore_ascii_case(".zip") => {
            &typed[..at]
        }
        _ => typed,
    };
    if stem.trim().is_empty() {
        return Err("Type a name for the ZIP.".into());
    }
    if stem.contains(['/', '\\']) {
        return Err("A name can't have / or \\ in it.".into());
    }
    let name = if stem.len() == typed.len() {
        format!("{typed}.zip")
    } else {
        typed.to_string()
    };
    if name.len() > 255 {
        return Err("That name is too long.".into());
    }
    Ok(name)
}

/// The deepest folder all of `paths` are in.
fn holds(paths: &[String]) -> String {
    let mut dir = paths
        .first()
        .map_or_else(|| "/".into(), |p| device::dirname(p));
    while dir != "/" && !paths.iter().all(|p| is_under(p, &dir)) {
        dir = device::dirname(&dir);
    }
    dir
}

/// The files and folders at `paths` on `dev` packed, folders with everything in them, into one
/// ZIP called `name` in the folder that holds them all (`zip_place`), never over a file already
/// there. The items stay as they are. One inside another picked folder goes in with that folder,
/// once. Two of the same name, from different folders, are told apart in the ZIP ("a (2).txt").
/// The ZIP's path, and how many files are in it. Stops within a file once `stop` is set, with no
/// ZIP made. `far` is told how far it is, from 0 to 1, by the bytes read.
pub fn to_zip(
    dev: &Device,
    paths: &[String],
    name: &str,
    stop: &AtomicBool,
    far: &dyn Fn(f64),
) -> Result<(String, u32), String> {
    if paths.is_empty() {
        return Err("Nothing to pack: pick a file or folder.".into());
    }
    let to = device::join(&holds(paths), name);
    // Before the packing, which can take long; the write looks again.
    if dev.stat(&to).map_err(|e| e.to_string())?.is_some() {
        return Err(format!(
            "{name} is already there, and wasn't replaced. Archive again with another name."
        ));
    }
    let mut items: Vec<(Entry, String)> = vec![];
    let mut names = std::collections::HashSet::new();
    for path in paths {
        if paths.iter().any(|up| up != path && is_under(path, up)) {
            continue;
        }
        let e = dev
            .stat(path)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| format!("{path} isn't there any more."))?;
        // Names differing only in case would be one file where the ZIP is unpacked on a Mac or
        // Windows.
        let name = untaken(&e.name, |n| Ok(names.contains(&n.to_lowercase())))?;
        names.insert(name.to_lowercase());
        items.push((e, name));
    }
    made(dev, &items, stop, far, |tmp| {
        dev.write_from(&to, tmp, None, true)
            .map_err(|e| format!("Couldn't save {name}: {e}"))?;
        Ok(to.clone())
    })
}

/// Whether `path` is somewhere in the folder `dir`.
fn is_under(path: &str, dir: &str) -> bool {
    path.strip_prefix(dir.trim_end_matches('/'))
        .is_some_and(|rest| rest.starts_with('/'))
}

/// Packs `items` (each under the name beside it, a folder with everything in it) into a ZIP in a file
/// on this computer, which `save` then puts where it goes. What `save` gave, and how many files
/// went in.
pub(crate) fn made<T>(
    d: &Device,
    items: &[(Entry, String)],
    stop: &AtomicBool,
    far: &dyn Fn(f64),
    save: impl FnOnce(&Path) -> Result<T, String>,
) -> Result<(T, u32), String> {
    // Everything first, so how far it is can be told.
    let mut all = vec![];
    for (e, name) in items {
        under(d, e.clone(), name.clone(), stop, &mut all)?;
    }
    let total: u64 = all
        .iter()
        .map(|(e, _)| if e.dir { 0 } else { e.size })
        .sum();
    let mut read = 0u64;
    let mut count = |n: u64| {
        read += n;
        far((read as f64 / total.max(1) as f64).min(1.0));
    };
    let tmp = pack_tmp("zip");
    let r = (|| {
        let file = std::fs::File::create(&tmp)
            .map_err(|e| format!("Can't make the ZIP on this computer: {e}"))?;
        let mut z = zip::ZipWriter::new(std::io::BufWriter::new(file));
        let mut n = 0;
        for (e, name) in &all {
            add_to_zip(&mut z, d, e, name, stop, &mut count)?;
            n += u32::from(!e.dir);
        }
        z.finish()
            .map_err(|e| format!("Can't finish the ZIP: {e}"))?;
        stopped(stop)?;
        Ok((save(&tmp)?, n))
    })();
    let _ = std::fs::remove_file(&tmp);
    r
}

fn stopped(stop: &AtomicBool) -> Result<(), String> {
    if stop.load(Ordering::Relaxed) {
        Err("Stopped.".into())
    } else {
        Ok(())
    }
}

/// `e`, then what's in it, each with its name in the ZIP.
fn under(
    d: &Device,
    e: Entry,
    name: String,
    stop: &AtomicBool,
    out: &mut Vec<(Entry, String)>,
) -> Result<(), String> {
    stopped(stop)?;
    let dir = e.dir.then(|| e.path.clone());
    out.push((e, name.clone()));
    if let Some(dir) = dir {
        for c in d.listdir(&dir).map_err(|e| e.to_string())? {
            let name = format!("{name}/{}", c.name);
            under(d, c, name, stop, out)?;
        }
    }
    Ok(())
}

/// Files that are compressed already, stored in a ZIP as they are: packing them again would take
/// time and save next to nothing.
fn packed_already(name: &str) -> bool {
    const EXTS: &[&str] = &[
        "jpg", "jpeg", "png", "gif", "webp", "heic", "heif", "avif", "mp4", "m4v", "mov", "mkv",
        "webm", "mp3", "m4a", "aac", "ogg", "opus", "flac", "zip", "cbz", "epub", "apk", "jar",
        "7z", "rar", "gz", "xz", "bz2", "zst",
    ];
    name.rsplit_once('.')
        .is_some_and(|(_, x)| EXTS.contains(&x.to_ascii_lowercase().as_str()))
}

/// `secs` since 1970 (UTC) as a ZIP's date, which can only say 1980 to 2107.
pub(crate) fn zip_time(secs: i64) -> zip::DateTime {
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // Days to a date in the Gregorian calendar (Howard Hinnant's civil_from_days).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    zip::DateTime::from_date_and_time(
        u16::try_from(year).unwrap_or(0),
        month as u8,
        day as u8,
        (rem / 3600) as u8,
        (rem % 3600 / 60) as u8,
        (rem % 60) as u8,
    )
    .unwrap_or_default()
}

/// A temporary file on this computer for packing.
fn pack_tmp(what: &str) -> std::path::PathBuf {
    static N: AtomicU32 = AtomicU32::new(0);
    std::env::temp_dir().join(format!(
        "ferry-pack-{what}-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ))
}

/// Adds `e` to the ZIP as `name`: a folder alone, or a file read through a file on this computer,
/// so it needn't fit in memory. `count` is told the size of each piece read.
fn add_to_zip<W: std::io::Write + std::io::Seek>(
    z: &mut zip::ZipWriter<W>,
    d: &Device,
    e: &Entry,
    name: &str,
    stop: &AtomicBool,
    count: &mut dyn FnMut(u64),
) -> Result<(), String> {
    use std::io::{Read, Write};
    stopped(stop)?;
    let method = if e.dir || packed_already(&e.name) {
        zip::CompressionMethod::Stored
    } else {
        zip::CompressionMethod::Deflated
    };
    let opts = zip::write::SimpleFileOptions::default()
        .compression_method(method)
        .last_modified_time(zip_time(e.mtime))
        .large_file(e.size >= u64::from(u32::MAX));
    let bad = |e: &dyn std::fmt::Display| format!("Can't add {name} to the ZIP: {e}");
    if e.dir {
        return z
            .add_directory(format!("{name}/"), opts)
            .map_err(|e| bad(&e));
    }
    let piece = pack_tmp("file");
    let r = (|| {
        d.read_to(&e.path, &piece, count, stop)
            .map_err(|e| bad(&e))?;
        z.start_file(name, opts).map_err(|e| bad(&e))?;
        let mut f = std::fs::File::open(&piece).map_err(|e| bad(&e))?;
        let mut buf = vec![0; 256 * 1024];
        loop {
            stopped(stop)?;
            let n = f.read(&mut buf).map_err(|e| bad(&e))?;
            if n == 0 {
                return Ok(());
            }
            z.write_all(&buf[..n]).map_err(|e| bad(&e))?;
        }
    })();
    let _ = std::fs::remove_file(&piece);
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(what: &str) -> (std::path::PathBuf, Device, String) {
        let dir =
            std::env::temp_dir().join(format!("ferry-pack-test-{what}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("v1.2/sub")).unwrap();
        std::fs::create_dir_all(dir.join("v1.2/empty")).unwrap();
        std::fs::write(dir.join("v1.2/one.txt"), b"one one one").unwrap();
        std::fs::write(dir.join("v1.2/sub/two.jpg"), b"\xff\xd8 not really").unwrap();
        let path = crate::platform::app_path(&dir.join("v1.2"));
        (dir, Device::new(Box::new(crate::local::Local)), path)
    }

    #[test]
    fn a_folder_is_packed_beside_itself_and_never_over_a_file() {
        let (dir, dev, path) = scratch("folder");
        std::fs::write(dir.join("v1.2.zip"), b"mine").unwrap();
        let far = std::cell::RefCell::new(vec![]);
        let (made, n) = to_zip(
            &dev,
            std::slice::from_ref(&path),
            "v1.2 (2).zip",
            &AtomicBool::new(false),
            &|f| far.borrow_mut().push(f),
        )
        .unwrap();
        assert!(made.ends_with("/v1.2 (2).zip"), "{made}");
        assert_eq!(n, 2);
        let far = far.into_inner();
        assert!(far.is_sorted() && far.last() == Some(&1.0), "{far:?}");
        let over = to_zip(
            &dev,
            std::slice::from_ref(&path),
            "v1.2.zip",
            &AtomicBool::new(false),
            &|_| panic!("packed for nothing"),
        );
        assert!(over.unwrap_err().contains("already there"));
        assert_eq!(std::fs::read(dir.join("v1.2.zip")).unwrap(), b"mine");
        // The folder is as it was.
        assert_eq!(
            std::fs::read(dir.join("v1.2/one.txt")).unwrap(),
            b"one one one"
        );

        let z = std::fs::File::open(dir.join("v1.2 (2).zip")).unwrap();
        let mut z = zip::ZipArchive::new(z).unwrap();
        let mut names: Vec<String> = z.file_names().map(|n| n.unwrap().into_owned()).collect();
        names.sort();
        assert_eq!(
            names,
            [
                "v1.2/",
                "v1.2/empty/",
                "v1.2/one.txt",
                "v1.2/sub/",
                "v1.2/sub/two.jpg"
            ]
        );
        let mut got = String::new();
        std::io::Read::read_to_string(&mut z.by_name("v1.2/one.txt").unwrap(), &mut got).unwrap();
        assert_eq!(got, "one one one");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_stopped_one_leaves_no_zip() {
        let (dir, dev, path) = scratch("stopped");
        // Stopped once the first file is being read.
        let stop = AtomicBool::new(false);
        let got = to_zip(
            &dev,
            std::slice::from_ref(&path),
            "v1.2.zip",
            &stop,
            &|_| stop.store(true, Ordering::Relaxed),
        );
        assert!(got.is_err());
        assert!(!dir.join("v1.2.zip").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn several_items_go_in_one_zip() {
        let (dir, dev, path) = scratch("several");
        std::fs::create_dir_all(dir.join("other")).unwrap();
        std::fs::write(dir.join("a.txt"), b"top").unwrap();
        std::fs::write(dir.join("other/A.txt"), b"other").unwrap();
        let top = device::dirname(&path);
        let at = |p: &str| device::join(&top, p);
        // The folder, a file in it too, and two files of the same name but for its case.
        let picked = [
            path.clone(),
            at("v1.2/one.txt"),
            at("other/A.txt"),
            at("a.txt"),
        ];
        let got = to_zip(&dev, &picked, "All.zip", &AtomicBool::new(false), &|_| {}).unwrap();
        assert_eq!(got, (at("All.zip"), 4));

        let z = std::fs::File::open(dir.join("All.zip")).unwrap();
        let mut z = zip::ZipArchive::new(z).unwrap();
        let mut names: Vec<String> = z
            .file_names()
            .map(|n| n.unwrap().into_owned())
            .filter(|n| !n.ends_with('/'))
            .collect();
        names.sort();
        assert_eq!(
            names,
            ["A.txt", "a (2).txt", "v1.2/one.txt", "v1.2/sub/two.jpg"]
        );
        let mut got = String::new();
        std::io::Read::read_to_string(&mut z.by_name("a (2).txt").unwrap(), &mut got).unwrap();
        assert_eq!(got, "top");
        assert!(to_zip(&dev, &[], "x.zip", &AtomicBool::new(false), &|_| {}).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_zip_is_named_after_the_folder_its_items_are_in() {
        let place = |paths: &[&str], there: &[&str]| {
            let paths: Vec<String> = paths.iter().map(|p| p.to_string()).collect();
            zip_place(&paths, |n| there.contains(&n))
        };
        let is = |dir: &str, name: &str| (dir.to_string(), name.to_string());
        assert_eq!(
            place(&["/u/Trip/a", "/u/Trip/b"], &[]),
            is("/u/Trip", "Trip.zip")
        );
        assert_eq!(
            place(&["/u/Trip/a", "/u/Trip/b"], &["Trip.zip"]),
            is("/u/Trip", "Trip (2).zip")
        );
        assert_eq!(
            place(&["/u/Trip/x/a", "/u/Trip/b"], &[]),
            is("/u/Trip", "Trip.zip")
        );
        assert_eq!(place(&["/u/Trip/photos"], &[]), is("/u/Trip", "photos.zip"));
        assert_eq!(place(&["/a", "/b"], &[]), is("/", "Archive.zip"));
        assert_eq!(place(&["/C:/a", "/C:/b"], &[]), is("/C:", "Archive.zip"));
    }

    #[test]
    fn a_typed_name_ends_in_zip() {
        for (typed, name) in [
            ("Trip", "Trip.zip"),
            (" Trip.zip ", "Trip.zip"),
            ("Trip.ZIP", "Trip.ZIP"),
            ("v1.2", "v1.2.zip"),
            ("ảnh", "ảnh.zip"),
        ] {
            assert_eq!(zip_called(typed).unwrap(), name);
        }
        for bad in ["", "  ", ".zip", "a/b", "a\\b", &"x".repeat(252)] {
            assert!(zip_called(bad).is_err(), "{bad}");
        }
    }
}
