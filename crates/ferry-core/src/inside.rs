//! Archives opened as folders. A ZIP (or APK, JAR…, RAR, 7z, tar, gz, ISO) at `/a/b.zip` is the folder
//! `/a/b.zip!`, and a file in it `/a/b.zip!/docs/c.txt`, as fsd names files in a ZIP. `Device`
//! lists, stats and reads such paths through here, so every view, the preview and copies work
//! in an archive as in a folder; changing one is refused.
//!
//! Nothing is unpacked to list an archive: its directory is read (`zipped::list`) and kept for
//! the last few archives. A file stored as it is is read in place, a range at a time; a
//! compressed one is unpacked as it's read into a scratch file (`zipped::extracted`), so no
//! size of it is held in memory, and that copy serves the ranges asked of it after.

use crate::device::{Device, Entry, basename, sort_listing};
use crate::preview::archive::{packed, zipped};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// Packed files' names that open as folders (with `packed::is_packed`'s RAR, 7z, tar, gz and ISO).
const ZIP_EXTS: &[&str] = &[
    "zip", "apk", "jar", "cbz", "xapk", "ipa", "aar", "war", "whl", "vsix", "nupkg",
];

/// Archives whose listings are kept.
const KEPT: usize = 4;
/// Unpacked files kept in the scratch folder for ranges read from them.
const COPIES: usize = 8;

/// Whether a file of this name is an archive that opens as a folder.
pub fn is_archive(name: &str) -> bool {
    let ext = name
        .rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default();
    ZIP_EXTS.contains(&ext.as_str()) || packed::is_packed(name)
}

/// The folder an archive opens as.
pub fn folder_of(archive: &str) -> String {
    format!("{archive}!")
}

/// `path` in an archive: the archive's own path, and the path in it ("" for its top, else
/// "docs/c.txt"). The last archive on the way counts, so one in another works too.
pub fn split(path: &str) -> Option<(&str, &str)> {
    path.match_indices('!').rev().find_map(|(i, _)| {
        let after = &path[i + 1..];
        let archive = &path[..i];
        ((after.is_empty() || after.starts_with('/')) && archive.len() > 1)
            .then_some(())
            .filter(|_| is_archive(basename(archive)))
            .map(|_| (archive, after.trim_start_matches('/')))
    })
}

/// Whether `path` is in an archive (or is the archive's folder).
pub fn is_inside(path: &str) -> bool {
    split(path).is_some()
}

/// A name as it's shown: an archive's folder ("b.zip!") without its mark.
pub fn shown_name(name: &str) -> &str {
    match name.strip_suffix('!') {
        Some(n) if is_archive(n) => n,
        _ => name,
    }
}

/// The path, in the archive `archive` opened as a folder, of the item its listing calls `name`
/// ("docs/c.txt", "./docs/"). None when it doesn't open as one (an EPUB tried as a ZIP).
pub fn path_in(archive: &str, name: &str) -> Option<String> {
    let inner = name.trim_start_matches("./").trim_matches('/');
    let path = format!("{}/{inner}", folder_of(archive));
    (!inner.is_empty() && split(&path) == Some((archive, inner))).then_some(path)
}

/// What putting files into an archive says.
pub const NOT_INTO: &str =
    "Files can't be put into an archive here. Paste them into a folder outside it.";

/// What changing a file in an archive says.
pub const READ_ONLY: &str = "Files in an archive can't be changed here. Copy them out of it first.";

#[derive(Clone)]
struct Item {
    /// Its own name, and its name in the archive (to read it by).
    name: String,
    packed_as: String,
    dir: bool,
    size: u64,
}

/// An archive's files by folder.
struct Tree {
    /// Each folder's ("" for the top, else "docs/sub") items.
    dirs: HashMap<String, Vec<Item>>,
    /// Every file and folder by its path in the archive.
    all: HashMap<String, Item>,
}

fn parent(p: &str) -> &str {
    p.rfind('/').map_or("", |i| &p[..i])
}

