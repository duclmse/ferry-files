//! Safety: the backups made before a change or delete, putting one back, and clearing them.

use crate::device::{self, Device, WriteResult};
use serde::Serialize;

/// The backups, newest first. The index loses the lines of backups no longer there.
pub fn backups() -> Vec<Backup> {
    let dir = device::backup_dir();
    if let Err(e) = device::BackupNote::tidy(&dir) {
        eprintln!("Couldn't tidy the backups' index: {e}");
    }
    list_backups(&dir)
}

#[derive(Serialize, Clone, Debug)]
pub struct Backup {
    /// The backup's path on the computer (an app path).
    pub file: String,
    /// The file's name when it was backed up.
    pub name: String,
    pub size: u64,
    /// When the backup was made (seconds).
    pub mtime: i64,
    /// Where it came from, for backups made since the app started noting it.
    pub note: Option<device::BackupNote>,
}

pub fn list_backups(dir: &std::path::Path) -> Vec<Backup> {
    let notes = device::BackupNote::read_all(dir);
    let mut out: Vec<Backup> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let file = e.file_name().to_string_lossy().into_owned();
            let m = e.metadata().ok().filter(|m| m.is_file())?;
            if file == "index.tsv" || file.starts_with('.') {
                return None;
            }
            let note = notes.get(&file).cloned();
            let name = note
                .as_ref()
                .map(|n| device::basename(&n.path).to_string())
                .unwrap_or_else(|| backup_name(&file));
            let mtime = m
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_secs() as i64);
            Some(Backup {
                file: crate::platform::app_path(&e.path()),
                name,
                size: m.len(),
                mtime,
                note,
            })
        })
        .collect();
    out.sort_by(|a, b| b.mtime.cmp(&a.mtime).then_with(|| b.file.cmp(&a.file)));
    out
}

/// The original name in a backup's file name: "20250101-120000-a.txt" or "20250101-120000-2-a.txt".
pub fn backup_name(file: &str) -> String {
    let mut rest = file;
    for _ in 0..2 {
        match rest.split_once('-') {
            Some((head, tail)) if head.chars().all(|c| c.is_ascii_digit()) => rest = tail,
            _ => return file.to_string(),
        }
    }
    if let Some((n, tail)) = rest.split_once('-') {
        if !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()) {
            return tail.to_string();
        }
    }
    rest.to_string()
}

/// Puts the backup `file` (an app path in the backups folder) back at `path` on `dev`. A file
/// there now is replaced, and backed up first like any other replaced file. An SQLite database
/// on the computer (`pc`) goes back with its journal files gone, or SQLite would apply the newer
/// ones to the older file, and is refused while a database session (`dbs`) has it open. Slow: on
/// a background thread.
pub fn restore(
    dev: &Device,
    mac: bool,
    file: &str,
    path: &str,
    dbs: &crate::db::Sessions,
) -> Result<WriteResult, String> {
    let msg = |e: device::DevError| e.to_string();
    if mac && dbs.has_file(&crate::platform::native(path)) {
        return Err(format!(
            "{} is open as a database. Close the database, then restore it.",
            device::basename(path)
        ));
    }
    let sqlite = mac && is_sqlite(&crate::platform::native(file));
    let dir = device::backup_dir();
    let f = crate::platform::native(file);
    if f.parent() != Some(dir.as_path()) {
        return Err("That isn't one of the app's backups.".into());
    }
    if !f.is_file() {
        return Err(format!("Can't find the backup {file}."));
    }
    let parent = device::dirname(path);
    if !dev.stat(&parent).map_err(msg)?.is_some_and(|e| e.dir) {
        return Err(format!(
            "The folder {parent} isn't there any more. Use Restore to… to put it in another folder."
        ));
    }
    if sqlite {
        for end in ["-wal", "-shm", "-journal"] {
            let side = format!("{path}{end}");
            if dev.stat(&side).map_err(msg)?.is_some() {
                dev.remove(&side).map_err(msg)?;
            }
        }
    }
    let now = dev.version(path).map_err(msg)?;
    dev.write_from(path, &f, now.as_deref(), now.is_none())
        .map_err(msg)
}

/// Puts the backup `file` into folder `dir` on `dev` as a new file, under the name it had (`name`),
/// or "name (restored).ext", "name (restored 2).ext"… when that's taken: nothing there is
/// replaced. For a backup whose folder is gone, or whose device isn't connected. Returns the
/// path it went to. Slow: on a background thread.
pub fn restore_to(dev: &Device, file: &str, dir: &str, name: &str) -> Result<String, String> {
    let msg = |e: device::DevError| e.to_string();
    let backups = device::backup_dir();
    let f = crate::platform::native(file);
    if f.parent() != Some(backups.as_path()) {
        return Err("That isn't one of the app's backups.".into());
    }
    if !f.is_file() {
        return Err(format!("Can't find the backup {file}."));
    }
    if !dev.stat(dir).map_err(msg)?.is_some_and(|e| e.dir) {
        return Err(format!("The folder {dir} isn't there."));
    }
    let (stem, ext) = match name.rfind('.') {
        Some(i) if i > 0 => (&name[..i], &name[i..]),
        _ => (name, ""),
    };
    for n in 0..1000 {
        let tried = match n {
            0 => name.to_string(),
            1 => format!("{stem} (restored){ext}"),
            n => format!("{stem} (restored {n}){ext}"),
        };
        let path = device::join(dir, &tried);
        if dev.stat(&path).map_err(msg)?.is_some() {
            continue;
        }
        // Made new: if a file got there meanwhile, it's refused rather than replaced.
        dev.write_from(&path, &f, None, true).map_err(msg)?;
        return Ok(path);
    }
    Err(format!("Every name like {name} is taken in {dir}."))
}

