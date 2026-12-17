//! Extension drivers: executables named `ferry-db-<name>` in Ferry's drivers folder
//! (`platform::db_ext_dir`), spoken to with `ferry_db_protocol::Client`. None runs until it's
//! turned on by name in Settings > Databases, and one whose file changed since is off again. A
//! driver runs with the user's rights, so Ferry refuses one that others could have changed: on
//! Unix, a file or folder not the user's, or writable by others.

use super::{Applied, Backup, Driver, DriverInfo, Edit, Full, Node, Opened, Opts, Page, Query};
use super::{Result, Session, Structure, TableRef};
use ferry_db_protocol::export::Format;
use ferry_db_protocol::wire::Request;
use ferry_db_protocol::Client;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

pub(crate) const PREFIX: &str = "ferry-db-";

/// An extension Ferry has built in since: its file, if still in the folder, isn't run.
fn built_in(name: &str) -> bool {
    !is_ext(super::current_name(name))
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// A driver's file as it was when it was turned on.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
struct Stamp {
    len: u64,
    modified_ns: u64,
}

impl Stamp {
    fn of(path: &Path) -> Result<Stamp> {
        let m =
            std::fs::metadata(path).map_err(|e| format!("Can't read {}: {e}", path.display()))?;
        let modified_ns = m
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_nanos() as u64);
        Ok(Stamp {
            len: m.len(),
            modified_ns,
        })
    }
}

/// The drivers turned on, by name: kept beside the drivers folder, not in it.
#[derive(Serialize, Deserialize, Default)]
struct Turned {
    on: HashMap<String, Stamp>,
}

fn turned_file() -> PathBuf {
    crate::platform::db_ext_dir().with_file_name("db-drivers.json")
}

fn turned() -> Turned {
    std::fs::read(turned_file())
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

fn save_turned(t: &Turned) -> Result<()> {
    let file = turned_file();
    let fail = |e: std::io::Error| format!("Couldn't save which drivers are on: {e}");
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir).map_err(fail)?;
    }
    let tmp = file.with_extension("json.tmp");
    std::fs::write(
        &tmp,
        serde_json::to_vec_pretty(t).map_err(|e| e.to_string())?,
    )
    .map_err(fail)?;
    std::fs::rename(&tmp, &file).map_err(fail)
}

/// The driver's name for a file in the folder, when it's one: `ferry-db-csv` (and on Windows,
/// `ferry-db-csv.exe`) is "ferry-db-csv".
fn name_of(file: &str) -> Option<&str> {
    let name = if cfg!(windows) {
        let cut = file.len().checked_sub(4)?;
        file.get(cut..)?
            .eq_ignore_ascii_case(".exe")
            .then(|| &file[..cut])?
    } else {
        file
    };
    let rest = name.strip_prefix(PREFIX)?;
    (!rest.is_empty()
        && rest
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'))
    .then_some(name)
}

fn path_of(name: &str) -> PathBuf {
    let file = if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_string()
    };
    crate::platform::db_ext_dir().join(file)
}

/// The drivers in the folder, by name.
fn found() -> Vec<(String, PathBuf)> {
    let mut out: Vec<(String, PathBuf)> = std::fs::read_dir(crate::platform::db_ext_dir())
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let file = e.file_name();
            let name = name_of(file.to_str()?)?.to_string();
            Some((name, e.path()))
        })
        .collect();
    out.sort();
    out
}