impl Tree {
    fn of(items: &[crate::preview::archive::Packed]) -> Tree {
        let mut t = Tree {
            dirs: HashMap::from([(String::new(), vec![])]),
            all: HashMap::new(),
        };
        for p in items {
            let clean = p.name.trim_start_matches("./").trim_matches('/');
            // Nothing outside the archive's top: no "..", no empty names.
            if clean.is_empty() || clean.split('/').any(|s| s.is_empty() || s == "..") {
                continue;
            }
            // Its folders, named or not.
            let mut at = 0;
            while let Some(i) = clean[at..].find('/') {
                let dir = &clean[..at + i];
                t.add(dir, format!("{dir}/"), true, 0);
                at += i + 1;
            }
            t.add(clean, p.name.clone(), p.dir, p.size);
        }
        t
    }

    fn add(&mut self, path: &str, packed_as: String, dir: bool, size: u64) {
        if self.all.contains_key(path) {
            return;
        }
        let item = Item {
            name: basename(path).to_string(),
            packed_as,
            dir,
            size,
        };
        if dir {
            self.dirs.entry(path.to_string()).or_default();
        }
        self.dirs
            .entry(parent(path).to_string())
            .or_default()
            .push(item.clone());
        self.all.insert(path.to_string(), item);
    }
}

/// A listing kept: the archive's path, size and mtime, and its tree.
type Listed = (String, u64, i64, Arc<Tree>);

/// The listings kept, newest last.
#[derive(Default)]
pub(crate) struct Kept(Mutex<Vec<Listed>>);

/// The archive at `archive` on `dev`, as a file, and its tree.
fn opened(dev: &Device, archive: &str) -> crate::device::Result<(Entry, Arc<Tree>)> {
    let st = dev
        .stat(archive)?
        .filter(|e| !e.dir)
        .ok_or_else(|| crate::device::DevError::Msg(format!("No such archive: {archive}")))?;
    let mut kept = dev.inside.0.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(i) = kept
        .iter()
        .position(|k| k.0 == archive && k.1 == st.size && k.2 == st.mtime)
    {
        let k = kept.remove(i);
        let tree = k.3.clone();
        kept.push(k);
        return Ok((st, tree));
    }
    drop(kept);
    let listing = zipped::list(dev, archive, st.size).map_err(crate::device::DevError::Msg)?;
    let tree = Arc::new(Tree::of(&listing.items));
    let mut kept = dev.inside.0.lock().unwrap_or_else(|e| e.into_inner());
    kept.retain(|k| k.0 != archive);
    kept.push((archive.to_string(), st.size, st.mtime, tree.clone()));
    let over = kept.len().saturating_sub(KEPT);
    kept.drain(..over);
    Ok((st, tree))
}

fn entry(archive: &str, inner: &str, item: &Item, mtime: i64) -> Entry {
    Entry {
        name: item.name.clone(),
        path: format!("{archive}!/{inner}"),
        dir: item.dir,
        size: item.size,
        mtime,
        hidden: false,
    }
}

/// The folder `inner` of the archive's files.
pub(crate) fn listdir(
    dev: &Device,
    archive: &str,
    inner: &str,
) -> crate::device::Result<Vec<Entry>> {
    let (st, tree) = opened(dev, archive)?;
    let items = tree.dirs.get(inner).ok_or_else(|| {
        crate::device::DevError::Msg(format!("No such folder in {}: {inner}", basename(archive)))
    })?;
    let mut out: Vec<Entry> = items
        .iter()
        .map(|i| {
            let p = if inner.is_empty() {
                i.name.clone()
            } else {
                format!("{inner}/{}", i.name)
            };
            entry(archive, &p, i, st.mtime)
        })
        .collect();
    sort_listing(&mut out);
    Ok(out)
}

/// The file or folder `inner` in the archive; its top ("") is a folder named as the archive.
pub(crate) fn stat(
    dev: &Device,
    archive: &str,
    inner: &str,
) -> crate::device::Result<Option<Entry>> {
    if inner.is_empty() {
        return Ok(dev.stat(archive)?.filter(|e| !e.dir).map(|e| Entry {
            name: e.name.clone(),
            path: folder_of(archive),
            dir: true,
            size: 0,
            mtime: e.mtime,
            hidden: false,
        }));
    }
    let (st, tree) = opened(dev, archive)?;
    Ok(tree
        .all
        .get(inner)
        .map(|i| entry(archive, inner, i, st.mtime)))
}

