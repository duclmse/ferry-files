//! Files and folders packed into a new archive: Archive in the pane's menu (`archive`), and
//! scripts' `ferry.pack`. A ZIP, or a tar (plain, gzip, bzip2 or zstd) when the name asks for one.

pub(crate) mod side;

use crate::device::{self, Device, Entry};
use crate::preview::archive::packed::untaken;
use crate::transfer::Spooled;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

/// The kinds of archive made.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Zip,
    Tar,
    TarGz,
    TarBz2,
    TarZst,
}

impl Kind {
    /// The kind a file's name asks for: `.tar` (`.cbt`), `.tar.gz` (`.tgz`), `.tar.bz2`
    /// (`.tbz2`, `.tbz`), `.tar.zst` (`.tzst`); a ZIP for any other.
    pub fn of(name: &str) -> Kind {
        let n = name.to_ascii_lowercase();
        let ends = |xs: &[&str]| xs.iter().any(|x| n.ends_with(x));
        if ends(&[".tar.gz", ".tgz"]) {
            Kind::TarGz
        } else if ends(&[".tar.bz2", ".tbz2", ".tbz"]) {
            Kind::TarBz2
        } else if ends(&[".tar.zst", ".tzst"]) {
            Kind::TarZst
        } else if ends(&[".tar", ".cbt"]) {
            Kind::Tar
        } else {
            Kind::Zip
        }
    }

    /// Its name in a message: "ZIP", "tar", "tar.gz", "tar.bz2" or "tar.zst".
    pub fn label(self) -> &'static str {
        match self {
            Kind::Zip => "ZIP",
            Kind::Tar => "tar",
            Kind::TarGz => "tar.gz",
            Kind::TarBz2 => "tar.bz2",
            Kind::TarZst => "tar.zst",
        }
    }

    /// How long its extension is in `name`, which `of` gave it: `.tar.gz` is 7.
    fn ext_len(self, name: &str) -> usize {
        let n = name.to_ascii_lowercase();
        let exts: &[&str] = match self {
            Kind::Zip => &[".zip"],
            Kind::Tar => &[".tar", ".cbt"],
            Kind::TarGz => &[".tar.gz", ".tgz"],
            Kind::TarBz2 => &[".tar.bz2", ".tbz2", ".tbz"],
            Kind::TarZst => &[".tar.zst", ".tzst"],
        };
        exts.iter().find(|x| n.ends_with(*x)).map_or(0, |x| x.len())
    }
}

/// Where an archive of `paths` goes, and the name to offer for it: the folder that holds them
/// all, and its name (`Trip.zip`), or for one item the item's own (`photos.zip`); "x (2).zip"
/// when `taken` says that's there.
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