#[cfg(unix)]
fn check_one(path: &Path, folder: bool, ancestor: bool) -> Result<()> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let meta = std::fs::symlink_metadata(path)
        .map_err(|e| format!("Can't read {}: {e}", path.display()))?;
    if meta.file_type().is_symlink() {
        return Err(format!(
            "{} is a link. Put the driver itself in the folder.",
            path.display()
        ));
    }
    // SAFETY: geteuid has no preconditions and can't fail.
    let me = unsafe { libc::geteuid() };
    if meta.uid() != me && meta.uid() != 0 {
        return Err(format!(
            "{} belongs to another user, so Ferry won't run it.",
            path.display()
        ));
    }
    let mode = meta.permissions().mode();
    // A folder such as /tmp, where only an entry's owner can replace it, is fine above.
    let sticky = ancestor && mode & 0o1000 != 0;
    if mode & 0o022 != 0 && !sticky {
        return Err(format!(
            "Other users can change {}, so Ferry won't run it. Make it writable only by you \
             (chmod go-w).",
            path.display()
        ));
    }
    if !folder && !meta.is_file() {
        return Err(format!("{} isn't a file.", path.display()));
    }
    if !folder && mode & 0o100 == 0 {
        return Err(format!(
            "{} can't be run. Make it executable (chmod +x).",
            path.display()
        ));
    }
    Ok(())
}

/// Whether Ferry will run the driver at `path`: nobody but the user (or the system) could have
/// changed it, its folder, or the folders above.
#[cfg(unix)]
fn trusted(path: &Path) -> Result<()> {
    check_one(path, false, false)?;
    let dir = path
        .parent()
        .and_then(|d| d.canonicalize().ok())
        .ok_or_else(|| format!("Can't find the folder {} is in.", path.display()))?;
    check_one(&dir, true, false)?;
    for up in dir.ancestors().skip(1) {
        check_one(up, true, true)?;
    }
    Ok(())
}

/// Windows: who may change the file isn't checked (its ACLs aren't read). The folder is in the
/// user's own AppData, which only they (and administrators) can write to unless changed.
#[cfg(not(unix))]
fn trusted(path: &Path) -> Result<()> {
    let meta = std::fs::symlink_metadata(path)
        .map_err(|e| format!("Can't read {}: {e}", path.display()))?;
    if meta.file_type().is_symlink() {
        return Err(format!(
            "{} is a link. Put the driver itself in the folder.",
            path.display()
        ));
    }
    if !meta.is_file() {
        return Err(format!("{} isn't a file.", path.display()));
    }
    Ok(())
}

fn start(name: &str, path: &Path) -> Result<Client> {
    let who = name.to_string();
    Client::spawn(path, name, move |line| eprintln!("{who}: {line}"))
}

/// What each driver said it is, while its file stays as it was.
static INFO: Mutex<Option<HashMap<String, (Stamp, DriverInfo)>>> = Mutex::new(None);

/// The driver's form, asked of it once while its file doesn't change. Its own name is replaced
/// by its file's, so it can't pass for another driver, and a field kind Ferry doesn't know
/// becomes text.
fn info(name: &str, path: &Path, stamp: Stamp) -> Result<DriverInfo> {
    if let Some((s, i)) = lock(&INFO).get_or_insert_default().get(name) {
        if *s == stamp {
            return Ok(i.clone());
        }
    }
    let mut info = start(name, path)?.info().clone();
    info.name = name.to_string();
    if info.title.trim().is_empty() {
        info.title = name.to_string();
    }
    for f in &mut info.fields {
        if !["text", "number", "file", "secret", "choice"].contains(&f.kind.as_str()) {
            f.kind = "text".into();
        }
    }
    lock(&INFO)
        .get_or_insert_default()
        .insert(name.to_string(), (stamp, info.clone()));
    Ok(info)
}

/// A driver that may run: turned on, its file unchanged since, and trusted.
fn ready(name: &str, on: &Turned) -> Result<(PathBuf, Stamp)> {
    let path = path_of(name);
    let Some(was) = on.on.get(name) else {
        if !path.exists() {
            return Err(format!(
                "The driver “{name}” isn't in Ferry's drivers folder. Put it there, then turn it \
                 on (Settings > Databases)."
            ));
        }
        return Err(format!(
            "The driver “{name}” is off. Turn it on in Settings > Databases."
        ));
    };
    let now = Stamp::of(&path)?;
    if now != *was {
        return Err(format!(
            "The driver “{name}” changed since it was turned on. Turn it on again in Settings > \
             Databases if you trust the new one."
        ));
    }
    trusted(&path)?;
    Ok((path, now))
}