/// Whether the file starts as an SQLite database does.
pub fn is_sqlite(f: &std::path::Path) -> bool {
    use std::io::Read;
    let mut head = [0u8; 16];
    std::fs::File::open(f)
        .and_then(|mut h| h.read_exact(&mut head))
        .is_ok()
        && &head == b"SQLite format 3\0"
}

/// Moves the whole backups folder to the Trash, so it can still be got back from there. A new one
/// is started with the next backup.
pub fn clear_backups() -> Result<(), String> {
    let dir = device::backup_dir();
    if !dir.exists() {
        return Ok(());
    }
    crate::platform::trash_context()
        .delete(&dir)
        .map_err(|e| format!("Couldn't move the backups to the Trash: {e}"))
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_database_open_in_a_session_is_not_restored() {
        let t = crate::db::testdb::sample();
        let dbs = crate::db::Sessions::default();
        let id = dbs.add(
            Box::new(crate::db::sqlite::SqliteSession::open(&t.path).unwrap()),
            false,
        );
        let mac = crate::device::Device::new(Box::new(crate::local::Local));
        let path = crate::platform::app_path(&t.path);
        let before = std::fs::read(&t.path).unwrap();
        let Err(e) = super::restore(&mac, true, "/nowhere/backup.db", &path, &dbs) else {
            panic!("restored");
        };
        assert!(e.contains("is open as a database"), "{e}");
        assert_eq!(std::fs::read(&t.path).unwrap(), before);
        // Closed, it gets as far as checking the backup.
        dbs.remove(id);
        let Err(e) = super::restore(&mac, true, "/nowhere/backup.db", &path, &dbs) else {
            panic!("restored");
        };
        assert!(e.contains("isn't one of the app's backups"), "{e}");
    }

    #[test]
    fn backups_know_where_they_came_from() {
        assert_eq!(super::backup_name("20250101-120000-a-b.txt"), "a-b.txt");
        assert_eq!(super::backup_name("20250101-120000-2-a.txt"), "a.txt");
        assert_eq!(super::backup_name("odd.txt"), "odd.txt");
        let dir = std::env::temp_dir().join(format!("ferry-backup-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mac = crate::device::Device::new(Box::new(crate::local::Local));
        let f = crate::platform::app_path(&dir.join("note.txt"));
        let v = mac.write(&f, b"one", None, true).unwrap().version;
        let b = mac
            .write(&f, b"two", Some(&v), false)
            .unwrap()
            .backup
            .unwrap();
        let listed = super::list_backups(&crate::device::backup_dir());
        let mine = listed
            .iter()
            .find(|x| crate::platform::native(&x.file) == std::path::Path::new(&b))
            .expect("listed");
        let note = mine.note.as_ref().expect("noted");
        assert_eq!(
            (
                note.place.as_str(),
                note.path.as_str(),
                note.reason.as_str()
            ),
            ("pc", f.as_str(), "replaced")
        );
        assert_eq!(mine.name, "note.txt");
        assert_eq!(note.ident, None);

        // Restore to…: beside the file, under a name that isn't taken.
        let to = super::restore_to(
            &mac,
            &mine.file,
            &crate::platform::app_path(&dir),
            "note.txt",
        )
        .unwrap();
        assert!(to.ends_with("/note (restored).txt"), "{to}");
        assert_eq!(std::fs::read(crate::platform::native(&to)).unwrap(), b"one");
        std::fs::remove_file(&b).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_index_loses_gone_backups_and_repeats() {
        let dir = std::env::temp_dir().join(format!("ferry-index-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a"), "a").unwrap();
        let index = "a\tmac\t/a\treplaced\n\
                     gone\tmac\t/g\tdeleted\n\
                     a\tmac\t/a\treplaced\n\
                     a\tadb:Pixel 7\t/b\tdeleted\tSERIAL\n";
        std::fs::write(dir.join("index.tsv"), index).unwrap();
        crate::device::BackupNote::tidy(&dir).unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.join("index.tsv")).unwrap(),
            "a\tmac\t/a\treplaced\na\tadb:Pixel 7\t/b\tdeleted\tSERIAL\n"
        );
        let notes = crate::device::BackupNote::read_all(&dir);
        assert_eq!(notes["a"].ident.as_deref(), Some("SERIAL"));
        // Noted when the computer was "mac": it's "pc" now.
        std::fs::write(dir.join("index.tsv"), "a\tmac\t/a\treplaced\n").unwrap();
        assert_eq!(crate::device::BackupNote::read_all(&dir)["a"].place, "pc");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
