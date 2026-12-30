//! The computer's own files, as a transport. Wrapped in a `Device`, so writes and deletes get the
//! same rules as on the phone: refuse if the file changed since it was opened, back up the old
//! version. Paths are the app's ("/a/b"); `platform::native` turns them into the computer's.

use crate::device::{DevError, Entry, Result, Transport, basename, dirname, err};
use crate::platform::{app_path, native, shown};
use std::fs;
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::time::UNIX_EPOCH;

pub struct Local;

fn io(path: &str, e: std::io::Error) -> DevError {
    DevError::Msg(format!("{}: {e}", shown(path)))
}

fn secs(m: &fs::Metadata) -> i64 {
    m.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs() as i64)
}

/// Size and modification time to the nanosecond: changes whenever the file is written.
fn version_of(m: &fs::Metadata) -> String {
    let ns = m
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_nanos());
    format!("{}-{ns}", m.len())
}

/// What a file being written takes besides its contents, and what happens to a link in its place.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kept {
    /// New contents of the file at the path: what that one had stays (permissions, tags...).
    There,
    /// Another file in its place: what came with its contents.
    Came,
}

/// Writes the file next to `path` with `write`, under a name of its own, then moves it to `path`,
/// so a failed write leaves the old file intact. Over the old file only when it `exists`: one
/// that came since the caller looked has no backup, so it stays and the write is refused. A link
/// there is written `through`, to the file it leads to, or replaced. Checks the new file has
/// `size` bytes; returns its version.
fn swap_in(
    path: &str,
    size: u64,
    exists: bool,
    kept: Kept,
    through: bool,
    write: impl FnOnce(&Path) -> std::io::Result<()>,
) -> Result<String> {
    let mut to = native(path);
    if exists && through && fs::symlink_metadata(&to).is_ok_and(|m| m.is_symlink()) {
        to = fs::canonicalize(&to).map_err(|e| io(path, e))?;
    }
    let tmp = to.with_file_name(crate::device::temp_name());
    let same = exists && kept == Kept::There;
    let put = || {
        write(&tmp)?;
        let len = fs::metadata(&tmp)?.len();
        if len != size {
            let why = format!("wrote {size} bytes but the file has {len}.");
            return Err(std::io::Error::other(why));
        }
        if same {
            crate::platform::keep_attributes(&to, &tmp)?;
            crate::platform::swap_file(&tmp, &to)
        } else if exists {
            fs::rename(&tmp, &to)
        } else {
            crate::platform::move_no_replace(&tmp, &to)
        }
    };
    if let Err(e) = put() {
        let _ = fs::remove_file(&tmp);
        if !exists && e.kind() == std::io::ErrorKind::AlreadyExists {
            return Err(DevError::Conflict(format!(
                "{} already exists on the device.",
                shown(path)
            )));
        }
        // The file's own name, not the temporary one, which nobody knows.
        return Err(io(path, e));
    }
    let m = fs::metadata(&to).map_err(|e| io(path, e))?;
    Ok(version_of(&m))
}

fn size_of(from: &Path) -> Result<u64> {
    let m = fs::metadata(from).map_err(|e| DevError::Msg(format!("{}: {e}", from.display())))?;
    Ok(m.len())
}

/// Whether the system marks it hidden: UF_HIDDEN on macOS (`~/Library`, `/usr`), the hidden
/// attribute on Windows.
pub(crate) fn flagged_hidden(m: &fs::Metadata) -> bool {
    #[cfg(target_os = "macos")]
    {
        use std::os::macos::fs::MetadataExt;
        const UF_HIDDEN: u32 = 0x8000;
        m.st_flags() & UF_HIDDEN != 0
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_HIDDEN: u32 = 0x2;
        m.file_attributes() & FILE_ATTRIBUTE_HIDDEN != 0
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        let _ = m;
        false
    }
}

/// Whether the computer's `path` is hidden, as a folder's listing would say: a dot name, or
/// marked hidden by the system. False for one that can't be looked at.
#[cfg(feature = "fsd")]
pub(crate) fn hidden_on_disk(path: &Path) -> bool {
    path.file_name()
        .is_some_and(|n| n.as_encoded_bytes().starts_with(b"."))
        || fs::symlink_metadata(path).is_ok_and(|m| flagged_hidden(&m))
}