/// The extension drivers that are on, for `db_drivers`. One that can't start is left out, and
/// Settings says why.
pub fn drivers() -> Vec<Box<dyn Driver>> {
    let on = turned();
    let mut names: Vec<&String> = on.on.keys().filter(|n| !built_in(n)).collect();
    names.sort();
    names
        .into_iter()
        .filter_map(|name| {
            let got = ready(name, &on).and_then(|(path, stamp)| {
                let info = info(name, &path, stamp)?;
                Ok(Box::new(Ext { path, info }) as Box<dyn Driver>)
            });
            got.map_err(|e| eprintln!("{name}: {e}")).ok()
        })
        .collect()
}

/// The extension driver called `name`, when it may run.
pub fn driver(name: &str) -> Result<Box<dyn Driver>> {
    let (path, stamp) = ready(name, &turned())?;
    let info = info(name, &path, stamp)?;
    Ok(Box::new(Ext { path, info }))
}

/// Whether `name` is an extension driver's (it may be off).
pub fn is_ext(name: &str) -> bool {
    name.starts_with(PREFIX)
}

/// A driver in the folder, as Settings lists it.
#[derive(Serialize, Clone, Debug)]
pub struct DbExt {
    pub name: String,
    pub path: String,
    pub on: bool,
    /// What it called itself, when it's on.
    pub title: Option<String>,
    /// Why it's off though turned on, or why it can't be turned on.
    pub problem: Option<String>,
}

pub fn list() -> Vec<DbExt> {
    let on = turned();
    let mut out: Vec<DbExt> = found()
        .into_iter()
        .map(|(name, path)| {
            let mut e = DbExt {
                path: crate::platform::app_path(&path),
                on: false,
                title: None,
                problem: None,
                name,
            };
            if built_in(&e.name) {
                e.problem = Some("Ferry has this built in now, so its file can be deleted.".into());
            } else if on.on.contains_key(&e.name) {
                match ready(&e.name, &on).and_then(|(p, s)| info(&e.name, &p, s)) {
                    Ok(i) => {
                        e.on = true;
                        e.title = Some(i.title);
                    }
                    Err(err) => e.problem = Some(err),
                }
            } else if let Err(err) = trusted(&path) {
                e.problem = Some(err);
            }
            e
        })
        .collect();
    // Turned on, but its file is gone.
    for name in on.on.keys() {
        if !built_in(name) && !out.iter().any(|e| e.name == *name) {
            out.push(DbExt {
                name: name.clone(),
                path: crate::platform::app_path(&path_of(name)),
                on: false,
                title: None,
                problem: Some("Its file isn't in the drivers folder any more.".into()),
            });
        }
    }
    out
}

/// An extension driver that's on.
struct Ext {
    path: PathBuf,
    info: DriverInfo,
}

impl Driver for Ext {
    fn info(&self) -> DriverInfo {
        self.info.clone()
    }

    fn connect(&self, fields: &HashMap<String, String>, opts: Opts) -> Result<Box<dyn Session>> {
        let mut fields = fields.clone();
        // A file reaches the driver as the computer writes its paths.
        let mut files = vec![];
        for f in self.info.fields.iter().filter(|f| f.kind == "file") {
            if let Some(v) = fields.get_mut(&f.key).filter(|v| !v.trim().is_empty()) {
                let p = crate::platform::native(v);
                *v = p.to_string_lossy().into_owned();
                files.push(p);
            }
        }
        // A server's only file is its CA certificate, which isn't what changes.
        if self.info.fields.iter().any(|f| f.key == "host") {
            files.clear();
        }
        let client = start(&self.info.name, &self.path)?;
        client.call::<()>(Request::Connect {
            fields,
            allow: opts.allow,
        })?;
        Ok(Box::new(ExtSession {
            client,
            allow: opts.allow,
            backup: opts.backup.filter(|_| opts.allow && !files.is_empty()),
            files,
            backed: Mutex::new(false),
        }))
    }
}

