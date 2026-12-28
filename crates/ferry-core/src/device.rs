//! Device files over a transport (adb or MTP), with the same safety rules as yomi-files.py:
//! every write refuses if the file changed since it was read, keeps a backup of the old version
//! on the computer, and is verified afterwards.

pub mod reader;

use crate::files::web;
use serde::Serialize;
use std::fmt;

pub use ferry_logic::entry::{Entry, basename, dirname, join, name_order, natural_lower};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::AtomicBool;

#[derive(Debug)]
pub enum DevError {
    Msg(String),
    /// The file changed on the device, or already exists when creating.
    Conflict(String),
}

impl fmt::Display for DevError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DevError::Msg(m) | DevError::Conflict(m) => f.write_str(m),
        }
    }
}

pub type Result<T> = std::result::Result<T, DevError>;

/// From this many items, a folder is sorted on every core.
const SORT_TOGETHER: usize = 10_000;

/// The order `Device::listdir` gives: folders first, then by name (`name_order`: ignoring
/// case, numbers by value). Each name is lowercased once, not at every comparison, which was
/// most of the time a big folder took to sort.
pub fn sort_listing(entries: &mut [Entry]) {
    use rayon::prelude::*;
    let together = entries.len() >= SORT_TOGETHER;
    let lower: Vec<String> = if together {
        entries.par_iter().map(|e| e.name.to_lowercase()).collect()
    } else {
        entries.iter().map(|e| e.name.to_lowercase()).collect()
    };
    let mut order: Vec<usize> = (0..entries.len()).collect();
    let es = &*entries;
    let compare = |&i: &usize, &j: &usize| {
        es[j]
            .dir
            .cmp(&es[i].dir)
            .then_with(|| natural_lower(&lower[i], &lower[j]))
            .then_with(|| es[i].name.cmp(&es[j].name))
    };
    if together {
        order.par_sort_by(compare);
    } else {
        order.sort_by(compare);
    }
    // Put the items in that order, moving each once.
    let mut taken: Vec<Entry> = entries.iter_mut().map(std::mem::take).collect();
    for (slot, i) in entries.iter_mut().zip(order) {
        *slot = std::mem::take(&mut taken[i]);
    }
}

/// Whether a transport (`Transport::kind`) is a phone's: adb, MTP or an iPhone.
pub fn is_phone(kind: &str) -> bool {
    matches!(kind, "adb" | "mtp" | "iphone")
}

/// A new file on this computer to `read_into`, whose write errors name it.
pub struct FileOut<'a> {
    f: std::fs::File,
    to: &'a Path,
}

impl<'a> FileOut<'a> {
    pub fn create(to: &'a Path) -> Result<FileOut<'a>> {
        let f = std::fs::File::create(to)
            .map_err(|e| DevError::Msg(format!("Can't write {}: {e}", to.display())))?;
        Ok(FileOut { f, to })
    }
}

impl std::io::Write for FileOut<'_> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.f.write(buf).map_err(|e| {
            std::io::Error::new(e.kind(), format!("Can't write {}: {e}", self.to.display()))
        })
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.f.flush()
    }
}

/// Where a device's files are, for another device to fetch them itself rather than through
/// this computer (`Transport::fetch`).
// No Debug: it holds a login.
#[derive(Clone, PartialEq, Eq)]
pub enum Reach {
    /// A bucket, which another bucket of the same account and endpoint copies from.
    S3 {
        base: String,
        region: String,
        access: String,
        bucket: String,
    },
    /// An fsd's gRPC API, which another fsd reads from with this login.
    Fsd {
        /// "https://host:port" or "http://host:port".
        server: String,
        /// The Authorization header it takes, if any.
        authorization: Option<String>,
        /// With https: the SHA-256 fingerprint of the certificate it was seen with.
        certificate: Option<String>,
    },
}

/// A file in the temporary folder, deleted when this is dropped.
pub(crate) struct TempFile(pub std::path::PathBuf);