/// The name of the archive for what was typed: as typed when it ends in `.zip` or a tar's
/// extension (`Kind::of`), else with `.zip` added; or what's wrong with it, as the UI says it.
/// A tar's name typed before the `.zip` offered (`Trip.tar.gz.zip`) is the tar's.
pub fn archive_called(typed: &str) -> Result<String, String> {
    let mut typed = typed.trim();
    if let Some(stem) = typed
        .len()
        .checked_sub(4)
        .filter(|at| typed.is_char_boundary(*at) && typed[*at..].eq_ignore_ascii_case(".zip"))
        .map(|at| &typed[..at])
        && Kind::of(stem) != Kind::Zip
    {
        typed = stem;
    }
    let kind = Kind::of(typed);
    let ext = kind.ext_len(typed);
    let stem = &typed[..typed.len() - ext];
    if stem.trim().is_empty() {
        return Err("Type a name for the archive.".into());
    }
    if stem.contains(['/', '\\']) {
        return Err("A name can't have / or \\ in it.".into());
    }
    let name = if ext == 0 {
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
/// archive called `name` in the folder that holds them all (`zip_place`), never over a file
/// already there: a ZIP, or the tar its name asks for (`Kind::of`). The items stay as they are.
/// One inside another picked folder goes in with that folder, once. Two of the same name, from
/// different folders, are told apart in the archive ("a (2).txt"). The archive's path, and how
/// many files are in it. Stops within a file once `stop` is set, with no archive made. `far` is
/// told how far it is, from 0 to 1, by the bytes read.
pub fn archive(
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
        // Names differing only in case would be one file where the archive is unpacked on a
        // Mac or Windows.
        let name = untaken(&e.name, |n| Ok(names.contains(&n.to_lowercase())))?;
        names.insert(name.to_lowercase());
        items.push((e, name));
    }
    made(dev, &items, Kind::of(name), stop, far, |tmp| {
        let saved = if crate::inside::is_inside(&to) {
            dev.write_from(&to, tmp, None, true)
        } else {
            dev.write_made(&to, tmp)
        };
        saved.map_err(|e| format!("Couldn't save {name}: {e}"))?;
        Ok(to.clone())
    })
}

/// Whether `path` is somewhere in the folder `dir`.
fn is_under(path: &str, dir: &str) -> bool {
    path.strip_prefix(dir.trim_end_matches('/'))
        .is_some_and(|rest| rest.starts_with('/'))
}

/// Packs `items` (each under the name beside it, a folder with everything in it) into an
/// archive of `kind` in a file on this computer, which `save` then puts where it goes. What
/// `save` gave, and how many files went in.
pub(crate) fn made<T>(
    d: &Device,
    items: &[(Entry, String)],
    kind: Kind,
    stop: &AtomicBool,
    far: &dyn Fn(f64),
    save: impl FnOnce(&Path) -> Result<T, String>,
) -> Result<(T, u32), String> {
    use std::io::Write;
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
    let what = kind.label();
    let tmp = pack_tmp("archive");
    let r = (|| {
        let file = std::fs::File::create(&tmp)
            .map_err(|e| format!("Can't make the {what} on this computer: {e}"))?;
        let file = std::io::BufWriter::with_capacity(1 << 20, file);
        let finish = |e: std::io::Error| format!("Can't finish the {what}: {e}");
        let n = match kind {
            Kind::Zip => {
                let (mut w, n) = zip_of(file, &all, d, stop, &mut count)?;
                w.flush().map_err(finish)?;
                n
            }
            Kind::Tar => {
                let (w, n) = tar_of(file, &all, d, stop, &mut count)?;
                w.into_inner().map_err(|e| finish(e.into_error()))?;
                n
            }
            Kind::TarGz => side::with(|crew| {
                let gz = side::Gzip::new(crew, file).map_err(finish)?;
                let (gz, n) = tar_of(gz, &all, d, stop, &mut count)?;
                gz.finish().map_err(finish)?.flush().map_err(finish)?;
                Ok::<_, String>(n)
            })?,
            Kind::TarBz2 => {
                let bz = bzip2::write::BzEncoder::new(file, bzip2::Compression::default());
                let (bz, n) = tar_of(bz, &all, d, stop, &mut count)?;
                bz.finish().map_err(finish)?.flush().map_err(finish)?;
                n
            }
            Kind::TarZst => {
                // 0 is zstd's own usual level. The checksum, as its program writes one, lets a
                // damaged archive be told.
                let mut zst = zstd::stream::write::Encoder::new(file, 0).map_err(finish)?;
                zst.include_checksum(true).map_err(finish)?;
                zst.multithread(side::threads() as u32).map_err(finish)?;
                let (zst, n) = tar_of(zst, &all, d, stop, &mut count)?;
                zst.finish().map_err(finish)?.flush().map_err(finish)?;
                n
            }
        };
        stopped(stop)?;
        Ok((save(&tmp)?, n))
    })();
    let _ = std::fs::remove_file(&tmp);
    r
}

/// `all` (each under the name beside it) as a tar written to `w`, which is given back once the
/// tar's end is written, with how many files went in. Files get mode 644 and folders 755, as
/// the devices' entries carry no permissions; dates are kept.
fn tar_of<W: std::io::Write>(
    w: W,
    all: &[(Entry, String)],
    d: &Device,
    stop: &AtomicBool,
    count: &mut dyn FnMut(u64),
) -> Result<(W, u32), String> {
    use std::io::Read;
    let mut b = tar::Builder::new(w);
    let mut n = 0;
    for (e, name) in all {
        stopped(stop)?;
        let bad = |err: &dyn std::fmt::Display| format!("Can't add {name} to the tar: {err}");
        let mut h = tar::Header::new_gnu();
        h.set_mtime(u64::try_from(e.mtime).unwrap_or(0));
        if e.dir {
            h.set_entry_type(tar::EntryType::Directory);
            h.set_mode(0o755);
            h.set_size(0);
            b.append_data(&mut h, format!("{name}/"), std::io::empty())
                .map_err(|err| bad(&err))?;
            continue;
        }
        let data = Spooled::of(d, &e.path, stop, count).map_err(|err| bad(&err))?;
        let f = std::fs::File::open(&data.path).map_err(|err| bad(&err))?;
        let size = f.metadata().map_err(|err| bad(&err))?.len();
        h.set_entry_type(tar::EntryType::Regular);
        h.set_mode(0o644);
        h.set_size(size);
        // Exactly the size its header says, which a file still being written may have passed.
        let mut read = Told {
            r: Stoppable { r: f, stop }.take(size),
            n: 0,
            count: |n| {
                // One brought here first was counted then.
                if !data.temp {
                    count(n);
                }
            },
        };
        b.append_data(&mut h, name, &mut read).map_err(|err| {
            if stop.load(Ordering::Relaxed) {
                "Stopped.".to_string()
            } else {
                bad(&err)
            }
        })?;
        if read.n < size {
            return Err(bad(&"it got shorter while it was read. Try again."));
        }
        n += 1;
    }
    let w = b
        .into_inner()
        .map_err(|e| format!("Can't finish the tar: {e}"))?;
    Ok((w, n))
}

/// A reader that fails once `stop` is set, so a big file's packing stops within it.
struct Stoppable<'a, R> {
    r: R,
    stop: &'a AtomicBool,
}