struct ExtSession {
    client: Client,
    allow: bool,
    /// How to back up its files before the first change, when it may change them.
    backup: Option<Backup>,
    /// Its "file" fields, on the computer; none for a server's.
    files: Vec<PathBuf>,
    /// They were backed up.
    backed: Mutex<bool>,
}

impl ExtSession {
    /// Backs the session's files up before what may be its first change: the first SQL run or
    /// edits saved. Ferry can't tell which SQL changes data, so any counts. Returns the backup.
    fn before_change(&self) -> Result<Option<String>> {
        let Some(backup) = self.backup.as_ref().filter(|_| self.allow) else {
            return Ok(None);
        };
        let mut backed = lock(&self.backed);
        if *backed {
            return Ok(None);
        }
        let mut made = None;
        for f in self.files.iter().filter(|f| f.is_file()) {
            let mut copy = |dest: &Path| {
                std::fs::copy(f, dest)
                    .map(|_| ())
                    .map_err(|e| format!("Couldn't back up {}: {e}", f.display()))
            };
            made = Some(backup(f, &mut copy)?);
        }
        *backed = true;
        Ok(made)
    }
}

impl Session for ExtSession {
    fn tree(&self, at: &[String]) -> Result<Vec<Node>> {
        self.client.call(Request::Tree { at: at.to_vec() })
    }

    fn structure(&self, table: &TableRef) -> Result<Structure> {
        self.client.call(Request::Structure {
            table: table.clone(),
        })
    }

    fn count(&self, table: &TableRef) -> Result<u64> {
        self.client.call(Request::Count {
            table: table.clone(),
        })
    }

    fn open(&self, query: Query, rows: usize) -> Result<Opened> {
        if matches!(query, Query::Sql { .. }) {
            self.before_change()?;
        }
        self.client.call(Request::Open { query, rows })
    }

    fn fetch(&self, cursor: u32, rows: usize) -> Result<Page> {
        self.client.call(Request::Fetch { cursor, rows })
    }

    fn close_cursor(&self, cursor: u32) {
        let _ = self.client.call::<()>(Request::CloseCursor { cursor });
    }

    fn cell(&self, cursor: u32, row: u64, col: usize) -> Result<Full> {
        self.client.call(Request::Cell { cursor, row, col })
    }

    fn cancel(&self) {
        self.client.cancel();
    }

    fn apply(&self, cursor: u32, edits: Vec<Edit>, dry_run: bool) -> Result<Applied> {
        let made = if dry_run { None } else { self.before_change()? };
        let mut a: Applied = self.client.call(Request::Apply {
            cursor,
            edits,
            dry_run,
        })?;
        a.backup = made.or(a.backup);
        Ok(a)
    }

    fn export(&self, query: Query, format: Format, to: &Path) -> Result<u64> {
        self.client.call(Request::Export {
            query,
            format,
            to: to.to_string_lossy().into_owned(),
        })
    }

    fn backs_up(&self) -> bool {
        self.backup.is_some()
    }

    fn file(&self) -> Option<PathBuf> {
        self.files.first().cloned()
    }
}