impl TempFile {
    pub(crate) fn new() -> TempFile {
        static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        TempFile(std::env::temp_dir().join(format!("ferry-files-copy-{}-{n}", std::process::id())))
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// A write into a `read_into` target that failed: the copy's other end stopped, or the disk did.
pub fn wrote(e: std::io::Error) -> DevError {
    DevError::Msg(e.to_string())
}

pub fn err<T>(msg: impl Into<String>) -> Result<T> {
    Err(DevError::Msg(msg.into()))
}

const NO_WEB: &str =
    "Only a connected computer whose Ferry allows it downloads from web addresses.";

/// A picture made small where it is (`Transport::thumbnail`).
#[derive(Clone, Debug)]
pub struct SmallPicture {
    /// Encoded: a JPEG, or a PNG when `png`.
    pub bytes: Vec<u8>,
    pub png: bool,
    /// The picture's own size, upright.
    pub width: u32,
    pub height: u32,
}

/// A picture's similar-pictures hashes as the device made them (`Transport::picture_hashes`).
#[derive(Clone, Debug)]
pub struct PictureHash {
    /// As it was asked for.
    pub path: String,
    /// The file's when it was hashed, to tell it from a file changed since it was listed.
    pub size: u64,
    pub mtime: i64,
    /// None when the device couldn't hash it (or made another kind of hash than this build's):
    /// the caller reads it instead.
    pub hashed: Option<fs_protocol::pictures::Hashed>,
    /// The AI model's vector, when one was asked for and made by this build's way
    /// (`Model::how`), packed (`fs_protocol::pictures::ai::pack`).
    pub vector: Option<Vec<u8>>,
}

/// What each transport implements. Paths passed in are already normalised by `norm`.
pub trait Transport: Send + Sync {
    fn kind(&self) -> &'static str;
    fn label(&self) -> String;
    fn default_dir(&self) -> String;
    fn quick_dirs(&self) -> Vec<(String, String)>;
    fn listdir(&self, path: &str) -> Result<Vec<Entry>>;
    fn stat(&self, path: &str) -> Result<Option<Entry>>;
    /// Whether listing, stat and reading may run beside the device's other work, without waiting
    /// for its lock: true where the system takes them in any order (the computer's own disks,
    /// where a write is a rename). A phone's protocol takes one thing at a time.
    fn reads_alone(&self) -> bool {
        false
    }
    /// Whether new files may be written side by side: true only where many calls may run at once
    /// and a write told its file is new (`exists` false) never replaces one that came meanwhile.
    fn writes_together(&self) -> bool {
        false
    }
    /// Whether nothing on it can be changed: it says so to every write.
    fn only_read(&self) -> bool {
        false
    }
    /// The file's bytes and a version string that changes whenever the file changes.
    fn read(&self, path: &str) -> Result<(Vec<u8>, String)>;
    /// Up to `len` bytes of the file from `start`, without reading the rest of it; fewer at the
    /// end of the file. For streaming media into the preview.
    fn read_range(&self, path: &str, start: u64, len: u64) -> Result<Vec<u8>>;
    fn version(&self, path: &str) -> Result<Option<String>>;
    /// Writes the whole file (under a temporary name, then swapped in). Returns the new version.
    fn replace(&self, path: &str, data: &[u8], exists: bool) -> Result<String>;
    /// Copies the file into `to` on this computer, so a big file isn't held in memory, and
    /// returns its version. `read` is told the size of each piece read, and `stop` cancels
    /// between pieces. By default it's `read_into` the file.
    fn read_to(
        &self,
        path: &str,
        to: &Path,
        read: &mut dyn FnMut(u64),
        stop: &AtomicBool,
    ) -> Result<String> {
        self.read_into(path, &mut FileOut::create(to)?, read, stop)
    }
    /// As `read_to`, into `out`: a copy between two servers then needs no file on this computer.
    /// By default the file is read a part at a time with `read_range`.
    fn read_into(
        &self,
        path: &str,
        out: &mut dyn std::io::Write,
        read: &mut dyn FnMut(u64),
        stop: &AtomicBool,
    ) -> Result<String> {
        const PART: u64 = 4 << 20;
        let Some(e) = self.stat(path)?.filter(|e| !e.dir) else {
            return err(format!(
                "No such file: {}",
                crate::platform::shown_on(self.kind(), path)
            ));
        };
        // The version first, so a change while it's read shows as a different one next time.
        let version = match self.version(path)? {
            Some(v) => v,
            None => {
                return err(format!(
                    "No such file: {}",
                    crate::platform::shown_on(self.kind(), path)
                ));
            }
        };
        let mut at = 0u64;
        while at < e.size {
            if stop.load(std::sync::atomic::Ordering::Relaxed) {
                return err("Cancelled.");
            }
            let part = self.read_range(path, at, PART.min(e.size - at))?;
            if part.is_empty() {
                return err(format!("Read {at} bytes but the file has {}.", e.size));
            }
            out.write_all(&part).map_err(wrote)?;
            at += part.len() as u64;
            read(part.len() as u64);
        }
        Ok(version)
    }
    /// As `replace`, with the new contents in file `from` on this computer. By default the whole
    /// file is read first.
    fn replace_from(&self, path: &str, from: &Path, exists: bool) -> Result<String> {
        let data = std::fs::read(from)
            .map_err(|e| DevError::Msg(format!("Can't read {}: {e}", from.display())))?;
        self.replace(path, &data, exists)
    }
    /// As `replace_from`, with file `from` itself rather than new contents for the one there: its
    /// permissions, tags and dates come along where the transport can (this computer's files).
    /// A link at `path` is written `through`, or replaced. By default it's `replace_from`.
    fn replace_whole(
        &self,
        path: &str,
        from: &Path,
        exists: bool,
        through: bool,
    ) -> Result<String> {
        let _ = through;
        self.replace_from(path, from, exists)
    }
    /// A new small file, never over one that's there. This computer's is written under its own
    /// name at once, so the app being killed just then can leave it cut short: only for a file
    /// that's still where it came from.
    fn put_new(&self, path: &str, data: &[u8]) -> Result<String> {
        self.replace(path, data, false)
    }
    /// As `replace_from`, with file `from` no longer needed: it may be moved there.
    fn replace_made(&self, path: &str, from: &Path, exists: bool) -> Result<String> {
        self.replace_from(path, from, exists)
    }
    /// As `replace`, with the `size` bytes `from` gives, whose read fails (rather than ends) when
    /// they can't all come: a file cut short is never taken for the whole one. By default they're
    /// put in a file on this computer first, for `replace_from`.
    fn replace_reader(
        &self,
        path: &str,
        from: &mut dyn std::io::Read,
        size: u64,
        exists: bool,
    ) -> Result<String> {
        let _ = size;
        let spool = TempFile::new();
        let mut f = std::fs::File::create(&spool.0)
            .map_err(|e| DevError::Msg(format!("Can't write {}: {e}", spool.0.display())))?;
        std::io::copy(from, &mut f).map_err(|e| DevError::Msg(e.to_string()))?;
        drop(f);
        self.replace_from(path, &spool.0, exists)
    }
    /// Whether `read_into` and `replace_reader` pass a file on as it comes, rather than through
    /// memory or a file on this computer: a copy between two such devices then streams.
    fn streams(&self) -> bool {
        false
    }
    /// How another device could fetch this one's files itself (`fetch`), if any can.
    fn reach(&self) -> Option<Reach> {
        None
    }
    /// Whether `fetch` can take files from `from`, as far as can be told without asking.
    fn fetches(&self, from: &Reach) -> bool {
        let _ = from;
        false
    }
    /// As `replace`, with the file of `size` bytes at `from_path` where `from` reaches, which
    /// this device fetches itself. `Ok(None)` when it turned out it can't, before writing
    /// anything: the copy then goes through this computer.
    fn fetch(
        &self,
        path: &str,
        from: &Reach,
        from_path: &str,
        size: u64,
        exists: bool,
    ) -> Result<Option<String>> {
        let _ = (path, from, from_path, size, exists);
        Ok(None)
    }
    fn delete(&self, path: &str, is_dir: bool) -> Result<()>;
    /// Moves a file, or a folder with everything in it, to the system's Trash (the Recycle Bin on
    /// Windows). Ok(false) when there's none for it (a phone, a network drive, a USB stick) and
    /// nothing was changed: the caller deletes it with a backup instead.
    fn to_trash(&self, _path: &str) -> Result<bool> {
        Ok(false)
    }
    /// Deletes a file, or a folder with everything in it, with no backup, in one step. Ok(false)
    /// when the transport has no such delete: `Device::remove_forever` then deletes a phone's
    /// one item at a time, and refuses a server's, which always keeps a backup.
    fn delete_forever(&self, _path: &str) -> Result<bool> {
        Ok(false)
    }
    fn make_dir(&self, path: &str) -> Result<()>;
    /// Moves a file or folder to `to`, a path that isn't taken, in one step, as a file system does
    /// on one disk: nothing is copied. Ok(false) when it can't (another disk, or a transport with
    /// no such move), and nothing changed: the caller copies and removes instead.
    fn move_to(&self, _from: &str, _to: &str) -> Result<bool> {
        Ok(false)
    }
    /// Renames a file or folder within its folder. The caller has checked the new name is free.
    fn rename(&self, path: &str, new_name: &str) -> Result<()>;
    /// Each storage's free and total bytes, when the transport can tell.
    fn space(&self) -> Vec<Space> {
        vec![]
    }
    /// The largest file folder `dir`'s disk can hold, when it's known to be small (FAT's 4 GB).
    fn max_file_size(&self, _dir: &str) -> Option<u64> {
        None
    }
    fn refresh(&self) {}
    /// The picture at `path` (a JPEG, PNG, GIF, WebP or BMP) made small and upright by the
    /// device itself, its longest side at most `side`, so the whole file needn't come over the
    /// network. None when the device can't (only fsd's gRPC server does), or not for this file:
    /// the caller reads the file instead.
    fn thumbnail(&self, _path: &str, _side: u32) -> Option<SmallPicture> {
        None
    }
    /// The pictures at `paths` hashed by the device itself, as `fs_protocol::pictures` hashes
    /// them, so the photos needn't come over the network. Each answer goes to `got` as it comes,
    /// in any order, until `got` says to stop. With `model`, the AI model's vectors too, where
    /// the device has the model. False when the device can't (only fsd's gRPC server does), or
    /// the call failed: those `got` wasn't given are read instead.
    fn picture_hashes(
        &self,
        _paths: &[String],
        _model: Option<fs_protocol::pictures::Model>,
        _got: &mut dyn FnMut(PictureHash) -> bool,
    ) -> bool {
        false
    }
    /// Whether it can download files from web addresses itself, for this sign-in (only fsd's gRPC
    /// server does, once its config says so).
    fn web_downloads(&self) -> bool {
        false
    }
    /// Has the device download a file from a web address into one of its folders. It goes on
    /// without this computer.
    fn download_from_web(&self, _ask: &web::Ask) -> Result<web::Download> {
        err(NO_WEB)
    }
    /// The device's downloads from web addresses, each given to `got` as it is and then as it
    /// changes, until `got` says to stop (false). `got` gets None whenever nothing came for
    /// `web::QUIET`.
    fn watch_web_downloads(
        &self,
        _got: &mut dyn FnMut(Option<web::Download>) -> bool,
    ) -> Result<()> {
        err(NO_WEB)
    }
    /// Stops the download, which leaves nothing behind. One that has ended is left as it is.
    fn cancel_web_download(&self, _id: &str) -> Result<()> {
        err(NO_WEB)
    }
    /// Names under `dir` (any depth) that the transport's own index has for `text` (a regular
    /// expression with `regex`; in the same case with `case`): up to `max`, and whether that's
    /// all of them. With `typed`, `text` is a search in the index's own syntax (`ext:pdf`),
    /// passed on as it is, and `regex` and `case` don't count. None when it has no index (only
    /// Everything and remote fsd servers do).
    fn search(
        &self,
        _dir: &str,
        _text: &str,
        _regex: bool,
        _case: bool,
        _typed: bool,
        _max: usize,
    ) -> Option<Result<(Vec<Entry>, bool)>> {
        None
    }
    /// Stops the file copies under way and any started later, for letting go of the device:
    /// it's being disconnected. Called without the device's lock, which a copy holds.
    fn stop(&self) {}
    /// Up to `count` of the folder's items from `offset`, for transports whose folders can be
    /// too big to list at once. None when the transport lists whole folders.
    /// `sort` is ("name", "size", "date" or "kind", ascending), and the second item of the
    /// answer how many items the folder has in all.
    fn listdir_page(
        &self,
        _path: &str,
        _offset: u64,
        _count: u64,
        _sort: (&str, bool),
    ) -> Option<Result<(Vec<Entry>, u64)>> {
        None
    }
    /// The command that starts an interactive shell in `dir`, for the terminal (which runs it in
    /// a pseudo-terminal). None when the device has no command line.
    fn shell(&self, _dir: &str) -> Option<std::process::Command> {
        None
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct Space {
    pub name: String,
    pub free: u64,
    pub total: u64,
    /// The folder the storage starts at, for telling which one a folder is on; "" when unknown.
    pub path: String,
}

/// Copies `from` into a new file `to`, a piece at a time, for `Transport::read_to`: `read` is told
/// each piece's size, and `stop` cancels. `what` names the file in errors. Gives the bytes copied.
pub fn pour(
    from: &mut dyn std::io::Read,
    to: &Path,
    what: &str,
    read: &mut dyn FnMut(u64),
    stop: &AtomicBool,
) -> Result<u64> {
    pour_into(from, &mut FileOut::create(to)?, what, read, stop)
}

/// As `pour`, into `out`.
pub fn pour_into(
    from: &mut dyn std::io::Read,
    out: &mut dyn std::io::Write,
    what: &str,
    read: &mut dyn FnMut(u64),
    stop: &AtomicBool,
) -> Result<u64> {
    let mut buf = vec![0u8; 1 << 20];
    let mut total = 0u64;
    loop {
        if stop.load(std::sync::atomic::Ordering::Relaxed) {
            return err("Cancelled.");
        }
        let n = match from.read(&mut buf) {
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return err(format!("Couldn't read {what}: {e}")),
        };
        if n == 0 {
            return Ok(total);
        }
        out.write_all(&buf[..n]).map_err(wrote)?;
        total += n as u64;
        read(n as u64);
    }
}

/// Absolute, normalised device path ("/a/b", never a trailing slash except "/").
pub fn norm(path: &str) -> Result<String> {
    if !path.starts_with('/') {
        return err(format!("Use an absolute device path, not {path:?}."));
    }
    let mut parts: Vec<&str> = Vec::new();
    for seg in path.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            s => parts.push(s),
        }
    }
    Ok(format!("/{}", parts.join("/")))
}

/// One line of the backups index (`index.tsv` in the backups folder): the backup's file name,
/// where the file was ("pc" or "adb:Pixel 7"), its path there, "replaced" or "deleted", and
/// which device that was (`Device::ident`), so two phones of one model are told apart. Lines
/// written before that have four columns, and no `ident`.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct BackupNote {
    pub file: String,
    pub place: String,
    pub path: String,
    pub reason: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ident: Option<String>,
}

/// Held while the index is written: a line appended while it's tidied would be lost.
static INDEX_LOCK: Mutex<()> = Mutex::new(());

fn index_lock() -> std::sync::MutexGuard<'static, ()> {
    INDEX_LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

const INDEX: &str = "index.tsv";

fn file_name(p: &std::path::Path) -> String {
    p.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

impl BackupNote {
    fn append(&self, dir: &std::path::Path) -> std::io::Result<()> {
        use std::io::Write;
        let clean = |s: &str| s.replace(['\t', '\n', '\r'], " ");
        let mut line = format!(
            "{}\t{}\t{}\t{}",
            clean(&self.file),
            clean(&self.place),
            clean(&self.path),
            clean(&self.reason)
        );
        if let Some(id) = &self.ident {
            line = format!("{line}\t{}", clean(id));
        }
        line.push('\n');
        let _g = index_lock();
        let mut f = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(dir.join(INDEX))?;
        // One write per line: with O_APPEND it lands whole, even when two backups are noted at
        // once (writeln! may split it into several writes that interleave).
        f.write_all(line.as_bytes())
    }

    /// The notes in the index, by backup file name.
    pub fn read_all(dir: &std::path::Path) -> std::collections::HashMap<String, BackupNote> {
        let text = std::fs::read_to_string(dir.join(INDEX)).unwrap_or_default();
        text.lines()
            .filter_map(|l| {
                let mut c = l.split('\t');
                let n = BackupNote {
                    file: c.next()?.into(),
                    place: c.next()?.into(),
                    path: c.next()?.into(),
                    reason: c.next()?.into(),
                    ident: c.next().filter(|s| !s.is_empty()).map(Into::into),
                };
                Some((n.file.clone(), n))
            })
            .collect()
    }

    /// Rewrites the index without the lines of backups that aren't in `dir` any more (cleared,
    /// or deleted by hand) and without repeated lines, when it has any. Written to a temporary
    /// file and swapped in, so a cut-short tidy leaves the old index whole.
    pub fn tidy(dir: &std::path::Path) -> std::io::Result<()> {
        let _g = index_lock();
        let index = dir.join(INDEX);
        let text = match std::fs::read_to_string(&index) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e),
        };
        let mut seen = std::collections::HashSet::new();
        let kept: Vec<&str> = text
            .lines()
            .filter(|l| {
                let file = l.split('\t').next().unwrap_or("");
                !file.is_empty()
                    && !file.contains(['/', '\\'])
                    && dir.join(file).is_file()
                    && seen.insert(*l)
            })
            .collect();
        if kept.len() == text.lines().count() {
            return Ok(());
        }
        let part = dir.join(".index.tsv.partial");
        let body: String = kept.iter().map(|l| format!("{l}\n")).collect();
        std::fs::write(&part, body)?;
        std::fs::rename(&part, &index)
    }
}