impl<R: std::io::Read> std::io::Read for Stoppable<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.stop.load(Ordering::Relaxed) {
            return Err(std::io::Error::other("Stopped."));
        }
        self.r.read(buf)
    }
}

/// A reader that counts what's read, and tells it to `count`.
struct Told<R, F> {
    r: R,
    n: u64,
    count: F,
}

impl<R: std::io::Read, F: FnMut(u64)> std::io::Read for Told<R, F> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.r.read(buf)?;
        self.n += n as u64;
        (self.count)(n as u64);
        Ok(n)
    }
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
pub(crate) fn packed_already(name: &str) -> bool {
    const EXTS: &[&str] = &[
        "jpg", "jpeg", "png", "gif", "webp", "heic", "heif", "avif", "mp4", "m4v", "mov", "mkv",
        "webm", "mp3", "m4a", "aac", "ogg", "opus", "flac", "zip", "cbz", "epub", "apk", "jar",
        "7z", "rar", "gz", "xz", "bz2", "zst",
    ];
    name.rsplit_once('.')
        .is_some_and(|(_, x)| EXTS.contains(&x.to_ascii_lowercase().as_str()))
}

/// How a file of `size` bytes goes in a ZIP: deflated unless it's `packed_already`.
pub(crate) fn zip_how(name: &str, size: u64, mtime: i64) -> ferry_zip::How {
    ferry_zip::How {
        deflate: !packed_already(name),
        modified: Some(mtime),
        big: size >= u64::from(u32::MAX),
        attributes: None,
    }
}