/// Turns the driver `name` on (after checking it can be trusted, and that it answers) or off, and
/// lists the drivers again.
pub fn turn(name: String, on: bool) -> Result<Vec<DbExt>> {
    let mut t = turned();
    if on {
        name_of(&name).ok_or_else(|| format!("“{name}” isn't a driver's name."))?;
        if built_in(&name) {
            return Err(format!("Ferry has “{name}” built in now."));
        }
        let path = path_of(&name);
        trusted(&path)?;
        let stamp = Stamp::of(&path)?;
        // It must answer, in this protocol's version, before it counts as on.
        lock(&INFO).get_or_insert_default().remove(&name);
        info(&name, &path, stamp)?;
        t.on.insert(name, stamp);
    } else {
        t.on.remove(&name);
    }
    save_turned(&t)?;
    Ok(list())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_ferry_db_files_are_drivers() {
        let exe = |n: &str| {
            if cfg!(windows) {
                format!("{n}.exe")
            } else {
                n.to_string()
            }
        };
        assert_eq!(name_of(&exe("ferry-db-csv")), Some("ferry-db-csv"));
        assert_eq!(name_of(&exe("ferry-db-my_sql2")), Some("ferry-db-my_sql2"));
        assert_eq!(name_of(&exe("ferry-db-")), None);
        assert_eq!(name_of(&exe("ferry-db-a b")), None);
        assert_eq!(name_of(&exe("other")), None);
        assert_eq!(name_of("ferry-db-csv.txt"), None);
        assert!(is_ext("ferry-db-csv") && !is_ext("sqlite"));
        assert!(built_in("ferry-db-fsid") && !built_in("ferry-db-postgres"));
    }

    #[cfg(unix)]
    #[test]
    fn a_driver_others_can_change_is_refused() {
        use std::os::unix::fs::PermissionsExt;
        // Under the user's home: the temp folder's parents may be anyone's.
        let home = dirs::home_dir().unwrap();
        let dir = tempfile::tempdir_in(&home).unwrap();
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let exe = dir.path().join("ferry-db-x");
        std::fs::write(&exe, "#!/bin/sh\n").unwrap();
        let mode = |m| std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(m)).unwrap();
        mode(0o644);
        assert!(trusted(&exe).unwrap_err().contains("chmod +x"));
        mode(0o777);
        assert!(trusted(&exe).unwrap_err().contains("chmod go-w"));
        mode(0o755);
        // The home folder may itself be open to others on some machines; then that's said.
        match trusted(&exe) {
            Ok(()) => {}
            Err(e) => assert!(e.contains("Other users can change"), "{e}"),
        }
        let link = dir.path().join("ferry-db-y");
        std::os::unix::fs::symlink(&exe, &link).unwrap();
        assert!(trusted(&link).unwrap_err().contains("is a link"));
    }

    #[test]
    fn a_changed_file_is_off_again() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("ferry-db-x");
        std::fs::write(&f, "one").unwrap();
        let was = Stamp::of(&f).unwrap();
        std::fs::write(&f, "three").unwrap();
        assert_ne!(Stamp::of(&f).unwrap(), was);
    }

    /// The example driver, run through `Ext` as the Databases view runs it. Build it first:
    /// `cargo build -p ferry-db-protocol`, then `cargo test --lib -- --ignored ext_runs`.
    #[test]
    #[ignore = "needs the example driver built"]
    fn ext_runs_the_csv_driver() {
        let exe = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/debug/ferry-db-csv");
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("t.csv"), "a,b\n1,x\n2,y\n").unwrap();
        let info = start("ferry-db-csv", &exe).unwrap().info().clone();
        let d = Ext { path: exe, info };
        let fields = [(
            "folder".to_string(),
            dir.path().to_string_lossy().into_owned(),
        )]
        .into();
        let s = d.connect(&fields, Opts::default()).unwrap();
        let t = TableRef {
            schema: "main".into(),
            name: "t".into(),
        };
        assert_eq!(s.count(&t).unwrap(), 2);
        assert!(!s.backs_up() && s.file().is_none());
        let o = s
            .open(
                Query::Table {
                    table: t,
                    sort: None,
                    filter: None,
                },
                10,
            )
            .unwrap();
        assert_eq!(o.page.rows.len(), 2);
        s.cancel();
    }
}