pub fn backup_dir() -> PathBuf {
    crate::platform::backup_dir()
}

#[derive(Serialize)]
pub struct WriteResult {
    pub version: String,
    pub backup: Option<String>,
}

/// A connected device. Operations are serialised: libmtp isn't thread-safe, and the
/// check-then-write sequence must not interleave with another write. New files on the computer
/// are the exception (`Transport::writes_together`).
pub struct Device {
    t: Box<dyn Transport>,
    /// Taken alone by all but the writes of new files that may go side by side
    /// (`Transport::writes_together`), which share it.
    op: std::sync::RwLock<()>,
    /// The archives opened as folders lately (`inside`).
    pub(crate) inside: crate::inside::Kept,
    /// Which device this is, beyond its kind and name: a phone's USB serial number, a server's
    /// address (`connect::add`). Noted with its backups.
    ident: Option<String>,
}

impl Device {
    /// `path` for showing in a message: the computer's as it writes them ("C:\\Users\\me" on
    /// Windows), another device's as it is.
    pub fn shown(&self, path: &str) -> String {
        crate::platform::shown_on(self.t.kind(), path)
    }

    pub fn new(t: Box<dyn Transport>) -> Self {
        Device {
            t,
            op: Default::default(),
            inside: Default::default(),
            ident: None,
        }
    }