/// A temporary file on this computer for packing.
pub(crate) fn pack_tmp(what: &str) -> std::path::PathBuf {
    static N: AtomicU32 = AtomicU32::new(0);
    std::env::temp_dir().join(format!(
        "ferry-pack-{what}-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ))
}

/// `all` (each under the name beside it) as a ZIP written to `out`, and how many files went in.
/// Small files on this computer are read and packed whole on several threads; any other is read
/// here, and packed a block at a time on them. `count` is told the bytes that are done.
fn zip_of<W: std::io::Write + std::io::Seek>(
    out: W,
    all: &[(Entry, String)],
    d: &Device,
    stop: &AtomicBool,
    count: &mut dyn FnMut(u64),
) -> Result<(W, u32), String> {
    let finish = |e: std::io::Error| format!("Can't finish the ZIP: {e}");
    let bad = |name: &str, e: &dyn std::fmt::Display| format!("Can't add {name} to the ZIP: {e}");
    let mut z = ferry_zip::Writer::new(out).map_err(finish)?;
    // A disk that several reads at once slow down has its files read one after another.
    let several = all
        .first()
        .is_some_and(|(e, _)| side::takes_several(d, &e.path));
    let small = |e: &Entry| several && side::is_small(d, &e.path, e.size);
    let mut n = 0;
    side::with(|crew| {
        let mut ahead = crew.ahead(all.iter().filter(|(e, _)| !e.dir && small(e)).map(
            |(e, name)| {
                let job = move |p: &mut ferry_zip::Packer| {
                    stopped(stop)?;
                    let how = zip_how(&e.name, e.size, e.mtime);
                    std::fs::read(crate::platform::native(&e.path))
                        .and_then(|data| p.whole(data, how.deflate))
                        .map(|piece| (how, piece))
                        .map_err(|e| bad(name, &e))
                };
                (e.size, job)
            },
        ));
        for (e, name) in all {
            stopped(stop)?;
            if e.dir {
                z.folder(name, Some(e.mtime)).map_err(|e| bad(name, &e))?;
                continue;
            }
            n += 1;
            if small(e) {
                let (how, piece) = ahead.next()?;
                let size = piece.size;
                z.add_piece(name, how, piece).map_err(|e| bad(name, &e))?;
                count(size);
                continue;
            }
            let data = Spooled::of(d, &e.path, stop, count).map_err(|e| bad(name, &e))?;
            let f = std::fs::File::open(&data.path).map_err(|e| bad(name, &e))?;
            let size = f.metadata().map_err(|e| bad(name, &e))?.len();
            let how = zip_how(&e.name, size, e.mtime);
            z.start(name, how).map_err(|e| bad(name, &e))?;
            let r = side::blocks(crew, Stoppable { r: f, stop }, how.deflate, &mut |piece| {
                // One brought here first was counted then.
                if !data.temp {
                    count(piece.size);
                }
                z.write_piece(piece)
            });
            stopped(stop)?;
            r.map_err(|e| bad(name, &e))?;
        }
        Ok::<_, String>(())
    })?;
    Ok((z.finish().map_err(finish)?, n))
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
        let (made, n) = archive(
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
        let over = archive(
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
        let mut z = ferry_zip::Zip::open(z).unwrap();
        let mut names: Vec<_> = z.entries.iter().map(|e| e.name.clone()).collect();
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
        // Dated as the file is, to the two seconds a ZIP can say.
        let one = &z.entries[z.find("v1.2/one.txt").unwrap()];
        let mtime = dev.stat(&format!("{path}/one.txt")).unwrap().unwrap().mtime;
        assert_eq!(one.modified(), Some(mtime / 2 * 2));
        let got = z.read_name("v1.2/one.txt", 100).unwrap().unwrap();
        assert_eq!(got, b"one one one");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Many small files, one of several blocks and one that ends with a block, as text and as
    /// noise, come out of each kind of archive as they went in.
    #[test]
    fn what_several_threads_pack_reads_back() {
        use std::io::Read;
        let (dir, dev, path) = scratch("side");
        let noise = |n: usize| {
            let mut x = 7u64;
            let next = |_| {
                x = x
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                (x >> 33) as u8
            };
            (0..n).map(next).collect::<Vec<u8>>()
        };
        let text = |n: usize| {
            let lines = (0..).map(|i| format!("line {} of {i}\n", i % 977));
            let mut t: String = lines.take(n / 12).collect();
            t.truncate(n);
            t.into_bytes()
        };
        let top = dir.join("v1.2");
        for i in 0..300 {
            std::fs::write(top.join(format!("sub/{i}.txt")), text(i * 37)).unwrap();
        }
        std::fs::write(top.join("big.txt"), text(9 << 20)).unwrap();
        std::fs::write(top.join("even.txt"), noise(5 << 20)).unwrap();
        std::fs::write(top.join("big.jpg"), noise((4 << 20) + 12345)).unwrap();
        let read = |at: &str| std::fs::read(dir.join(at)).unwrap();

        for name in ["a.zip", "a.tar", "a.tar.gz", "a.tar.zst"] {
            let far = std::cell::RefCell::new(vec![]);
            let paths = std::slice::from_ref(&path);
            let never = AtomicBool::new(false);
            let (_, n) = archive(&dev, paths, name, &never, &|f| far.borrow_mut().push(f)).unwrap();
            assert_eq!(n, 305, "{name}");
            let far = far.into_inner();
            assert!(far.is_sorted() && far.last() == Some(&1.0), "{name}");
            let file = std::fs::File::open(dir.join(name)).unwrap();
            let mut seen = 0;
            if name == "a.zip" {
                let mut z = ferry_zip::Zip::open(file).unwrap();
                for i in 0..z.entries.len() {
                    let e = z.entries[i].clone();
                    if !e.is_dir() {
                        let mut got = vec![];
                        z.reader(i, None).unwrap().read_to_end(&mut got).unwrap();
                        assert!(got == read(&e.name), "{}", e.name);
                        seen += 1;
                    }
                }
                let packed = |n: &str| z.entries[z.find(n).unwrap()].packed;
                assert!(packed("v1.2/big.txt") < 3 << 20);
                assert_eq!(packed("v1.2/big.jpg"), (4 << 20) + 12345);
            } else {
                let from: Box<dyn Read> = match name {
                    "a.tar.gz" => Box::new(flate2::read::GzDecoder::new(file)),
                    "a.tar.zst" => Box::new(zstd::stream::read::Decoder::new(file).unwrap()),
                    _ => Box::new(file),
                };
                let mut tar = tar::Archive::new(from);
                for e in tar.entries().unwrap() {
                    let mut e = e.unwrap();
                    if e.header().entry_type().is_file() {
                        let at = e.path().unwrap().to_string_lossy().into_owned();
                        let mut got = vec![];
                        e.read_to_end(&mut got).unwrap();
                        assert!(got == read(&at), "{name}: {at}");
                        seen += 1;
                    }
                }
            }
            assert_eq!(seen, 305, "{name}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A file that can't be read ends it with its name, and leaves no archive.
    #[cfg(unix)]
    #[test]
    fn a_file_that_cant_be_read_is_named() {
        use std::os::unix::fs::PermissionsExt;
        let (dir, dev, path) = scratch("unread");
        let locked = dir.join("v1.2/sub/locked.txt");
        std::fs::write(&locked, "x").unwrap();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o0)).unwrap();
        for name in ["a.zip", "a.tar.gz"] {
            let paths = std::slice::from_ref(&path);
            let e = archive(&dev, paths, name, &AtomicBool::new(false), &|_| {}).unwrap_err();
            assert!(e.contains("locked.txt"), "{e}");
            assert!(!dir.join(name).exists());
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_stopped_one_leaves_no_zip() {
        let (dir, dev, path) = scratch("stopped");
        // Stopped once the first file is being read.
        let stop = AtomicBool::new(false);
        let got = archive(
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
        let got = archive(&dev, &picked, "All.zip", &AtomicBool::new(false), &|_| {}).unwrap();
        assert_eq!(got, (at("All.zip"), 4));

        let z = std::fs::File::open(dir.join("All.zip")).unwrap();
        let mut z = ferry_zip::Zip::open(z).unwrap();
        let mut names: Vec<String> = z
            .entries
            .iter()
            .map(|e| e.name.clone())
            .filter(|n| !n.ends_with('/'))
            .collect();
        names.sort();
        assert_eq!(
            names,
            ["A.txt", "a (2).txt", "v1.2/one.txt", "v1.2/sub/two.jpg"]
        );
        let got = z.read_name("a (2).txt", 100).unwrap().unwrap();
        assert_eq!(got, b"top");
        assert!(archive(&dev, &[], "x.zip", &AtomicBool::new(false), &|_| {}).is_err());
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
    fn a_typed_name_ends_in_zip_or_a_tars_extension() {
        for (typed, name) in [
            ("Trip", "Trip.zip"),
            (" Trip.zip ", "Trip.zip"),
            ("Trip.ZIP", "Trip.ZIP"),
            ("v1.2", "v1.2.zip"),
            ("ảnh", "ảnh.zip"),
            ("Trip.tar", "Trip.tar"),
            ("ảnh.TAR.GZ", "ảnh.TAR.GZ"),
            ("Trip.tgz", "Trip.tgz"),
            ("Trip.tar.bz2", "Trip.tar.bz2"),
            ("Trip.tar.zst", "Trip.tar.zst"),
            ("Trip.tzst.zip", "Trip.tzst"),
            ("Trip.gz", "Trip.gz.zip"),
            ("Trip.tar.gz.zip", "Trip.tar.gz"),
        ] {
            assert_eq!(archive_called(typed).unwrap(), name);
        }
        for bad in [
            "",
            "  ",
            ".zip",
            ".tar.gz",
            "a/b",
            "a\\b.tar",
            &"x".repeat(252),
        ] {
            assert!(archive_called(bad).is_err(), "{bad}");
        }
        assert_eq!(Kind::of("a.cbt"), Kind::Tar);
        assert_eq!(Kind::of("a.tbz"), Kind::TarBz2);
        assert_eq!(Kind::of("a.tar.xz"), Kind::Zip);
    }

    /// What's in a tar `bytes`, as (name, entry type, its bytes, date) in order, unpacked with the
    /// `tar` crate.
    fn tar_items(bytes: &[u8], kind: Kind) -> Vec<(String, bool, Vec<u8>, u64)> {
        use std::io::Read;
        let r: Box<dyn Read + '_> = match kind {
            Kind::Tar => Box::new(bytes),
            Kind::TarGz => Box::new(flate2::read::GzDecoder::new(bytes)),
            Kind::TarBz2 => Box::new(bzip2::read::BzDecoder::new(bytes)),
            Kind::TarZst => Box::new(zstd::stream::read::Decoder::new(bytes).unwrap()),
            Kind::Zip => unreachable!(),
        };
        let mut a = tar::Archive::new(r);
        a.entries()
            .unwrap()
            .map(|e| {
                let mut e = e.unwrap();
                let name = e.path().unwrap().to_string_lossy().into_owned();
                let dir = e.header().entry_type().is_dir();
                let mtime = e.header().mtime().unwrap();
                let mut data = vec![];
                e.read_to_end(&mut data).unwrap();
                (name, dir, data, mtime)
            })
            .collect()
    }

    #[test]
    fn a_folder_is_packed_as_a_tar_when_its_name_says_so() {
        let (dir, dev, path) = scratch("tars");
        // A name longer than a tar header's 100 bytes, and one not in ASCII.
        let long = format!("{}.txt", "n".repeat(150));
        std::fs::write(dir.join("v1.2/sub").join(&long), b"long").unwrap();
        std::fs::write(dir.join("v1.2/ảnh.txt"), b"vi").unwrap();
        let when = std::fs::metadata(dir.join("v1.2/one.txt"))
            .unwrap()
            .modified()
            .unwrap()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        for (name, kind) in [
            ("v.tar", Kind::Tar),
            ("v.tar.gz", Kind::TarGz),
            ("v.tbz2", Kind::TarBz2),
            ("v.tar.zst", Kind::TarZst),
        ] {
            let (made, n) = archive(
                &dev,
                std::slice::from_ref(&path),
                name,
                &AtomicBool::new(false),
                &|_| {},
            )
            .unwrap();
            assert!(made.ends_with(name), "{made}");
            assert_eq!(n, 4, "{name}");
            let mut got = tar_items(&std::fs::read(dir.join(name)).unwrap(), kind);
            got.sort();
            let names: Vec<(&str, bool)> = got.iter().map(|g| (g.0.as_str(), g.1)).collect();
            let long_name = format!("v1.2/sub/{long}");
            assert_eq!(
                names,
                [
                    ("v1.2/", true),
                    ("v1.2/empty/", true),
                    ("v1.2/one.txt", false),
                    ("v1.2/sub/", true),
                    (long_name.as_str(), false),
                    ("v1.2/sub/two.jpg", false),
                    ("v1.2/ảnh.txt", false),
                ],
                "{name}"
            );
            let one = got.iter().find(|g| g.0 == "v1.2/one.txt").unwrap();
            assert_eq!((one.2.as_slice(), one.3), (&b"one one one"[..], when));
            assert_eq!(got[4].2, b"long");
            // A stopped one leaves none, as a ZIP.
            let stop = AtomicBool::new(false);
            let again = format!("again {name}");
            assert!(
                archive(&dev, std::slice::from_ref(&path), &again, &stop, &|_| {
                    stop.store(true, Ordering::Relaxed)
                })
                .is_err()
            );
            assert!(!dir.join(&again).exists());
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