fn entry(path: &str, m: &fs::Metadata) -> Entry {
    Entry {
        name: basename(path).to_string(),
        path: path.to_string(),
        dir: m.is_dir(),
        size: if m.is_dir() { 0 } else { m.len() },
        mtime: secs(m),
        hidden: flagged_hidden(m),
    }
}

/// Writes what `from` gives into `to`. A big file is written on a thread of its own while more of
/// it is read, as unpacking it takes about as long again; a few pieces of it are in memory.
fn pour(from: &mut dyn std::io::Read, mut to: fs::File, size: u64) -> std::io::Result<()> {
    use std::io::{Read, Write};
    use std::sync::mpsc::{channel, sync_channel};
    const PIECE: u64 = 1 << 20;
    if size <= PIECE {
        return std::io::copy(from, &mut to).map(|_| ());
    }
    std::thread::scope(|s| {
        let (full, pieces) = sync_channel::<Vec<u8>>(2);
        let (used, empty) = channel::<Vec<u8>>();
        let writer = s.spawn(move || {
            for mut piece in pieces {
                to.write_all(&piece)?;
                piece.clear();
                let _ = used.send(piece);
            }
            Ok(())
        });
        let mut read = Ok(());
        loop {
            let mut piece = empty.try_recv().unwrap_or_default();
            piece.reserve_exact(PIECE as usize);
            match from.take(PIECE).read_to_end(&mut piece) {
                Ok(0) => break,
                // It only stops taking them when a write failed, which it then tells.
                Ok(_) if full.send(piece).is_err() => break,
                Ok(_) => {}
                Err(e) => {
                    read = Err(e);
                    break;
                }
            }
        }
        drop(full);
        let wrote = writer
            .join()
            .unwrap_or_else(|_| Err(std::io::Error::other("the writing stopped.")));
        read.and(wrote)
    })
}