/// A file of the archive's, or why it can't be read.
fn file(dev: &Device, archive: &str, inner: &str) -> crate::device::Result<(Entry, Item)> {
    let (st, tree) = opened(dev, archive)?;
    match tree.all.get(inner) {
        Some(i) if !i.dir => Ok((st, i.clone())),
        Some(_) => Err(crate::device::DevError::Msg(format!(
            "{inner} is a folder."
        ))),
        None => Err(crate::device::DevError::Msg(format!(
            "No such file in {}: {inner}",
            basename(archive)
        ))),
    }
}

/// The version of a file in the archive: the archive's, and the file's name.
pub(crate) fn version(
    dev: &Device,
    archive: &str,
    inner: &str,
) -> crate::device::Result<Option<String>> {
    let Some(v) = dev.version(archive)? else {
        return Ok(None);
    };
    Ok(stat(dev, archive, inner)?.map(|_| format!("{v}!/{inner}")))
}

/// This run's scratch folder for files unpacked from archives.
pub fn scratch() -> PathBuf {
    std::env::temp_dir().join(format!("ferry-inside-{}", std::process::id()))
}

/// The folder of one version of an archive's unpacked files.
fn scratch_for(dev: &Device, archive: &Entry) -> PathBuf {
    let key = format!(
        "{}\n{}\n{}\n{}",
        dev.key(),
        archive.path,
        archive.size,
        archive.mtime
    );
    let h = blake3::hash(key.as_bytes()).to_hex();
    scratch().join(&h.as_str()[..16])
}

/// Removes all but the newest `COPIES` unpacked files: one being read on Windows stays.
fn forget_old(root: &Path) {
    let mut files: Vec<(std::time::SystemTime, PathBuf)> = std::fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .flat_map(|d| std::fs::read_dir(d.path()).into_iter().flatten().flatten())
        .filter_map(|f| Some((f.metadata().ok()?.modified().ok()?, f.path())))
        .collect();
    if files.len() <= COPIES {
        return;
    }
    files.sort();
    for (_, f) in &files[..files.len() - COPIES] {
        let _ = std::fs::remove_file(f);
    }
}

/// The file `inner` unpacked on the computer: a copy made once, used again after.
fn unpacked(dev: &Device, archive: &Entry, item: &Item) -> crate::device::Result<PathBuf> {
    let dir = scratch_for(dev, archive);
    let made = zipped::extracted(dev, &archive.path, archive.size, &item.packed_as, &dir)
        .map_err(crate::device::DevError::Msg)?;
    // Touched, so the newest copies are the ones in use.
    let _ = std::fs::File::options()
        .append(true)
        .open(&made)
        .and_then(|f| f.set_modified(std::time::SystemTime::now()));
    forget_old(&scratch());
    Ok(made)
}

/// Up to `len` bytes of the file from `start`: from where it lies in the archive when it's
/// stored as it is, else from its unpacked copy.
pub(crate) fn read_range(
    dev: &Device,
    archive: &str,
    inner: &str,
    start: u64,
    len: u64,
) -> crate::device::Result<Vec<u8>> {
    let (st, item) = file(dev, archive, inner)?;
    let end = item.size.min(start.saturating_add(len));
    if start >= end {
        return Ok(vec![]);
    }
    let span = zipped::stored_span(dev, archive, st.size, &item.packed_as)
        .map_err(crate::device::DevError::Msg)?;
    if let Some((at, _)) = span {
        return dev.read_range(archive, at + start, end - start);
    }
    use std::io::{Read, Seek};
    let path = unpacked(dev, &st, &item)?;
    let io = |e: std::io::Error| crate::device::DevError::Msg(format!("{inner}: {e}"));
    let mut f = std::fs::File::open(&path).map_err(io)?;
    f.seek(std::io::SeekFrom::Start(start)).map_err(io)?;
    let mut out = Vec::with_capacity((end - start) as usize);
    f.take(end - start).read_to_end(&mut out).map_err(io)?;
    Ok(out)
}