    /// The device, known as `ident` (see `Device::ident`).
    pub fn with_ident(mut self, ident: Option<String>) -> Self {
        self.ident = ident;
        self
    }

    /// Which device this is beyond its `place`: a phone's USB serial number, a server's address;
    /// None for the computer.
    pub fn ident(&self) -> Option<&str> {
        self.ident.as_deref()
    }

    fn lock(&self) -> std::sync::RwLockWriteGuard<'_, ()> {
        self.op.write().unwrap_or_else(|e| e.into_inner())
    }

    /// The lock, for a read, unless the transport reads alongside its other work
    /// (`Transport::reads_alone`): a big file read on a slow disk or a share held up listing the
    /// next folder. A read can't break a write's check-then-write.
    fn read_lock(&self) -> Option<std::sync::RwLockWriteGuard<'_, ()>> {
        (!self.t.reads_alone()).then(|| self.lock())
    }

    pub fn kind(&self) -> &'static str {
        self.t.kind()
    }
    /// See `Transport::writes_together`.
    pub fn writes_together(&self) -> bool {
        self.t.writes_together()
    }
    pub fn only_read(&self) -> bool {
        self.t.only_read()
    }
    pub fn label(&self) -> String {
        self.t.label()
    }
    pub fn default_dir(&self) -> String {
        self.t.default_dir()
    }
    pub fn quick_dirs(&self) -> Vec<(String, String)> {
        self.t.quick_dirs()
    }

    pub fn refresh(&self) {
        let _g = self.lock();
        self.t.refresh();
    }

    /// See `Transport::search`.
    pub fn search(
        &self,
        dir: &str,
        text: &str,
        regex: bool,
        case: bool,
        typed: bool,
        max: usize,
    ) -> Option<Result<(Vec<Entry>, bool)>> {
        let dir = match norm(dir) {
            Ok(d) => d,
            Err(e) => return Some(Err(e)),
        };
        if crate::inside::is_inside(&dir) {
            return None;
        }
        let _g = self.lock();
        self.t.search(&dir, text, regex, case, typed, max)
    }

    /// See `Transport::stop`.
    pub fn stop(&self) {
        self.t.stop();
    }

    pub fn listdir(&self, path: &str) -> Result<Vec<Entry>> {
        let path = norm(path)?;
        if let Some((archive, inner)) = crate::inside::split(&path) {
            return crate::inside::listdir(self, archive, inner);
        }
        let _g = self.read_lock();
        let mut entries = self.t.listdir(&path)?;
        sort_listing(&mut entries);
        Ok(entries)
    }

    /// Up to `count` of the folder's items from `offset` in the order `sort` (see
    /// `Transport::listdir_page`), and how many it has in all. The whole folder when the
    /// transport doesn't page, from `offset` 0 only.
    pub fn listdir_page(
        &self,
        path: &str,
        offset: u64,
        count: u64,
        sort: (&str, bool),
    ) -> Result<(Vec<Entry>, u64)> {
        let norm_path = norm(path)?;
        let paged = if crate::inside::is_inside(&norm_path) {
            None
        } else {
            let _g = self.lock();
            self.t.listdir_page(&norm_path, offset, count, sort)
        };
        match paged {
            Some(r) => r,
            None if offset == 0 => self.listdir(path).map(|es| {
                let n = es.len() as u64;
                (es, n)
            }),
            None => Ok((vec![], 0)),
        }
    }

    /// See `Transport::shell`.
    pub fn shell(&self, dir: &str) -> Option<Result<std::process::Command>> {
        match norm(dir) {
            Ok(dir) if crate::inside::is_inside(&dir) => None,
            Ok(dir) => self.t.shell(&dir).map(Ok),
            Err(e) => Some(Err(e)),
        }
    }

    pub fn stat(&self, path: &str) -> Result<Option<Entry>> {
        let path = norm(path)?;
        if let Some((archive, inner)) = crate::inside::split(&path) {
            return crate::inside::stat(self, archive, inner);
        }
        let _g = self.read_lock();
        self.t.stat(&path)
    }

    pub fn read(&self, path: &str) -> Result<(Vec<u8>, String)> {
        let path = norm(path)?;
        if let Some((archive, inner)) = crate::inside::split(&path) {
            return crate::inside::read(self, archive, inner);
        }
        let _g = self.read_lock();
        self.t.read(&path)
    }

    /// The picture made small where it is (see `Transport::thumbnail`); None inside an archive.
    pub fn thumbnail(&self, path: &str, side: u32) -> Option<SmallPicture> {
        let path = norm(path).ok()?;
        if crate::inside::split(&path).is_some() {
            return None;
        }
        self.t.thumbnail(&path, side)
    }

    /// Pictures hashed where they are (see `Transport::picture_hashes`); none inside an archive.
    pub fn picture_hashes(
        &self,
        paths: &[String],
        model: Option<fs_protocol::pictures::Model>,
        got: &mut dyn FnMut(PictureHash) -> bool,
    ) -> bool {
        if paths.iter().any(|p| crate::inside::split(p).is_some()) {
            return false;
        }
        self.t.picture_hashes(paths, model, got)
    }

    /// Whether it can download files from web addresses itself (`Transport::web_downloads`).
    pub fn web_downloads(&self) -> bool {
        self.t.web_downloads()
    }

    /// See `Transport::download_from_web`; not into an archive.
    pub fn download_from_web(&self, ask: &web::Ask) -> Result<web::Download> {
        let folder = norm(&ask.folder)?;
        if crate::inside::is_inside(&folder) {
            return err("A download can't go into an archive. Open a folder for it.");
        }
        self.t.download_from_web(&web::Ask {
            folder,
            ..ask.clone()
        })
    }

    /// See `Transport::watch_web_downloads`.
    pub fn watch_web_downloads(
        &self,
        got: &mut dyn FnMut(Option<web::Download>) -> bool,
    ) -> Result<()> {
        self.t.watch_web_downloads(got)
    }

    /// See `Transport::cancel_web_download`.
    pub fn cancel_web_download(&self, id: &str) -> Result<()> {
        self.t.cancel_web_download(id)
    }

    /// Part of a file (see `Transport::read_range`). Doesn't wait for the device's other work: a
    /// read can't break a write's check-then-write, and media playback shouldn't stall behind a
    /// long copy. (MTP still takes turns inside libmtp.)
    pub fn read_range(&self, path: &str, start: u64, len: u64) -> Result<Vec<u8>> {
        let path = norm(path)?;
        if let Some((archive, inner)) = crate::inside::split(&path) {
            return crate::inside::read_range(self, archive, inner, start, len);
        }
        self.t.read_range(&path, start, len)
    }

    /// Copies a file into `to` on this computer (see `Transport::read_to`). Returns its version.
    pub fn read_to(
        &self,
        path: &str,
        to: &Path,
        read: &mut dyn FnMut(u64),
        stop: &AtomicBool,
    ) -> Result<String> {
        let path = norm(path)?;
        if let Some((archive, inner)) = crate::inside::split(&path) {
            let got = crate::inside::read_to(self, archive, inner, to, read, stop);
            if got.is_err() {
                let _ = std::fs::remove_file(to);
            }
            return got;
        }
        let _g = self.read_lock();
        let got = self.t.read_to(&path, to, read, stop);
        if got.is_err() {
            let _ = std::fs::remove_file(to);
        }
        got
    }

    /// As `read_to`, into `out` (see `Transport::read_into`); not for a file inside an archive.
    pub fn read_into(
        &self,
        path: &str,
        out: &mut dyn std::io::Write,
        read: &mut dyn FnMut(u64),
        stop: &AtomicBool,
    ) -> Result<String> {
        let path = norm(path)?;
        if crate::inside::is_inside(&path) {
            return err("A file inside an archive is copied through this computer.");
        }
        let _g = self.read_lock();
        self.t.read_into(&path, out, read, stop)
    }

    /// How another device could fetch this one's files itself (`Transport::reach`).
    pub fn reach(&self) -> Option<Reach> {
        self.t.reach()
    }

    /// Whether this device can fetch files from `from` itself (`Transport::fetches`).
    pub fn fetches(&self, from: &Reach) -> bool {
        self.t.fetches(from)
    }

    /// As `write`, with the file at `from_path` where `from` reaches, fetched by this device
    /// itself. `Ok(None)` when it can't after all, and nothing was written.
    pub fn write_fetched(
        &self,
        path: &str,
        from: &Reach,
        from_path: &str,
        size: u64,
        base_version: Option<&str>,
        create: bool,
    ) -> Result<Option<WriteResult>> {
        if crate::inside::is_inside(&norm(path)?) {
            return Ok(None);
        }
        let from_path = norm(from_path)?;
        let declined = std::cell::Cell::new(false);
        let r = self.write_with(path, base_version, create, |t, p, exists| {
            match t.fetch(p, from, &from_path, size, exists)? {
                Some(v) => Ok(v),
                None => {
                    declined.set(true);
                    err("The device can't fetch the file itself.")
                }
            }
        });
        if declined.get() {
            return Ok(None);
        }
        r.map(Some)
    }

    /// Whether files read from or written to this device can stream (`Transport::streams`).
    pub fn streams(&self) -> bool {
        self.t.streams()
    }

    /// Writes a file. With `base_version`, refuses if the device copy changed since it was read.
    /// With `create`, refuses if the file already exists.
    pub fn write(
        &self,
        path: &str,
        data: &[u8],
        base_version: Option<&str>,
        create: bool,
    ) -> Result<WriteResult> {
        if let Some((archive, inner)) = crate::inside::split(&norm(path)?) {
            let size = data.len() as u64;
            let data = &mut std::io::Cursor::new(data);
            return crate::inside::put(self, archive, inner, data, size, base_version, create);
        }
        self.write_with(path, base_version, create, |t, p, exists| {
            t.replace(p, data, exists)
        })
    }

    /// As `write`, with the new contents in file `from` on this computer, which isn't read into
    /// memory where the transport can help it.
    pub fn write_from(
        &self,
        path: &str,
        from: &Path,
        base_version: Option<&str>,
        create: bool,
    ) -> Result<WriteResult> {
        if let Some((archive, inner)) = crate::inside::split(&norm(path)?) {
            let bad = |e: std::io::Error| DevError::Msg(format!("{}: {e}", from.display()));
            let mut file = std::fs::File::open(from).map_err(bad)?;
            let size = file.metadata().map_err(bad)?.len();
            let data = &mut file;
            return crate::inside::put(self, archive, inner, data, size, base_version, create);
        }
        self.write_with(path, base_version, create, |t, p, exists| {
            t.replace_from(p, from, exists)
        })
    }

    /// As `write` of a new file, for a small copy whose original stays (`Transport::put_new`).
    /// What can't be written that way goes the usual way, which says what's wrong.
    pub(crate) fn write_copy(&self, path: &str, data: &[u8]) -> Result<WriteResult> {
        let at = norm(path)?;
        if self.t.writes_together() && !crate::inside::is_inside(&at) {
            let _shared = self.op.read().unwrap_or_else(|e| e.into_inner());
            if let Ok(version) = self.t.put_new(&at, data) {
                crate::inside::written(&at);
                return Ok(WriteResult {
                    version,
                    backup: None,
                });
            }
        }
        self.write(path, data, None, true)
    }

    /// A new file at `path`, not in an archive: `from`, just made on this computer for it, which
    /// may be moved there rather than copied.
    pub fn write_made(&self, path: &str, from: &Path) -> Result<WriteResult> {
        self.write_with(path, None, true, |t, p, exists| {
            t.replace_made(p, from, exists)
        })
    }

    /// As `write_from`, with file `from` itself, which another takes the place of
    /// (`Transport::replace_whole`): a copy, or a backup put back.
    pub fn write_whole(
        &self,
        path: &str,
        from: &Path,
        base_version: Option<&str>,
        create: bool,
        through: bool,
    ) -> Result<WriteResult> {
        if crate::inside::is_inside(&norm(path)?) {
            return self.write_from(path, from, base_version, create);
        }
        self.write_with(path, base_version, create, |t, p, exists| {
            t.replace_whole(p, from, exists, through)
        })
    }

    /// As `write`, with the `size` bytes `from` gives (see `Transport::replace_reader`).
    pub fn write_reader(
        &self,
        path: &str,
        from: &mut dyn std::io::Read,
        size: u64,
        base_version: Option<&str>,
        create: bool,
    ) -> Result<WriteResult> {
        if let Some((archive, inner)) = crate::inside::split(&norm(path)?) {
            return crate::inside::put(self, archive, inner, from, size, base_version, create);
        }
        self.write_with(path, base_version, create, |t, p, exists| {
            t.replace_reader(p, from, size, exists)
        })
    }

    fn write_with(
        &self,
        path: &str,
        base_version: Option<&str>,
        create: bool,
        put: impl FnOnce(&dyn Transport, &str, bool) -> Result<String>,
    ) -> Result<WriteResult> {
        let path = norm(path)?;
        if crate::inside::is_inside(&path) {
            return err(crate::inside::READ_ONLY);
        }
        // A new file shares the lock: the transport refuses if another gets there first. One that
        // replaces a file takes it alone, so nothing changes between its check, backup and write.
        let mut shared = None;
        let mut alone = None;
        if self.t.writes_together() {
            shared = Some(self.op.read().unwrap_or_else(|e| e.into_inner()));
        } else {
            alone = Some(self.lock());
        }
        let mut st = self.t.stat(&path)?;
        if shared.is_some() && st.is_some() {
            drop(shared.take());
            alone = Some(self.lock());
            st = self.t.stat(&path)?;
        }
        let _held = (shared, alone);
        if st.as_ref().is_some_and(|e| e.dir) {
            return err(format!("{} is a folder.", self.shown(&path)));
        }
        let current = if st.is_some() {
            self.t.version(&path)?
        } else {
            None
        };
        if create && current.is_some() {
            return Err(DevError::Conflict(format!(
                "{} already exists on the device.",
                self.shown(&path)
            )));
        }
        if let Some(base) = base_version
            && current.as_deref() != Some(base)
        {
            return Err(DevError::Conflict(format!(
                "{} changed on the device since it was opened. Not overwritten.",
                self.shown(&path)
            )));
        }
        let parent = dirname(&path);
        if !self.t.stat(&parent)?.is_some_and(|e| e.dir) {
            return err(format!("Folder doesn't exist: {}", self.shown(&parent)));
        }
        let backup = if current.is_some() {
            Some(self.backup(&path, "replaced")?)
        } else {
            None
        };
        let version = put(self.t.as_ref(), &path, current.is_some())?;
        crate::inside::written(&path);
        Ok(WriteResult {
            version,
            backup: backup.map(|p| p.display().to_string()),
        })
    }

    /// Deletes a file (backed up first) or an empty folder. Returns the backup path.
    pub fn remove(&self, path: &str) -> Result<Option<String>> {
        let path = norm(path)?;
        if let Some((archive, inner)) = crate::inside::split(&path) {
            return crate::inside::remove(self, archive, inner);
        }
        let _g = self.lock();
        let Some(st) = self.t.stat(&path)? else {
            return err(format!("No such file or folder: {}", self.shown(&path)));
        };
        if st.dir {
            if !self.t.listdir(&path)?.is_empty() {
                return err(format!(
                    "{} isn't empty. Only empty folders can be removed.",
                    self.shown(&path)
                ));
            }
            self.t.delete(&path, true)?;
            return Ok(None);
        }
        let backup = self.backup(&path, "deleted")?;
        self.t.delete(&path, false)?;
        Ok(Some(backup.display().to_string()))
    }

    /// Deletes file `path`, the original of a move on this device, once the move has copied it
    /// to `copy` and read the copy back the same: no backup, as the file is still there, at
    /// `copy`. A move between devices deletes with `remove` instead, so the original's backup is
    /// on the computer whatever happens to the other device. Refuses a folder, and a copy that
    /// isn't there at the same size, so a slip in the caller can't lose a file.
    pub fn remove_moved(&self, path: &str, copy: &str) -> Result<()> {
        let (path, copy) = (norm(path)?, norm(copy)?);
        if crate::inside::is_inside(&path) || crate::inside::is_inside(&copy) {
            return err(crate::inside::NOT_MOVED);
        }
        if path == copy {
            return err(format!("{} is its own copy.", self.shown(&path)));
        }
        let _g = self.lock();
        // One file by two paths, through a link to it or to a folder above.
        if self.t.kind() == "pc" {
            let real = |p: &str| std::fs::canonicalize(crate::platform::native(p));
            if let (Ok(a), Ok(b)) = (real(&path), real(&copy))
                && a == b
            {
                return err(format!("{} is its own copy.", self.shown(&path)));
            }
        }
        let Some(st) = self.t.stat(&path)? else {
            return err(format!("No such file: {}", self.shown(&path)));
        };
        if st.dir {
            return err(format!("{} is a folder.", self.shown(&path)));
        }
        match self.t.stat(&copy)? {
            Some(c) if !c.dir && c.size == st.size => self.t.delete(&path, false),
            _ => err(format!(
                "The copy of {} isn't there whole, so the original stays.",
                basename(&path)
            )),
        }
    }

    /// Moves a file or folder to `to` in one step where the transport can (on one of the
    /// computer's disks). Nothing is copied or removed, so there's nothing to back up. Refuses
    /// when `to` is taken. Ok(false): it can't be done that way here, and nothing changed.
    pub fn move_to(&self, from: &str, to: &str) -> Result<bool> {
        let (from, to) = (norm(from)?, norm(to)?);
        if crate::inside::is_inside(&from) || crate::inside::is_inside(&to) {
            return err(crate::inside::NOT_MOVED);
        }
        if to == from || to.starts_with(&format!("{from}/")) {
            return err("A folder can't go inside itself.");
        }
        let _g = self.lock();
        if self.t.stat(&from)?.is_none() {
            return err(format!("No such file or folder: {}", self.shown(&from)));
        }
        if self.t.stat(&to)?.is_some() {
            return Err(DevError::Conflict(format!(
                "{} already exists there.",
                basename(&to)
            )));
        }
        let parent = dirname(&to);
        if !self.t.stat(&parent)?.is_some_and(|e| e.dir) {
            return err(format!("Folder doesn't exist: {}", self.shown(&parent)));
        }
        let moved = self.t.move_to(&from, &to)?;
        if moved {
            self.t.refresh();
        }
        Ok(moved)
    }

    /// Moves a file or folder to the Trash; see `Transport::to_trash`. Ok(false): there's no Trash
    /// for it, and nothing changed.
    pub fn trash(&self, path: &str) -> Result<bool> {
        let path = norm(path)?;
        if crate::inside::is_inside(&path) {
            return err(crate::inside::NOT_MOVED);
        }
        let _g = self.lock();
        if self.t.stat(&path)?.is_none() {
            return err(format!("No such file or folder: {}", self.shown(&path)));
        }
        self.t.to_trash(&path)
    }

    /// Gives one of the computer's files or folders these tags and no others (`files::tags`). What's
    /// in it isn't touched, so there's no backup: undo knows the tags it had.
    pub fn set_tags(&self, path: &str, tags: &[crate::files::tags::Tag]) -> Result<()> {
        let path = norm(path)?;
        if self.t.kind() != "pc" || crate::inside::is_inside(&path) {
            return err("Only this computer's own files have tags.");
        }
        let _g = self.lock();
        if self.t.stat(&path)?.is_none() {
            return err(format!("No such file or folder: {}", self.shown(&path)));
        }
        let name = basename(&path);
        crate::files::tags::write(&path, tags).or_else(|e| match e.kind() {
            std::io::ErrorKind::PermissionDenied => {
                err(format!("{name} can't be changed, so it can't be tagged."))
            }
            _ => err(format!("{name} couldn't be tagged: {e}")),
        })
    }

    /// Deletes a file or a folder with everything in it, with no backup: on the computer, or on a
    /// phone (never a whole storage). The one delete that keeps nothing, so it's only ever what the
    /// user asked for by name and confirmed.
    pub fn remove_forever(&self, path: &str) -> Result<()> {
        let path = norm(path)?;
        if crate::inside::is_inside(&path) {
            return err(crate::inside::NOT_MOVED);
        }
        let phone = is_phone(self.t.kind());
        // A phone's storages are its top folders.
        if phone && dirname(&path) == "/" {
            return err("A phone's whole storage can't be deleted.");
        }
        let _g = self.lock();
        let Some(st) = self.t.stat(&path)? else {
            return err(format!("No such file or folder: {}", self.shown(&path)));
        };
        if self.t.delete_forever(&path)? {
            return Ok(());
        }
        if !phone {
            return err(
                "A server's files can't be deleted permanently. Delete keeps a backup of them instead.",
            );
        }
        self.delete_tree(&path, st.dir)
    }

    /// Deletes `path` and, for a folder, everything in it first, deepest first.
    fn delete_tree(&self, path: &str, dir: bool) -> Result<()> {
        if dir {
            for e in self.t.listdir(path)? {
                self.delete_tree(&e.path, e.dir)?;
            }
        }
        self.t.delete(path, dir)
    }

    pub fn mkdir(&self, path: &str) -> Result<()> {
        let path = norm(path)?;
        if let Some((archive, inner)) = crate::inside::split(&path) {
            return crate::inside::mkdir(self, archive, inner);
        }
        let _g = self.lock();
        if self.t.stat(&path)?.is_some() {
            return err(format!("{} already exists.", self.shown(&path)));
        }
        let parent = dirname(&path);
        if !self.t.stat(&parent)?.is_some_and(|e| e.dir) {
            return err(format!("Folder doesn't exist: {}", self.shown(&parent)));
        }
        self.t.make_dir(&path)
    }

    /// Renames a file or folder in place. Refuses if the new name is taken. Returns the new path.
    pub fn rename(&self, path: &str, new_name: &str) -> Result<String> {
        let path = norm(path)?;
        let new_name = new_name.trim();
        if new_name.is_empty() || new_name.contains('/') || new_name == "." || new_name == ".." {
            return err("Enter a name without /.");
        }
        if let Some((archive, inner)) = crate::inside::split(&path) {
            return crate::inside::rename(self, archive, inner, new_name);
        }
        let target = join(&dirname(&path), new_name);
        let _g = self.lock();
        if self.t.stat(&path)?.is_none() {
            return err(format!("No such file or folder: {}", self.shown(&path)));
        }
        // A change of case only ("a.txt" to "A.txt") is the same file on the Mac's disk.
        if target.to_lowercase() != path.to_lowercase() && self.t.stat(&target)?.is_some() {
            return Err(DevError::Conflict(format!(
                "{new_name} already exists there."
            )));
        }
        self.t.rename(&path, new_name)?;
        self.t.refresh();
        Ok(target)
    }

    pub fn space(&self) -> Vec<Space> {
        let _g = self.lock();
        self.t.space()
    }

    /// The largest file that fits on folder `dir`'s disk, when that's known to be small.
    pub fn max_file_size(&self, dir: &str) -> Option<u64> {
        self.t.max_file_size(dir)
    }

    /// "pc" for the Mac, otherwise the transport and device name ("adb:Pixel 7"), as the UI names
    /// places.
    pub fn place(&self) -> String {
        match self.t.kind() {
            "pc" => "pc".into(),
            k => format!("{k}:{}", self.t.label()),
        }
    }

    /// Which device this is, to keep things by: "pc", else its kind and serial number (a server's
    /// address), so two phones of one name aren't taken for each other and a renamed one is still
    /// itself. By its name only when it has no number that stays the same (`lasting`). `place` is
    /// what to show.
    pub fn key(&self) -> String {
        match (self.t.kind(), self.ident.as_deref()) {
            ("pc", _) => "pc".into(),
            (k, Some(id)) if lasting(k, id) => format!("{k}:{id}"),
            _ => self.place(),
        }
    }

    /// The current version of a file, or None if there's no file there.
    pub fn version(&self, path: &str) -> Result<Option<String>> {
        let path = norm(path)?;
        if let Some((archive, inner)) = crate::inside::split(&path) {
            return crate::inside::version(self, archive, inner);
        }
        let _g = self.read_lock();
        self.t.version(&path)
    }

    /// Backs up a file on the computer that changes in place (an SQLite database), which can't
    /// go through `write`: `copy` writes the backup to the path it's given. Noted as "replaced",
    /// so the Backups panel can put it back.
    pub fn backup_with(
        &self,
        path: &str,
        copy: impl FnOnce(&Path) -> Result<()>,
    ) -> Result<PathBuf> {
        if self.t.kind() != "pc" {
            return err("Only files on the computer are backed up this way.");
        }
        let path = norm(path)?;
        let _g = self.lock();
        self.backup_by(&path, "replaced", |dest| {
            copy(dest)?;
            crate::platform::keep_attributes(&crate::platform::native(&path), dest)
                .map_err(|e| DevError::Msg(format!("{}: {e}", dest.display())))
        })
    }

    /// Backs up a file in an archive before it's changed there.
    pub(crate) fn backup_inside(&self, path: &str, reason: &str) -> Result<PathBuf> {
        self.backup_by(path, reason, |dest| {
            let stop = AtomicBool::new(false);
            self.read_to(path, dest, &mut |_| {}, &stop).map(drop)
        })
    }

    /// The next write over `path` makes a backup of its own, of the file just as it is, rather
    /// than keep the one made as it began to be saved a moment ago: for undo to put back.
    pub(crate) fn backup_anew(&self, path: &str) {
        let key = (self.place(), self.ident.clone(), path.to_string());
        note_backup(key, false, Path::new(""));
    }

    fn backup(&self, path: &str, reason: &str) -> Result<PathBuf> {
        // Copied straight into the backup, so a big file isn't held in memory.
        self.backup_by(path, reason, |dest| {
            self.t
                .read_to(path, dest, &mut |_| {}, &AtomicBool::new(false))
                .map(drop)
        })
    }

    fn backup_by(
        &self,
        path: &str,
        reason: &str,
        copy: impl FnOnce(&Path) -> Result<()>,
    ) -> Result<PathBuf> {
        let key = (self.place(), self.ident.clone(), path.to_string());
        if reason == "replaced"
            && let Some(kept) = recent_backup(&key)
        {
            return Ok(kept);
        }
        let dir = backup_dir();
        std::fs::create_dir_all(&dir)
            .map_err(|e| DevError::Msg(format!("Can't create {}: {e}", dir.display())))?;
        let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
        let name = basename(path);
        // Copied under a name of its own, then moved to one that's free without replacing: other
        // devices, and other Ferrys, make backups in this folder too. Claiming the name with an
        // empty file first would keep APFS from cloning onto it.
        let part = dir.join(temp_name());
        if let Err(e) = copy(&part) {
            let _ = std::fs::remove_file(&part);
            return Err(e);
        }
        let mut dest = dir.join(format!("{stamp}-{name}"));
        let mut n = 1;
        while let Err(e) = crate::platform::move_no_replace(&part, &dest) {
            if e.kind() != std::io::ErrorKind::AlreadyExists {
                let _ = std::fs::remove_file(&part);
                return Err(DevError::Msg(format!(
                    "Can't write {}: {e}",
                    dest.display()
                )));
            }
            dest = dir.join(format!("{stamp}-{n}-{name}"));
            n += 1;
        }
        // Where it came from, so it can be put back. The backup itself is what matters, so a
        // failure to note it isn't an error.
        let line = BackupNote {
            file: file_name(&dest),
            place: self.place(),
            path: path.to_string(),
            reason: reason.into(),
            ident: self.ident.clone(),
        };
        let _ = line.append(&dir);
        note_backup(key, reason == "replaced", &dest);
        Ok(dest)
    }
}