impl Transport for Local {
    fn kind(&self) -> &'static str {
        "pc"
    }

    fn label(&self) -> String {
        format!("This {}", crate::platform::COMPUTER)
    }

    fn default_dir(&self) -> String {
        dirs::home_dir()
            .map(|h| app_path(&h))
            .unwrap_or_else(|| "/".into())
    }

    fn quick_dirs(&self) -> Vec<(String, String)> {
        let mut out = vec![];
        if let Some(home) = dirs::home_dir() {
            out.push(("Home".to_string(), app_path(&home)));
            for name in ["Desktop", "Documents", "Downloads"] {
                let p = home.join(name);
                if p.is_dir() {
                    out.push((name.to_string(), app_path(&p)));
                }
            }
        }
        out
    }

    /// Lists hidden files too, like the phone transports; the app hides them unless asked.
    fn listdir(&self, path: &str) -> Result<Vec<Entry>> {
        if cfg!(windows) && path == "/" {
            return Ok(crate::platform::drive_letters()
                .into_iter()
                .map(|d| top(&d))
                .collect());
        }
        // Many items' details in each call where the system has one (macOS).
        if let Some(items) = crate::platform::listed(&native(path)) {
            let mut out = Vec::with_capacity(items.len());
            for it in items {
                let p = crate::device::join(path, &it.name);
                if it.again {
                    // A link is followed; a broken one is skipped, as below.
                    if let Ok(m) = fs::metadata(native(&p)) {
                        out.push(entry(&p, &m));
                    }
                } else {
                    out.push(Entry {
                        name: it.name,
                        path: p,
                        dir: it.dir,
                        size: it.size,
                        mtime: it.mtime,
                        hidden: it.hidden,
                    });
                }
            }
            return Ok(out);
        }
        let rd = fs::read_dir(native(path)).map_err(|e| io(path, e))?;
        let mut out = vec![];
        for item in rd.flatten() {
            let name = item.file_name().to_string_lossy().into_owned();
            let p = crate::device::join(path, &name);
            // The listing's own details: on Windows they come with the name, where asking for
            // each file again opened it (1.3 s for a folder of 20,000). A symlink is followed
            // (on Windows a junction too); a broken one is skipped.
            let m = match item.metadata() {
                Ok(m) if m.file_type().is_symlink() => fs::metadata(native(&p)),
                m => m,
            };
            if let Ok(m) = m {
                out.push(entry(&p, &m));
            }
        }
        Ok(out)
    }

    /// The system orders reads and writes itself, and a write is a rename over the file.
    fn reads_alone(&self) -> bool {
        true
    }

    /// `replace` ends in a move that refuses to replace (`swap_in`).
    fn writes_together(&self) -> bool {
        true
    }

    fn stat(&self, path: &str) -> Result<Option<Entry>> {
        if cfg!(windows) && path == "/" {
            return Ok(Some(top("/")));
        }
        match fs::metadata(native(path)) {
            Ok(m) => Ok(Some(entry(path, &m))),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(io(path, e)),
        }
    }

    fn read(&self, path: &str) -> Result<(Vec<u8>, String)> {
        let m = fs::metadata(native(path)).map_err(|e| io(path, e))?;
        if m.is_dir() {
            return err(format!("{} is a folder.", shown(path)));
        }
        let data = fs::read(native(path)).map_err(|e| io(path, e))?;
        Ok((data, version_of(&m)))
    }

    fn read_range(&self, path: &str, start: u64, len: u64) -> Result<Vec<u8>> {
        use std::io::{Read, Seek, SeekFrom};
        let mut f = fs::File::open(native(path)).map_err(|e| io(path, e))?;
        f.seek(SeekFrom::Start(start)).map_err(|e| io(path, e))?;
        let mut out = Vec::new();
        f.take(len).read_to_end(&mut out).map_err(|e| io(path, e))?;
        Ok(out)
    }

    fn version(&self, path: &str) -> Result<Option<String>> {
        Ok(fs::metadata(native(path))
            .ok()
            .filter(|m| m.is_file())
            .map(|m| version_of(&m)))
    }

    fn replace(&self, path: &str, data: &[u8], exists: bool) -> Result<String> {
        let size = data.len() as u64;
        swap_in(path, size, exists, Kept::There, true, |tmp| {
            if exists {
                // Closed to others until it has the old file's permissions.
                let mut f = crate::platform::create_private(tmp)?;
                std::io::Write::write_all(&mut f, data)
            } else {
                fs::write(tmp, data)
            }
        })
    }

    /// Copied by the system (a clone on APFS, which takes no time or space).
    fn read_to(
        &self,
        path: &str,
        to: &Path,
        read: &mut dyn FnMut(u64),
        _stop: &AtomicBool,
    ) -> Result<String> {
        let m = fs::metadata(native(path)).map_err(|e| io(path, e))?;
        if m.is_dir() {
            return err(format!("{} is a folder.", shown(path)));
        }
        let n = fs::copy(native(path), to).map_err(|e| io(path, e))?;
        read(n);
        Ok(version_of(&m))
    }

    fn replace_from(&self, path: &str, from: &Path, exists: bool) -> Result<String> {
        let old = native(path);
        swap_in(path, size_of(from)?, exists, Kept::There, true, |tmp| {
            if exists && crate::platform::more_open(from, &old) {
                // Not the system's copy, which others could read until it's closed to them.
                let mut f = crate::platform::create_private(tmp)?;
                std::io::copy(&mut fs::File::open(from)?, &mut f).map(|_| ())
            } else {
                fs::copy(from, tmp).map(|_| ())
            }
        })
    }

    fn put_new(&self, path: &str, data: &[u8]) -> Result<String> {
        let to = native(path);
        // Refused when anything has the name, a link too.
        let mut f = fs::File::create_new(&to).map_err(|e| io(path, e))?;
        let put = std::io::Write::write_all(&mut f, data);
        drop(f);
        let put = put.and_then(|()| fs::metadata(&to)).and_then(|m| {
            if m.len() == data.len() as u64 {
                return Ok(version_of(&m));
            }
            Err(std::io::Error::other("it wasn't all written."))
        });
        put.map_err(|e| {
            let _ = fs::remove_file(&to);
            io(path, e)
        })
    }

    fn replace_made(&self, path: &str, from: &Path, exists: bool) -> Result<String> {
        if exists {
            return self.replace_from(path, from, exists);
        }
        swap_in(path, size_of(from)?, exists, Kept::There, true, |tmp| {
            crate::platform::move_made(from, tmp)
        })
    }

    fn replace_reader(
        &self,
        path: &str,
        from: &mut dyn std::io::Read,
        size: u64,
        exists: bool,
    ) -> Result<String> {
        swap_in(path, size, exists, Kept::There, true, |tmp| {
            let f = if exists {
                crate::platform::create_private(tmp)?
            } else {
                fs::File::create(tmp)?
            };
            pour(from, f, size)
        })
    }

    fn replace_whole(
        &self,
        path: &str,
        from: &Path,
        exists: bool,
        through: bool,
    ) -> Result<String> {
        swap_in(path, size_of(from)?, exists, Kept::Came, through, |tmp| {
            crate::platform::copy_whole(from, tmp)
        })
    }

    fn delete(&self, path: &str, is_dir: bool) -> Result<()> {
        let r = if is_dir {
            fs::remove_dir(native(path))
        } else {
            fs::remove_file(native(path))
        };
        r.map_err(|e| io(path, e))
    }

    fn move_to(&self, from: &str, to: &str) -> Result<bool> {
        match crate::platform::move_no_replace(&native(from), &native(to)) {
            Ok(()) => Ok(true),
            Err(e) if crate::platform::other_disk(&e) => Ok(false),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Err(DevError::Conflict(
                format!("{} already exists there.", basename(to)),
            )),
            Err(e) => Err(io(from, e)),
        }
    }

    fn to_trash(&self, path: &str) -> Result<bool> {
        crate::platform::to_trash(&native(path)).map_err(DevError::Msg)
    }

    fn delete_forever(&self, path: &str) -> Result<bool> {
        let p = native(path);
        if path == "/" || (cfg!(windows) && dirname(path) == "/") {
            return err("A whole drive can't be deleted.");
        }
        let meta = fs::symlink_metadata(&p).map_err(|e| io(path, e))?;
        // A link is removed, not what it points to; on Windows a link to a folder is a folder.
        let r = if meta.is_dir() {
            fs::remove_dir_all(&p)
        } else {
            fs::remove_file(&p).or_else(|e| {
                if meta.file_type().is_symlink() {
                    fs::remove_dir(&p)
                } else {
                    Err(e)
                }
            })
        };
        r.map_err(|e| io(path, e))?;
        Ok(true)
    }

    fn max_file_size(&self, dir: &str) -> Option<u64> {
        crate::platform::max_file_size(dir)
    }

    fn make_dir(&self, path: &str) -> Result<()> {
        if dirname(path) == "/" && cfg!(windows) {
            return err("Folders can't be made next to the drives.");
        }
        fs::create_dir(native(path)).map_err(|e| io(path, e))
    }

    fn rename(&self, path: &str, new_name: &str) -> Result<()> {
        // Windows reads these as part of a path, or doesn't allow them in names.
        if cfg!(windows) && new_name.contains(['\\', ':', '*', '?', '"', '<', '>', '|']) {
            return err("Enter a name without \\ : * ? \" < > or |.");
        }
        fs::rename(
            native(path),
            native(&crate::device::join(&dirname(path), new_name)),
        )
        .map_err(|e| io(path, e))
    }

    /// The user's shell (a login shell, so PATH is as in a terminal), or PowerShell on Windows.
    fn shell(&self, dir: &str) -> Option<std::process::Command> {
        let mut c = if cfg!(windows) {
            let mut c = std::process::Command::new("powershell");
            c.arg("-NoLogo");
            c
        } else {
            let shell = std::env::var("SHELL")
                .ok()
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "/bin/sh".into());
            let mut c = std::process::Command::new(shell);
            c.arg("-l");
            c
        };
        c.current_dir(native(dir));
        Some(c)
    }

    /// The disk holding the home folder (named after the computer), and each other disk.
    fn space(&self) -> Vec<crate::device::Space> {
        let home = self.default_dir();
        let drives = crate::platform::drives();
        let holds_home = |d: &str| home.starts_with(&format!("{}/", d.trim_end_matches('/')));
        // On Windows the home folder's drive is among the drives: it's there once, at the
        // drive's own path, so the drives listed in "/" each show their space.
        let home_disk = drives
            .iter()
            .find(|(_, d)| holds_home(d))
            .map_or_else(|| home.clone(), |(_, d)| d.clone());
        let mut dirs = vec![(crate::platform::COMPUTER.to_string(), home_disk)];
        dirs.extend(drives.into_iter().filter(|(_, d)| !holds_home(d)));
        dirs.into_iter()
            .filter_map(|(name, dir)| {
                crate::platform::free_space(&dir).map(|(free, total)| crate::device::Space {
                    name,
                    free,
                    total,
                    path: dir,
                })
            })
            .collect()
    }
}