/// The whole file, and its version.
pub(crate) fn read(
    dev: &Device,
    archive: &str,
    inner: &str,
) -> crate::device::Result<(Vec<u8>, String)> {
    let (st, item) = file(dev, archive, inner)?;
    let data = read_range(dev, archive, inner, 0, item.size)?;
    let v = dev.version(archive)?.unwrap_or_default();
    let _ = st;
    Ok((data, format!("{v}!/{inner}")))
}

/// The file copied into `to` on the computer, a piece at a time (a compressed one unpacked as
/// it's read), and its version.
pub(crate) fn read_to(
    dev: &Device,
    archive: &str,
    inner: &str,
    to: &Path,
    read: &mut dyn FnMut(u64),
    stop: &std::sync::atomic::AtomicBool,
) -> crate::device::Result<String> {
    let (st, item) = file(dev, archive, inner)?;
    let io = |e: std::io::Error| crate::device::DevError::Msg(format!("{}: {e}", to.display()));
    let span = zipped::stored_span(dev, archive, st.size, &item.packed_as)
        .map_err(crate::device::DevError::Msg)?;
    if let Some((at, n)) = span {
        use std::io::Write;
        const PIECE: u64 = 4 << 20;
        let mut out = std::fs::File::create(to).map_err(io)?;
        let mut done = 0;
        while done < n {
            if stop.load(std::sync::atomic::Ordering::Relaxed) {
                return Err(crate::device::DevError::Msg("Stopped.".into()));
            }
            let piece = dev.read_range(archive, at + done, PIECE.min(n - done))?;
            if piece.is_empty() {
                return Err(crate::device::DevError::Msg(format!(
                    "{} ends sooner than it says.",
                    basename(archive)
                )));
            }
            out.write_all(&piece).map_err(io)?;
            done += piece.len() as u64;
            read(piece.len() as u64);
        }
        out.flush().map_err(io)?;
    } else {
        let copy = unpacked(dev, &st, &item)?;
        let n = std::fs::copy(&copy, to).map_err(io)?;
        read(n);
    }
    let v = dev.version(archive)?.unwrap_or_default();
    Ok(format!("{v}!/{inner}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn archive_paths_are_split_at_the_last_archive() {
        assert_eq!(split("/a/b.zip!"), Some(("/a/b.zip", "")));
        assert_eq!(split("/a/b.zip!/c/d.txt"), Some(("/a/b.zip", "c/d.txt")));
        assert_eq!(split("/a/B.JAR!/x"), Some(("/a/B.JAR", "x")));
        assert_eq!(
            split("/a/b.zip!/in.jar!/f"),
            Some(("/a/b.zip!/in.jar", "f"))
        );
        // Not an archive's name, or a "!" that isn't the mark.
        assert_eq!(split("/a/b.txt!/c"), None);
        assert_eq!(split("/a/b.zip!c"), None);
        assert_eq!(split("/a/wow!/b"), None);
        assert_eq!(split("/a/b.zip"), None);
        assert_eq!(shown_name("b.zip!"), "b.zip");
        assert_eq!(shown_name("wow!"), "wow!");
    }

    #[cfg(feature = "archive")]
    #[test]
    fn a_disc_image_is_a_folder_of_its_files() {
        let dir = std::env::temp_dir().join(format!("ferry-inside-iso-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let gz = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../ext/ferry-ext-archive/tests/discs/rockridge.iso.gz");
        let mut iso = Vec::new();
        let gz = std::fs::File::open(gz).unwrap();
        std::io::Read::read_to_end(&mut flate2::read::GzDecoder::new(gz), &mut iso).unwrap();
        let path = dir.join("disc.ISO");
        std::fs::write(&path, iso).unwrap();
        let d = Device::new(Box::new(crate::local::Local));
        let top = folder_of(&crate::platform::app_path(&path));
        let got: Vec<_> = d
            .listdir(&top)
            .unwrap()
            .into_iter()
            .map(|e| (e.name, e.dir, e.size))
            .collect();
        let want = [
            ("docs", true, 0),
            ("A long name, with ảnh.txt", false, 4),
            ("big.bin", false, 300_000),
            ("empty.txt", false, 0),
        ];
        assert_eq!(got, want.map(|(n, dir, size)| (n.to_string(), dir, size)));
        let hello = format!("{top}/docs/hello.txt");
        assert_eq!(d.read(&hello).unwrap().0, b"hello from inside the archive");
        assert_eq!(d.read(&format!("{top}/empty.txt")).unwrap().0, b"");
        // Listed and read where it is: nothing about it can be changed.
        assert!(d.write(&hello, b"x", None, false).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_zip_is_a_folder_of_its_files() {
        let dir = std::env::temp_dir().join(format!("ferry-inside-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let zip_path = dir.join("pack.zip");
        let zip = ferry_zip::write([
            ("top.txt", &b"hello, top"[..], false),
            // A folder named only by its file.
            ("docs/deep/note.md", &b"compressed ".repeat(1000), true),
        ]);
        std::fs::write(&zip_path, zip.unwrap()).unwrap();
        let mac = Device::new(Box::new(crate::local::Local));
        let zip = crate::platform::app_path(&zip_path);
        let top = folder_of(&zip);

        let names = |p: &str| -> Vec<(String, bool)> {
            mac.listdir(p)
                .unwrap()
                .into_iter()
                .map(|e| (e.name, e.dir))
                .collect()
        };
        assert_eq!(
            names(&top),
            [("docs".to_string(), true), ("top.txt".to_string(), false)]
        );
        assert_eq!(names(&format!("{top}/docs")), [("deep".to_string(), true)]);
        let st = mac.stat(&top).unwrap().unwrap();
        assert!(st.dir && st.name == "pack.zip");
        let note = format!("{top}/docs/deep/note.md");
        let e = mac.stat(&note).unwrap().unwrap();
        assert_eq!(
            (e.size, e.dir, e.path.as_str()),
            (11_000, false, note.as_str())
        );
        assert!(mac.stat(&format!("{top}/nope")).unwrap().is_none());

        // Stored: read in place; compressed: from its unpacked copy.
        assert_eq!(
            mac.read_range(&format!("{top}/top.txt"), 7, 100).unwrap(),
            b"top"
        );
        assert_eq!(mac.read_range(&note, 11, 10).unwrap(), b"compressed");
        assert_eq!(mac.read(&note).unwrap().0.len(), 11_000);
        let out = dir.join("out.md");
        mac.read_to(&note, &out, &mut |_| {}, &Default::default())
            .unwrap();
        assert_eq!(std::fs::metadata(&out).unwrap().len(), 11_000);
        assert!(mac.version(&note).unwrap().is_some());

        // Copied out of it, a file and a folder with what's in it.
        assert_eq!(
            path_in(&zip, "./docs/").as_deref(),
            Some(&*format!("{top}/docs"))
        );
        assert_eq!(path_in("/a/book.epub", "x.txt"), None);
        let to = dir.join("outside");
        std::fs::create_dir_all(&to).unwrap();
        let r = crate::transfer::run_transfer(
            &mac,
            &mac,
            true,
            1,
            &[format!("{top}/top.txt"), format!("{top}/docs")],
            &crate::platform::app_path(&to),
            crate::transfer::Opts {
                verify: true,
                ..Default::default()
            },
            &Default::default(),
            |_| {},
        )
        .unwrap();
        assert!(r.skipped.is_empty(), "{:?}", r.skipped);
        assert_eq!(std::fs::read(to.join("top.txt")).unwrap(), b"hello, top");
        assert_eq!(
            std::fs::read(to.join("docs/deep/note.md")).unwrap().len(),
            11_000
        );

        // Changes are refused.
        let refused = |r: crate::device::Result<()>| {
            assert!(r.is_err_and(|e| e.to_string() == READ_ONLY));
        };
        refused(
            mac.write(&format!("{top}/new.txt"), b"x", None, true)
                .map(drop),
        );
        refused(mac.mkdir(&format!("{top}/new")));
        refused(mac.remove(&format!("{top}/top.txt")).map(drop));
        refused(mac.rename(&format!("{top}/top.txt"), "b.txt").map(drop));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