/// Whether `ident` tells a device of this kind again next time. A phone's serial number does; its
/// place on USB (an MTP device with no serial number: "mtp:1-4") or its address (adb over Wi-Fi:
/// "192.168.1.5:41235") doesn't.
pub fn lasting(kind: &str, ident: &str) -> bool {
    !matches!(kind, "adb" | "mtp" | "iphone") || !ident.contains(':')
}

/// A name nothing else uses, for a file being written before it's moved to its own: this
/// program's id, when it first asked, and a count. A file left by a crash is never in the way.
/// Hidden, and short, so a file whose name is as long as names can be is written too.
pub(crate) fn temp_name() -> String {
    static STARTED: std::sync::OnceLock<u128> = std::sync::OnceLock::new();
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let started = STARTED.get_or_init(|| {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos())
    });
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    format!(".{:x}-{started:x}-{n:x}.ferry-tmp", std::process::id())
}

/// Which file a backup was of: where it is (`Device::place`), which device (`ident`), its path.
type BackupKey = (String, Option<String>, String);

/// The last "replaced" backup of each file, and when it was made: a file saved again within
/// local history's merge window keeps that one (what was there before the saves began) rather
/// than gaining a copy of every save in between, as saving a book every few seconds would.
static RECENT: Mutex<Recent> = Mutex::new(Recent {
    files: std::collections::BTreeMap::new(),
    cleared: None,
});