/// "/" on Windows, which holds the drives, or one of the drives in it.
fn top(name: &str) -> Entry {
    let path = if name == "/" {
        "/".to_string()
    } else {
        format!("/{name}")
    };
    Entry {
        name: name.to_string(),
        path,
        dir: true,
        size: 0,
        mtime: 0,
        hidden: false,
    }
}

#[cfg(test)]
mod kept;
#[cfg(test)]
mod tests {
    use crate::device::Device;

    #[cfg(target_os = "macos")]
    #[test]
    fn files_macos_marks_hidden_are_hidden() {
        let dir = std::env::temp_dir().join(format!("ferry-hidden-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("shown"), b"").unwrap();
        std::fs::write(dir.join("flagged"), b"").unwrap();
        assert!(
            std::process::Command::new("chflags")
                .arg("hidden")
                .arg(dir.join("flagged"))
                .status()
                .unwrap()
                .success()
        );
        let dev = Device::new(Box::new(super::Local));
        let mut got: Vec<_> = dev
            .listdir(&crate::platform::app_path(&dir))
            .unwrap()
            .into_iter()
            .map(|e| (e.name.clone(), e.is_hidden()))
            .collect();
        got.sort();
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(
            got,
            [("flagged".to_string(), true), ("shown".to_string(), false)]
        );
    }

    /// A message names the computer's files as it writes them ("C:\\Users\\me\\a.txt" on
    /// Windows), not as the app does ("/C:/Users/me/a.txt"): a copy's too.
    #[test]
    fn messages_name_files_as_the_computer_writes_them() {
        use crate::device::Transport;
        use crate::local::Local;
        use crate::platform::{app_path, shown};
        let dir = std::env::temp_dir().join(format!("ferry-shown-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let root = app_path(&dir);
        let dev = crate::device::Device::new(Box::new(Local));
        let gone = format!("{root}/gone.txt");
        let e = dev.remove(&gone).unwrap_err().to_string();
        assert_eq!(e, format!("No such file or folder: {}", shown(&gone)));
        let e = dev
            .mkdir(&format!("{root}/no/sub"))
            .unwrap_err()
            .to_string();
        assert_eq!(
            e,
            format!("Folder doesn't exist: {}", shown(&format!("{root}/no")))
        );
        let e = crate::transfer::walk(&dev, &gone, &root, &mut vec![]).unwrap_err();
        assert_eq!(e, format!("No such file or folder: {}", shown(&gone)));
        // The local device's own errors, from the computer's file system.
        let e = Local.read(&gone).unwrap_err().to_string();
        assert!(e.starts_with(&format!("{}: ", shown(&gone))), "{e}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn deleting_permanently_takes_folders_whole_but_never_a_drive() {
        let dir = std::env::temp_dir().join(format!("ferry-forever-test-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("folder/inner")).unwrap();
        std::fs::write(dir.join("folder/inner/a.txt"), b"a").unwrap();
        std::fs::write(dir.join("b.txt"), b"b").unwrap();
        let root = crate::platform::app_path(&dir);
        let dev = Device::new(Box::new(super::Local));
        dev.remove_forever(&format!("{root}/folder")).unwrap();
        dev.remove_forever(&format!("{root}/b.txt")).unwrap();
        let left = std::fs::read_dir(&dir).unwrap().count();
        let missing = dev.remove_forever(&format!("{root}/b.txt")).is_err();
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(left, 0);
        assert!(missing);
        assert!(dev.remove_forever("/").is_err());
    }

    #[test]
    fn mac_files_follow_the_device_rules() {
        let dir = std::env::temp_dir().join(format!("ferry-local-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let root = crate::platform::app_path(&dir);
        let dev = Device::new(Box::new(super::Local));
        let f = format!("{root}/a.txt");
        let w = dev.write(&f, b"one", None, true).unwrap();
        assert!(
            dev.write(&f, b"x", None, true).is_err(),
            "create refuses an existing file"
        );
        let (data, v) = dev.read(&f).unwrap();
        assert_eq!((data.as_slice(), &v), (&b"one"[..], &w.version));
        std::thread::sleep(std::time::Duration::from_millis(5));
        let w2 = dev.write(&f, b"two!", Some(&v), false).unwrap();
        assert!(w2.backup.is_some());
        assert!(
            dev.write(&f, b"three", Some(&v), false).is_err(),
            "stale version refused"
        );
        dev.mkdir(&format!("{root}/sub")).unwrap();
        std::fs::write(dir.join(".hidden"), b"").unwrap();
        let names: Vec<_> = dev
            .listdir(&root)
            .unwrap()
            .into_iter()
            .map(|e| e.name)
            .collect();
        assert_eq!(names, ["sub", ".hidden", "a.txt"]);
        let backups: Vec<_> = [w2.backup, dev.remove(&f).unwrap()]
            .into_iter()
            .flatten()
            .collect();
        dev.remove(&format!("{root}/sub")).unwrap();
        std::fs::remove_file(dir.join(".hidden")).unwrap();
        for b in backups {
            std::fs::remove_file(b).unwrap();
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Saves soon after one another keep the backup of what was there before the first; a
    /// delete is backed up anyway, and so is the first replace of a new file by that name.
    #[test]
    fn saves_in_quick_succession_keep_one_backup() {
        let dir = tempfile::tempdir().unwrap();
        let root = crate::platform::app_path(dir.path());
        let dev = Device::new(Box::new(super::Local));
        let f = format!("{root}/book.epub");
        dev.write(&f, b"original", None, true).unwrap();
        let first = dev.write(&f, b"one", None, false).unwrap().backup.unwrap();
        let second = dev.write(&f, b"two", None, false).unwrap().backup.unwrap();
        assert_eq!(first, second);
        assert_eq!(std::fs::read(&first).unwrap(), b"original");
        let gone = dev.remove(&f).unwrap().unwrap();
        assert_ne!(gone, first);
        assert_eq!(std::fs::read(&gone).unwrap(), b"two");
        dev.write(&f, b"new", None, true).unwrap();
        let again = dev
            .write(&f, b"newer", None, false)
            .unwrap()
            .backup
            .unwrap();
        assert_eq!(std::fs::read(&again).unwrap(), b"new");
        for b in [first, gone, again] {
            std::fs::remove_file(b).unwrap();
        }
    }

    fn names(dir: &std::path::Path) -> Vec<String> {
        let mut v: Vec<_> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            // macOS keeps a file's attributes in one of these on FAT and exFAT disks.
            .filter(|n| !n.starts_with("._"))
            .collect();
        v.sort();
        v
    }

    /// Two devices (so no lock is shared) back up files of one name into the one folder: each
    /// keeps its own contents, under a name of its own.
    #[test]
    fn files_of_one_name_backed_up_at_once_each_keep_theirs() {
        const EACH: usize = 40;
        let dir = tempfile::tempdir().unwrap();
        let start = std::sync::Barrier::new(4);
        let made: Vec<(String, String)> = std::thread::scope(|s| {
            let runs: Vec<_> = (0..4)
                .map(|t| {
                    let (dir, start) = (dir.path(), &start);
                    s.spawn(move || {
                        let dev = Device::new(Box::new(super::Local));
                        let files: Vec<_> = (0..EACH)
                            .map(|n| {
                                let d = dir.join(format!("{t}-{n}"));
                                std::fs::create_dir(&d).unwrap();
                                let f = d.join("one-name-at-once.txt");
                                let text = format!("contents {t} {n}");
                                std::fs::write(&f, &text).unwrap();
                                (crate::platform::app_path(&f), text)
                            })
                            .collect();
                        start.wait();
                        files
                            .into_iter()
                            .map(|(f, text)| (dev.remove(&f).unwrap().unwrap(), text))
                            .collect::<Vec<_>>()
                    })
                })
                .collect();
            runs.into_iter().flat_map(|r| r.join().unwrap()).collect()
        });
        let wrong = made
            .iter()
            .filter(|(b, text)| std::fs::read_to_string(b).ok().as_ref() != Some(text))
            .count();
        for (b, _) in &made {
            let _ = std::fs::remove_file(b);
        }
        assert_eq!((made.len(), wrong), (4 * EACH, 0));
    }

    /// "A.txt" and "a.txt" made at once: on a disk that takes them for one name, one is made and
    /// the other refused; on one that doesn't, both are made. What was written is never lost.
    #[test]
    fn names_differing_in_case_made_at_once_lose_nothing() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("Case"), b"").unwrap();
        let one_name = dir.path().join("case").exists();
        for round in 0..50 {
            let d = dir.path().join(round.to_string());
            std::fs::create_dir(&d).unwrap();
            let start = std::sync::Barrier::new(2);
            let made: Vec<_> = std::thread::scope(|s| {
                let runs: Vec<_> = ["A.txt", "a.txt"]
                    .map(|name| {
                        let f = crate::platform::app_path(&d.join(name));
                        let start = &start;
                        s.spawn(move || {
                            let dev = Device::new(Box::new(super::Local));
                            start.wait();
                            (name, dev.write(&f, name.as_bytes(), None, true))
                        })
                    })
                    .into_iter()
                    .collect();
                runs.into_iter().map(|r| r.join().unwrap()).collect()
            });
            let written: Vec<_> = made.iter().filter(|(_, r)| r.is_ok()).collect();
            assert_eq!(written.len(), if one_name { 1 } else { 2 });
            for (name, _) in &written {
                assert_eq!(std::fs::read(d.join(name)).unwrap(), name.as_bytes());
            }
            for (_, r) in &made {
                if let Err(e) = r {
                    assert!(matches!(e, crate::device::DevError::Conflict(_)), "{e}");
                }
            }
            assert_eq!(names(&d).len(), written.len(), "nothing else is left");
        }
    }

    /// A file another program makes after Ferry looked, and before its own is in place, stays:
    /// there's no backup of it.
    #[test]
    fn a_file_that_comes_during_a_write_is_not_replaced() {
        struct Comes(std::path::PathBuf, bool);
        impl std::io::Read for Comes {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                std::fs::write(&self.0, b"theirs")?;
                if std::mem::replace(&mut self.1, true) {
                    return Ok(0);
                }
                buf[..4].copy_from_slice(b"ours");
                Ok(4)
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("a.txt");
        let dev = Device::new(Box::new(super::Local));
        for create in [true, false] {
            let _ = std::fs::remove_file(&f);
            let path = crate::platform::app_path(&f);
            let e = dev
                .write_reader(&path, &mut Comes(f.clone(), false), 4, None, create)
                .err()
                .expect("refused");
            assert!(matches!(e, crate::device::DevError::Conflict(_)), "{e}");
            assert_eq!(std::fs::read(&f).unwrap(), b"theirs");
            assert_eq!(names(dir.path()), ["a.txt"]);
        }
    }

    /// What a crash left behind is never in the way of a write, nor taken for one; and a name as
    /// long as the disk allows is written.
    #[test]
    fn a_file_whose_reading_fails_is_not_left_there() {
        use super::{Local, fs};
        use crate::device::Transport;
        /// So many bytes, then an error, or the end.
        struct Cut(usize, bool);
        impl std::io::Read for Cut {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                if self.0 == 0 && self.1 {
                    return Err(std::io::Error::other("it broke"));
                }
                let n = buf.len().min(self.0).min(70_000);
                buf[..n].fill(7);
                self.0 -= n;
                Ok(n)
            }
        }
        let dir = std::env::temp_dir().join(format!("ferry-cut-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir(&dir).unwrap();
        let to = crate::platform::app_path(&dir.join("f"));
        let size = 5 << 20;
        for (from, why) in [(Cut(3 << 20, true), "it broke"), (Cut(3 << 20, false), "")] {
            let mut from = from;
            let e = Local.replace_reader(&to, &mut from, size, false);
            assert!(e.unwrap_err().to_string().contains(why));
            assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
        }
        let whole = size as usize;
        Local
            .replace_reader(&to, &mut Cut(whole, false), size, false)
            .unwrap();
        assert!(fs::read(dir.join("f")).unwrap() == vec![7; whole]);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_leftover_temporary_file_is_not_in_the_way() {
        let dir = tempfile::tempdir().unwrap();
        // As versions before named it; a folder, so writing through it would fail.
        std::fs::create_dir(dir.path().join(".a.txt.ferry-tmp")).unwrap();
        let root = crate::platform::app_path(dir.path());
        let dev = Device::new(Box::new(super::Local));
        let f = format!("{root}/a.txt");
        dev.write(&f, b"one", None, true).unwrap();
        assert_eq!(dev.read(&f).unwrap().0, b"one");
        dev.write(&format!("{root}/{}", "n".repeat(255)), b"", None, true)
            .unwrap();
        assert_eq!(names(dir.path()).len(), 3);
    }

    /// The listing made many items at a time (macOS) says what a `stat` of each says: names,
    /// kinds, sizes, times and the hidden mark, links followed and broken ones left out.
    #[cfg(target_os = "macos")]
    #[test]
    fn bulk_listing_matches_a_stat_of_each() {
        use super::*;
        use std::os::unix::ffi::OsStrExt;
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        std::fs::write(d.join("a.txt"), b"hello").unwrap();
        std::fs::write(d.join("Ünïcode name.bin"), vec![7u8; 5000]).unwrap();
        std::fs::create_dir(d.join("sub")).unwrap();
        std::fs::write(d.join("flagged"), b"x").unwrap();
        let c = std::ffi::CString::new(d.join("flagged").as_os_str().as_bytes()).unwrap();
        assert_eq!(unsafe { libc::chflags(c.as_ptr(), 0x8000) }, 0);
        std::os::unix::fs::symlink(d.join("a.txt"), d.join("link")).unwrap();
        std::os::unix::fs::symlink(d.join("sub"), d.join("folder link")).unwrap();
        std::os::unix::fs::symlink(d.join("gone"), d.join("broken")).unwrap();
        let root = app_path(d);
        let fast = Local.listdir(&root).unwrap();
        assert!(crate::platform::listed(d).is_some(), "bulk listing used");
        let mut slow: Vec<Entry> = std::fs::read_dir(d)
            .unwrap()
            .flatten()
            .filter_map(|i| {
                let p = crate::device::join(&root, &i.file_name().to_string_lossy());
                std::fs::metadata(native(&p)).ok().map(|m| entry(&p, &m))
            })
            .collect();
        let mut fast = fast;
        let key = |e: &Entry| e.name.clone();
        fast.sort_by_key(key);
        slow.sort_by_key(key);
        let show = |v: &[Entry]| {
            v.iter()
                .map(|e| {
                    format!(
                        "{} {} {} {} {} {}",
                        e.name, e.path, e.dir, e.size, e.mtime, e.hidden
                    )
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(show(&fast), show(&slow));
        assert_eq!(fast.len(), 6);
        assert!(fast.iter().any(|e| e.name == "flagged" && e.hidden));
        assert!(fast.iter().any(|e| e.name == "folder link" && e.dir));
    }
}