struct Recent {
    files: std::collections::BTreeMap<BackupKey, (std::time::Instant, PathBuf)>,
    /// When those past the window were last taken out.
    cleared: Option<std::time::Instant>,
}

fn merge_window() -> std::time::Duration {
    let secs = crate::local_history::Limits::default().merge;
    std::time::Duration::from_secs(u64::try_from(secs).unwrap_or(0))
}

fn recent_backup(key: &BackupKey) -> Option<PathBuf> {
    let mut recent = RECENT.lock().unwrap_or_else(|e| e.into_inner());
    let (at, file) = recent.files.get(key)?;
    // Only this one is looked for on the disk: a copy that replaces thousands asks for each.
    if at.elapsed() < merge_window() && file.is_file() {
        return Some(file.clone());
    }
    recent.files.remove(key);
    None
}

/// Remembers `file` as `key`'s backup when it was replaced; any other backup (a delete) ends
/// the window, so a new file by that name is backed up when it's first replaced.
fn note_backup(key: BackupKey, replaced: bool, file: &Path) {
    let mut recent = RECENT.lock().unwrap_or_else(|e| e.into_inner());
    // Once a window, not each time, so it costs little however many there are.
    let window = merge_window();
    if recent.cleared.is_none_or(|t| t.elapsed() >= window) {
        recent.files.retain(|_, (at, _)| at.elapsed() < window);
        recent.cleared = Some(std::time::Instant::now());
    }
    if replaced {
        let made = (std::time::Instant::now(), file.to_path_buf());
        recent.files.insert(key, made);
    } else {
        recent.files.remove(&key);
    }
}

/// Connects over "adb", "mtp" or "auto" (adb when a device is ready for it). `which` picks the
/// device: an adb serial, or an MTP location from `mtp::detect`; None takes the first one.
/// `usb_serial`, when known, is the MTP device's USB serial number: it's found by that wherever it
/// is on USB now.
pub fn connect(transport: &str, which: Option<String>, usb_serial: Option<&str>) -> Result<Device> {
    let serial = which;
    let use_adb = transport == "adb"
        || (transport == "auto"
            && (serial.is_some() || !crate::devices::adb::ready_serials().is_empty()));
    if use_adb {
        return Ok(Device::new(Box::new(crate::devices::adb::Adb::open(
            serial,
        )?)));
    }
    match transport {
        "iphone" => match serial {
            Some(udid) => Ok(Device::new(Box::new(crate::devices::iphone::IPhone::open(
                &udid,
            )?))),
            None => err("Which iPhone?"),
        },
        "mtp" => Ok(Device::new(Box::new(crate::devices::mtp::Mtp::open(
            serial.as_deref(),
            usb_serial,
        )?))),
        "auto" => crate::devices::mtp::Mtp::open(None, None)
            .map(|d| Device::new(Box::new(d)))
            .map_err(|e| {
                DevError::Msg(format!(
                    "No device found. For adb: turn on USB debugging. For MTP: {e}"
                ))
            }),
        other => err(format!("Unknown transport {other:?}.")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_device_is_kept_by_its_serial_not_its_name() {
        assert!(lasting("adb", "R3CR406TEMA"));
        assert!(lasting("iphone", "00008110-001A2B3C4D5E801E"));
        assert!(lasting("sftp", "sftp:me@host"));
        assert!(!lasting("adb", "192.168.1.5:41235"));
        assert!(!lasting("mtp", "mtp:1-4"));
        // The computer is the computer.
        let pc = Device::new(Box::new(crate::local::Local)).with_ident(Some("X".into()));
        assert_eq!(pc.key(), "pc");
    }

    #[test]
    fn names_sort_with_numbers_by_value() {
        let mut names = vec!["10", "2", "File 10", "file 9", "1", "a02", "A1", "b"];
        names.sort_by(|a, b| name_order(a, b));
        assert_eq!(
            names,
            ["1", "2", "10", "A1", "a02", "b", "file 9", "File 10"]
        );
        assert_eq!(name_order("a", "A"), "a".cmp("A"));
    }

    /// On one core or on all, a folder sorts as comparing its names two at a time does, and items
    /// of the same name (an archive can have them) stay in the order they came in.
    #[test]
    fn a_folder_sorts_the_same_however_big_it_is() {
        for n in [0, 1, 2, 500, SORT_TOGETHER + 500] {
            let es: Vec<Entry> = (0..n)
                .map(|i| {
                    let k = i * 7919 % n;
                    Entry {
                        name: format!("{}{}.txt", ["a", "A", "Ü", "ü 0"][k % 4], k / 8),
                        dir: k % 11 < 2,
                        size: i as u64,
                        ..Entry::default()
                    }
                })
                .collect();
            let mut want = es.clone();
            want.sort_by(|a, b| b.dir.cmp(&a.dir).then_with(|| name_order(&a.name, &b.name)));
            let mut got = es;
            sort_listing(&mut got);
            assert!(got == want, "{n} items");
        }
    }

    #[test]
    fn normalises_paths() {
        assert_eq!(norm("/").unwrap(), "/");
        assert_eq!(norm("/a/./b/../c/").unwrap(), "/a/c");
        assert_eq!(norm("/..").unwrap(), "/");
        assert!(norm("a/b").is_err());
        assert_eq!(dirname("/a/b"), "/a");
        assert_eq!(dirname("/a"), "/");
        assert_eq!(basename("/a/b.txt"), "b.txt");
        assert_eq!(join("/", "x"), "/x");
        assert_eq!(join("/a", "x"), "/a/x");
    }

    /// The computer's files as a phone's or a server's would be: no one-step delete.
    struct Like(&'static str);

    impl Transport for Like {
        fn kind(&self) -> &'static str {
            self.0
        }
        fn label(&self) -> String {
            self.0.into()
        }
        fn default_dir(&self) -> String {
            "/".into()
        }
        fn quick_dirs(&self) -> Vec<(String, String)> {
            vec![]
        }
        fn listdir(&self, path: &str) -> Result<Vec<Entry>> {
            crate::local::Local.listdir(path)
        }
        fn stat(&self, path: &str) -> Result<Option<Entry>> {
            crate::local::Local.stat(path)
        }
        fn read(&self, path: &str) -> Result<(Vec<u8>, String)> {
            crate::local::Local.read(path)
        }
        fn read_range(&self, path: &str, start: u64, len: u64) -> Result<Vec<u8>> {
            crate::local::Local.read_range(path, start, len)
        }
        fn version(&self, path: &str) -> Result<Option<String>> {
            crate::local::Local.version(path)
        }
        fn replace(&self, path: &str, data: &[u8], exists: bool) -> Result<String> {
            crate::local::Local.replace(path, data, exists)
        }
        fn delete(&self, path: &str, is_dir: bool) -> Result<()> {
            crate::local::Local.delete(path, is_dir)
        }
        fn make_dir(&self, path: &str) -> Result<()> {
            crate::local::Local.make_dir(path)
        }
        fn rename(&self, path: &str, new_name: &str) -> Result<()> {
            crate::local::Local.rename(path, new_name)
        }
    }

    #[test]
    fn a_phones_files_are_deleted_permanently_one_by_one_and_a_servers_never() {
        let root = std::env::temp_dir().join(format!("ferry-forever-{}", std::process::id()));
        std::fs::create_dir_all(root.join("a/b/c")).unwrap();
        std::fs::write(root.join("a/one.txt"), "1").unwrap();
        std::fs::write(root.join("a/b/c/two.txt"), "2").unwrap();
        std::fs::write(root.join("kept.txt"), "k").unwrap();
        let dir = crate::platform::app_path(&root);
        let a = join(&dir, "a");

        let server = Device::new(Box::new(Like("sftp")));
        assert!(server.remove_forever(&a).is_err());
        assert!(root.join("a/one.txt").exists());

        let phone = Device::new(Box::new(Like("mtp")));
        // Refused before anything is looked at, so a missing name shows it safely.
        let e = phone.remove_forever("/ferry-no-such-storage").unwrap_err();
        assert!(e.to_string().contains("storage"), "{e}");
        phone.remove_forever(&a).unwrap();
        assert!(!root.join("a").exists());
        assert!(root.join("kept.txt").exists());
        assert!(phone.remove_forever(&a).is_err(), "already gone");

        std::fs::remove_dir_all(&root).unwrap();
    }
}
