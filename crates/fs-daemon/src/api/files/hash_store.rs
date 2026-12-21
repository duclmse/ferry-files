//! The picture hashes fsd made for clients (gRPC `PictureHashes`), kept on disk in
//! `data_dir/picture_hashes.sqlite` so a second client, or one whose cache was cleared, doesn't
//! make fsd decode every photo again. Nothing of it is held in memory but SQLite's small page
//! cache: a row is read when its picture is asked for, and used only while the file's size,
//! modified time (to the nanosecond) and the hash's version are the same. `api.keep_picture_hashes`
//! turns it off.
//!
//! With them, the AI model's vectors of the pictures (`vectors`, one row a model), which live
//! as long as their picture's hash row: a vector is of the version of the file its hash is.
//!
//! It's a cache: when it can't be opened or written, pictures are hashed as if it weren't there,
//! and a file SQLite can't read is started again.

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use fs_protocol::ipc_protocol::Notice;
use fs_protocol::pictures::Hashed;
use rusqlite::{params, Connection, OptionalExtension};
use tokio::sync::RwLock;
use tokio_util::sync::CancellationToken;

use crate::config::Config;

pub const FILE: &str = "picture_hashes.sqlite";

/// The table's layout: an older one is dropped (it's a cache) rather than migrated.
const LAYOUT: i64 = 2;
/// How often every row is looked at, for files gone where no change was seen (outside the watch
/// paths, or while fsd was stopped).
const TIDY_EVERY: Duration = Duration::from_secs(7 * 24 * 3600);
/// Rows looked at per transaction while tidying, so a request waits for one block at most.
const TIDY_BLOCK: usize = 500;
/// How long the folders of applied changes are gathered before their rows are looked at: a
/// rename's two halves can come in two batches, and a copy of many photos in many.
const FOLLOW_AFTER: Duration = Duration::from_secs(30);
/// A file modified this recently may change again within its modified time's resolution (two
/// seconds on FAT), unseen: its hash isn't kept.
const SETTLED: Duration = Duration::from_secs(2);

pub struct HashStore {
    db: Mutex<Connection>,
    path: PathBuf,
    tidying: AtomicBool,
}

/// The store of each data folder, opened once (tests run several daemons in one process).
fn opened() -> &'static Mutex<HashMap<PathBuf, Arc<HashStore>>> {
    static OPENED: OnceLock<Mutex<HashMap<PathBuf, Arc<HashStore>>>> = OnceLock::new();
    OPENED.get_or_init(Default::default)
}

/// The store in `data_dir`, None when it can't be opened (said in the log). Blocking.
pub fn at(data_dir: &Path) -> Option<Arc<HashStore>> {
    let mut all = opened().lock().ok()?;
    if let Some(s) = all.get(data_dir) {
        return Some(s.clone());
    }
    let path = data_dir.join(FILE);
    let db = match open(&path) {
        Ok(db) => db,
        Err(e) => {
            tracing::warn!(
                "picture hashes: {} can't be opened ({e}): starting it again",
                path.display()
            );
            remove(&path);
            match open(&path) {
                Ok(db) => db,
                Err(e) => {
                    tracing::warn!("picture hashes aren't kept: {e}");
                    return None;
                }
            }
        }
    };
    let store = Arc::new(HashStore {
        db: Mutex::new(db),
        path,
        tidying: false.into(),
    });
    all.insert(data_dir.to_path_buf(), store.clone());
    Some(store)
}

/// The store in `data_dir` when one was made there, without making one. Blocking.
fn existing(data_dir: &Path) -> Option<Arc<HashStore>> {
    if let Some(s) = opened().lock().ok()?.get(data_dir) {
        return Some(s.clone());
    }
    data_dir.join(FILE).exists().then(|| at(data_dir)).flatten()
}

fn remove(path: &Path) {
    for end in ["", "-wal", "-shm"] {
        let mut p = path.as_os_str().to_owned();
        p.push(end);
        let _ = std::fs::remove_file(p);
    }
}

fn open(path: &Path) -> rusqlite::Result<Connection> {
    let db = Connection::open(path)?;
    db.busy_timeout(Duration::from_secs(5))?;
    // A small page cache whatever the number of rows: what keeps this off fsd's memory.
    db.execute_batch(
        "PRAGMA journal_mode = WAL;
         PRAGMA synchronous = NORMAL;
         PRAGMA cache_size = -2000;
         CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value INTEGER NOT NULL);",
    )?;
    let layout: i64 = db.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if layout != LAYOUT {
        db.execute_batch(&format!(
            "DROP TABLE IF EXISTS hashes;
             DROP TABLE IF EXISTS vectors;
             CREATE TABLE hashes (
                 path TEXT PRIMARY KEY,
                 ino INTEGER NOT NULL,
                 size INTEGER NOT NULL,
                 mtime INTEGER NOT NULL,
                 how TEXT NOT NULL,
                 width INTEGER NOT NULL,
                 height INTEGER NOT NULL,
                 phash INTEGER NOT NULL,
                 d0 INTEGER NOT NULL, d1 INTEGER NOT NULL, d2 INTEGER NOT NULL, d3 INTEGER NOT NULL
             ) WITHOUT ROWID;
             CREATE INDEX by_ino ON hashes (ino) WHERE ino != 0;
             PRAGMA user_version = {LAYOUT};"
        ))?;
    }
    // Added to layout 2 without changing it, which would drop every hash kept.
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS vectors (
             path TEXT NOT NULL,
             how TEXT NOT NULL,
             v BLOB NOT NULL,
             UNIQUE (path, how)
         );",
    )?;
    // Reading a row proves the file is a database, which opening alone doesn't.
    db.query_row("SELECT count(*) FROM hashes", [], |_| Ok(()))?;
    Ok(db)
}

/// What identifies a version of a file: its size and modified time, in nanoseconds since 1970,
/// and, to follow it through a rename, its inode (0 where there is none: Windows).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Stamp {
    pub size: u64,
    pub mtime: i64,
    pub ino: u64,
}

impl Stamp {
    pub fn of(m: &std::fs::Metadata) -> Stamp {
        let mtime = m.modified().ok().map_or(0, nanos);
        #[cfg(unix)]
        let ino = std::os::unix::fs::MetadataExt::ino(m);
        #[cfg(not(unix))]
        let ino = 0;
        Stamp {
            size: m.len(),
            mtime,
            ino,
        }
    }
}

fn nanos(t: SystemTime) -> i64 {
    t.duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_nanos()).unwrap_or(i64::MAX))
}

/// The time to note before a file's stamp is taken, for `put`.
pub fn now() -> i64 {
    nanos(SystemTime::now())
}

/// A row's hash, from `width, height, phash, d0..d3` at `at`.
fn hashed_at(r: &rusqlite::Row, at: usize) -> rusqlite::Result<Hashed> {
    let word = |i: usize| r.get::<_, i64>(at + i).map(|w| w as u64);
    Ok(Hashed {
        width: r.get(at)?,
        height: r.get(at + 1)?,
        phash: word(2)?,
        detail: [word(3)?, word(4)?, word(5)?, word(6)?],
    })
}

impl HashStore {
    /// The hash kept for `path`, if it was made from this version of the file by this hash: under
    /// its path, or under the path it had before a rename (the same inode, size and modified
    /// time), which it then takes.
    pub fn get(&self, path: &Path, stamp: Stamp, how: &str) -> Option<Hashed> {
        let key = path.to_str()?;
        let db = self.db.lock().ok()?;
        let found = db
            .query_row(
                "SELECT width, height, phash, d0, d1, d2, d3 FROM hashes
                 WHERE path = ?1 AND size = ?2 AND mtime = ?3 AND how = ?4",
                params![key, stamp.size as i64, stamp.mtime, how],
                |r| hashed_at(r, 0),
            )
            .optional();
        match found {
            Ok(Some(h)) => return Some(h),
            Ok(None) => {}
            Err(e) => {
                tracing::debug!("picture hashes: reading {key}: {e}");
                return None;
            }
        }
        if stamp.ino == 0 {
            return None;
        }
        let (was, h) = db
            .query_row(
                "SELECT path, width, height, phash, d0, d1, d2, d3 FROM hashes
                 WHERE ino = ?1 AND size = ?2 AND mtime = ?3 AND how = ?4 LIMIT 1",
                params![stamp.ino as i64, stamp.size as i64, stamp.mtime, how],
                |r| Ok((r.get::<_, String>(0)?, hashed_at(r, 1)?)),
            )
            .optional()
            .ok()
            .flatten()?;
        drop(db);
        self.keep(key, stamp, how, &h);
        if let Ok(db) = self.db.lock() {
            let _ = db.execute(
                "INSERT OR REPLACE INTO vectors (path, how, v)
                 SELECT ?1, how, v FROM vectors WHERE path = ?2",
                [key, was.as_str()],
            );
        }
        // A hard link keeps both paths; a renamed file's old one is gone.
        if std::fs::symlink_metadata(&was).is_err() {
            self.forget(&[was.as_str()]);
        }
        Some(h)
    }

    /// Keeps `h`, made from this version of `path`, over any older one. `seen` is `now()` from
    /// before the stamp was taken: a file modified shortly before it might have changed again
    /// unseen, and isn't kept.
    pub fn put(&self, path: &Path, stamp: Stamp, seen: i64, how: &str, h: &Hashed) {
        if stamp.mtime > seen.saturating_sub(SETTLED.as_nanos() as i64) {
            return;
        }
        // A path that isn't text can't be a key: its picture is hashed each time.
        if let Some(key) = path.to_str() {
            self.keep(key, stamp, how, h);
        }
    }

    fn keep(&self, key: &str, stamp: Stamp, how: &str, h: &Hashed) {
        let Ok(db) = self.db.lock() else { return };
        let d = h.detail.map(|w| w as i64);
        // Another version's hash: its vectors were of the old one.
        let _ = db.execute("DELETE FROM vectors WHERE path = ?1", [key]);
        if let Err(e) = db.execute(
            "INSERT OR REPLACE INTO hashes VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            params![
                key,
                stamp.ino as i64,
                stamp.size as i64,
                stamp.mtime,
                how,
                h.width,
                h.height,
                h.phash as i64,
                d[0],
                d[1],
                d[2],
                d[3]
            ],
        ) {
            tracing::debug!("picture hashes: keeping {key}: {e}");
        }
    }

    fn forget(&self, paths: &[&str]) -> usize {
        let Ok(mut db) = self.db.lock() else { return 0 };
        let done = db.transaction().and_then(|t| {
            for p in paths {
                t.execute("DELETE FROM hashes WHERE path = ?1", [p])?;
                t.execute("DELETE FROM vectors WHERE path = ?1", [p])?;
            }
            t.commit()
        });
        match done {
            Ok(()) => paths.len(),
            Err(e) => {
                tracing::debug!("picture hashes: removing rows: {e}");
                0
            }
        }
    }

    /// The AI model's vector kept for `path` (packed), made by `how` from the version of the
    /// file whose hash is kept: this one when `stamp` is the hash's.
    pub fn get_vector(&self, path: &Path, stamp: Stamp, how: &str) -> Option<Vec<u8>> {
        let key = path.to_str()?;
        let db = self.db.lock().ok()?;
        db.query_row(
            "SELECT v.v FROM vectors v JOIN hashes h ON h.path = v.path
             WHERE v.path = ?1 AND v.how = ?2 AND h.size = ?3 AND h.mtime = ?4",
            params![key, how, stamp.size as i64, stamp.mtime],
            |r| r.get(0),
        )
        .optional()
        .unwrap_or_else(|e| {
            tracing::debug!("picture hashes: reading {key}'s vector: {e}");
            None
        })
    }

    /// Keeps `v`, the vector `how` made of this version of `path`, while its hash is kept: none
    /// is kept without it (a file too recently modified, `put`).
    pub fn put_vector(&self, path: &Path, stamp: Stamp, how: &str, v: &[u8]) {
        let Some(key) = path.to_str() else { return };
        let Ok(db) = self.db.lock() else { return };
        if let Err(e) = db.execute(
            "INSERT OR REPLACE INTO vectors (path, how, v)
             SELECT path, ?2, ?3 FROM hashes WHERE path = ?1 AND size = ?4 AND mtime = ?5",
            params![key, how, v, stamp.size as i64, stamp.mtime],
        ) {
            tracing::debug!("picture hashes: keeping {key}'s vector: {e}");
        }
    }

    /// Up to `TIDY_BLOCK` rows from `after`, below `below` when given: path, inode, size, mtime.
    fn rows(&self, after: &str, below: Option<&str>) -> Vec<(String, Stamp)> {
        let Ok(db) = self.db.lock() else {
            return vec![];
        };
        let got = db
            .prepare_cached(
                "SELECT path, ino, size, mtime FROM hashes
                 WHERE path > ?1 AND (?2 IS NULL OR path < ?2) ORDER BY path LIMIT ?3",
            )
            .and_then(|mut q| {
                q.query_map(params![after, below, TIDY_BLOCK as i64], |r| {
                    let stamp = Stamp {
                        ino: r.get::<_, i64>(1)? as u64,
                        size: r.get::<_, i64>(2)? as u64,
                        mtime: r.get(3)?,
                    };
                    Ok((r.get(0)?, stamp))
                })?
                .collect()
            });
        got.unwrap_or_else(|e| {
            tracing::debug!("picture hashes: reading rows: {e}");
            vec![]
        })
    }

    /// Whether a week has gone by since every row was last looked at.
    pub fn tidy_due(&self) -> bool {
        if self.tidying.load(Ordering::Relaxed) {
            return false;
        }
        let Ok(db) = self.db.lock() else { return false };
        let last: i64 = db
            .query_row("SELECT value FROM meta WHERE key = 'tidied'", [], |r| {
                r.get(0)
            })
            .optional()
            .ok()
            .flatten()
            .unwrap_or(0);
        now() / 1_000_000_000 - last >= TIDY_EVERY.as_secs() as i64
    }

    /// Removes the rows of files that are gone or changed, a block at a time. Blocking, for
    /// `spawn_blocking`. Returns how many were removed.
    pub fn tidy(&self) -> usize {
        if self.tidying.swap(true, Ordering::Relaxed) {
            return 0;
        }
        let mut removed = 0;
        let mut after = String::new();
        loop {
            let block = self.rows(&after, None);
            let Some((last, _)) = block.last() else { break };
            after = last.clone();
            // Looked at without the lock, so requests go on meanwhile.
            let stale: Vec<&str> = block
                .iter()
                .filter(|(p, s)| !is_current(Path::new(p), *s))
                .map(|(p, _)| p.as_str())
                .collect();
            if !stale.is_empty() {
                removed += self.forget(&stale);
            }
            if block.len() < TIDY_BLOCK {
                break;
            }
        }
        if let Ok(db) = self.db.lock() {
            let _ = db.execute(
                "INSERT OR REPLACE INTO meta VALUES ('tidied', ?1)",
                [now() / 1_000_000_000],
            );
        }
        self.tidying.store(false, Ordering::Relaxed);
        if removed > 0 {
            tracing::info!(
                "picture hashes: removed {removed} of files that are gone or changed ({})",
                self.path.display()
            );
        }
        removed
    }

    /// Looks at the rows of the files right in `folders`, where changes were applied: a file
    /// that's gone, whose inode turns up in one of `folders` with the same size and modified time,
    /// was renamed and its row follows it; other rows of files gone or changed are removed.
    /// Blocking. Returns (followed, removed).
    pub fn follow(&self, folders: &BTreeSet<String>) -> (usize, usize) {
        let sep = std::path::MAIN_SEPARATOR;
        let mut stale: Vec<String> = vec![];
        let mut gone: HashMap<u64, (String, Stamp)> = HashMap::new();
        for folder in folders {
            let base = folder.trim_end_matches(sep);
            let start = format!("{base}{sep}");
            // Every path under `start` sorts below this one.
            let below = format!("{base}{}", char::from(sep as u8 + 1));
            let mut after = start.clone();
            loop {
                let block = self.rows(&after, Some(&below));
                let Some((last, _)) = block.last() else { break };
                after = last.clone();
                let full = block.len() == TIDY_BLOCK;
                for (p, s) in block {
                    // Only the folder's own files: its subfolders' changes name those.
                    if p[start.len()..].contains(sep) {
                        continue;
                    }
                    match std::fs::metadata(&p) {
                        Ok(m) if Stamp::of(&m) == s => {}
                        Err(e) if e.kind() == std::io::ErrorKind::NotFound && s.ino != 0 => {
                            gone.insert(s.ino, (p, s));
                        }
                        _ => stale.push(p),
                    }
                }
                if !full {
                    break;
                }
            }
        }
        // Counted on Unix only, where a moved file is found by its inode.
        #[cfg_attr(not(unix), allow(unused_mut))]
        let mut followed = 0;
        if !gone.is_empty() {
            #[cfg(unix)]
            for folder in folders {
                use std::os::unix::fs::DirEntryExt;
                let Ok(list) = std::fs::read_dir(folder) else {
                    continue;
                };
                for e in list.flatten() {
                    let Some((was, s)) = gone.get(&e.ino()) else {
                        continue;
                    };
                    let path = e.path();
                    if !std::fs::metadata(&path).is_ok_and(|m| Stamp::of(&m) == *s) {
                        continue;
                    }
                    let Some(key) = path.to_str() else { continue };
                    let moved = self.db.lock().ok().and_then(|db| {
                        db.execute("DELETE FROM hashes WHERE path = ?1", [key])
                            .ok()?;
                        db.execute("DELETE FROM vectors WHERE path = ?1", [key])
                            .ok()?;
                        db.execute(
                            "UPDATE vectors SET path = ?1 WHERE path = ?2",
                            [key, was.as_str()],
                        )
                        .ok()?;
                        db.execute(
                            "UPDATE hashes SET path = ?1 WHERE path = ?2",
                            [key, was.as_str()],
                        )
                        .ok()
                    });
                    if moved == Some(1) {
                        followed += 1;
                        gone.remove(&e.ino());
                    }
                }
            }
            stale.extend(gone.into_values().map(|(p, _)| p));
        }
        let stale: Vec<&str> = stale.iter().map(String::as_str).collect();
        (followed, self.forget(&stale))
    }
}

/// Whether the file at `path` is still the version `s` names.
fn is_current(path: &Path, s: Stamp) -> bool {
    std::fs::metadata(path).is_ok_and(|m| Stamp::of(&m) == s)
}

/// Whether hashes are kept, `api.keep_picture_hashes`.
pub async fn kept(cfg: &RwLock<Config>) -> Option<PathBuf> {
    let c = cfg.read().await;
    c.api.keep_picture_hashes.then(|| c.data_dir.clone())
}

/// Follows the index's applied changes (`Notice::Applied`) for the store's rows, until `stop`:
/// the folders named are gathered for `FOLLOW_AFTER`, then looked at (`HashStore::follow`).
/// Changes it misses (a lagging subscriber, more folders than a notice names) are left to the
/// weekly tidy.
pub async fn follow(
    mut notices: tokio::sync::broadcast::Receiver<Notice>,
    cfg: Arc<RwLock<Config>>,
    stop: CancellationToken,
) {
    let mut folders = BTreeSet::new();
    let mut due: Option<tokio::time::Instant> = None;
    loop {
        let wait = async {
            match due {
                Some(at) => tokio::time::sleep_until(at).await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            () = stop.cancelled() => return,
            n = crate::indexer::crawler::next_notice(&mut notices) => match n {
                None => return,
                Some(Notice::Applied { folders: named, .. }) => {
                    folders.extend(named);
                    due.get_or_insert_with(|| tokio::time::Instant::now() + FOLLOW_AFTER);
                }
                Some(_) => {}
            },
            () = wait => {
                due = None;
                let these = std::mem::take(&mut folders);
                let Some(data_dir) = kept(&cfg).await else { continue };
                let done = tokio::task::spawn_blocking(move || {
                    existing(&data_dir).map(|s| s.follow(&these))
                })
                .await;
                if let Ok(Some((followed, removed))) = done {
                    if followed + removed > 0 {
                        tracing::debug!("picture hashes: {followed} followed, {removed} removed");
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Hashed {
        Hashed {
            phash: u64::MAX - 5,
            detail: [1, u64::MAX, 3, 1 << 63],
            width: 4000,
            height: 3000,
        }
    }

    /// Long after the stamp, so the file counts as settled.
    const LATER: i64 = i64::MAX;

    fn stamp(size: u64, mtime: i64) -> Stamp {
        Stamp {
            size,
            mtime,
            ino: 0,
        }
    }

    fn file(p: &Path, bytes: &[u8]) -> Stamp {
        std::fs::write(p, bytes).unwrap();
        let old = SystemTime::now() - Duration::from_secs(60);
        std::fs::File::options()
            .write(true)
            .open(p)
            .unwrap()
            .set_modified(old)
            .unwrap();
        Stamp::of(&std::fs::metadata(p).unwrap())
    }

    #[test]
    fn a_hash_is_given_back_only_for_the_same_file_and_version() {
        let dir = tempfile::tempdir().unwrap();
        let store = at(dir.path()).unwrap();
        let p = dir.path().join("a.jpg");
        let s = stamp(10, 7);
        assert!(store.get(&p, s, "phash-3").is_none());
        store.put(&p, s, LATER, "phash-3", &sample());
        let h = store.get(&p, s, "phash-3").unwrap();
        assert_eq!(
            (h.phash, h.detail, h.width, h.height),
            (u64::MAX - 5, [1, u64::MAX, 3, 1 << 63], 4000, 3000)
        );
        assert!(store.get(&p, stamp(11, 7), "phash-3").is_none());
        assert!(store.get(&p, stamp(10, 8), "phash-3").is_none());
        assert!(store.get(&p, s, "phash-4").is_none());
        // A newer version replaces the old.
        let s2 = stamp(12, 9);
        store.put(
            &p,
            s2,
            LATER,
            "phash-3",
            &Hashed {
                phash: 1,
                ..sample()
            },
        );
        assert!(store.get(&p, s, "phash-3").is_none());
        assert_eq!(store.get(&p, s2, "phash-3").unwrap().phash, 1);
        // The same store for the same folder, and its rows on disk.
        assert!(Arc::ptr_eq(&store, &at(dir.path()).unwrap()));
        drop(store);
        let db = open(&dir.path().join(FILE)).unwrap();
        let n: i64 = db
            .query_row("SELECT count(*) FROM hashes", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 1);
    }

    /// Modified within the resolution of its modified time before it was looked at, a file may
    /// have changed again unseen: not kept.
    #[test]
    fn a_file_just_modified_isnt_kept() {
        let dir = tempfile::tempdir().unwrap();
        let store = at(dir.path()).unwrap();
        let p = dir.path().join("a.jpg");
        let seen = now();
        let s = stamp(10, seen - 1_000_000_000);
        store.put(&p, s, seen, "phash-3", &sample());
        assert!(store.get(&p, s, "phash-3").is_none());
        let s = stamp(10, seen - 3_000_000_000);
        store.put(&p, s, seen, "phash-3", &sample());
        assert!(store.get(&p, s, "phash-3").is_some());
    }

    #[test]
    fn a_file_that_isnt_a_database_is_started_again() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join(FILE),
            b"not a database at all, just some bytes here",
        )
        .unwrap();
        let store = at(dir.path()).unwrap();
        let p = dir.path().join("a.jpg");
        let s = stamp(1, 1);
        store.put(&p, s, LATER, "phash-3", &sample());
        assert!(store.get(&p, s, "phash-3").is_some());
    }

    /// An older layout's table is dropped, its rows with it.
    #[test]
    fn an_older_layout_is_started_again() {
        let dir = tempfile::tempdir().unwrap();
        let db = Connection::open(dir.path().join(FILE)).unwrap();
        db.execute_batch(
            "CREATE TABLE hashes (path TEXT PRIMARY KEY, size INTEGER);
             INSERT INTO hashes VALUES ('/a.jpg', 1);",
        )
        .unwrap();
        drop(db);
        let store = at(dir.path()).unwrap();
        assert!(store.rows("", None).is_empty());
        let p = dir.path().join("a.jpg");
        store.put(&p, stamp(1, 1), LATER, "phash-3", &sample());
        assert_eq!(store.rows("", None).len(), 1);
    }

    #[test]
    fn tidying_removes_the_rows_of_files_gone_or_changed() {
        let dir = tempfile::tempdir().unwrap();
        let store = at(dir.path()).unwrap();
        let mut kept = vec![];
        let mut changed = vec![];
        // More than a block, to go past the first.
        for i in 0..TIDY_BLOCK + 20 {
            let p = dir.path().join(format!("p{i:04}.jpg"));
            let s = if i % 3 == 0 {
                let s = file(&p, b"x");
                kept.push((p.clone(), s));
                s
            } else if i % 7 == 0 {
                file(&p, b"x");
                changed.push(p.clone());
                stamp(1, 5)
            } else {
                stamp(1, 1)
            };
            store.put(&p, s, LATER, "phash-3", &sample());
        }
        assert!(store.tidy_due());
        assert_eq!(store.tidy(), TIDY_BLOCK + 20 - kept.len());
        assert!(!store.tidy_due());
        for (p, s) in &kept {
            assert!(store.get(p, *s, "phash-3").is_some());
        }
        assert_eq!(store.rows("", None).len(), kept.len());
    }

    /// Following the changes in a folder: a picture renamed there keeps its row under its new
    /// name, one deleted loses it, a subfolder's are left for its own changes.
    #[test]
    fn a_folders_changes_are_followed() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("data")).unwrap();
        let store = at(&dir.path().join("data")).unwrap();
        let photos = dir.path().join("photos");
        let sub = photos.join("sub");
        std::fs::create_dir_all(&sub).unwrap();
        let (a, b, c, d) = (
            photos.join("a.jpg"),
            photos.join("b.jpg"),
            photos.join("c.jpg"),
            sub.join("d.jpg"),
        );
        for p in [&a, &b, &c, &d] {
            let s = file(p, p.to_str().unwrap().as_bytes());
            store.put(p, s, LATER, "phash-3", &sample());
            store.put_vector(p, s, "dinov2-small-1", &[9]);
        }
        let renamed = photos.join("renamed.jpg");
        std::fs::rename(&a, &renamed).unwrap();
        std::fs::remove_file(&b).unwrap();
        std::fs::remove_file(&d).unwrap();
        let folders = BTreeSet::from([photos.to_str().unwrap().to_string()]);
        let (followed, removed) = store.follow(&folders);
        let mut left: Vec<String> = store.rows("", None).into_iter().map(|(p, _)| p).collect();
        left.sort();
        let mut want = vec![c.clone(), d.clone()];
        if cfg!(unix) {
            assert_eq!((followed, removed), (1, 1));
            want.push(renamed.clone());
        } else {
            assert_eq!((followed, removed), (0, 2));
        }
        let mut want: Vec<String> = want.iter().map(|p| p.to_str().unwrap().into()).collect();
        want.sort();
        assert_eq!(left, want);
        if cfg!(unix) {
            let s = Stamp::of(&std::fs::metadata(&renamed).unwrap());
            assert!(store.get(&renamed, s, "phash-3").is_some());
            assert_eq!(
                store.get_vector(&renamed, s, "dinov2-small-1"),
                Some(vec![9])
            );
        }
        let db = store.db.lock().unwrap();
        let n: i64 = db
            .query_row("SELECT count(*) FROM vectors", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, want.len() as i64, "a vector for each hash left");
    }

    /// A picture's vectors, one a model, last while its hash does: not kept without it, given
    /// back for its version only, gone with a newer version's hash.
    #[test]
    fn a_vector_lives_as_long_as_its_pictures_hash() {
        let dir = tempfile::tempdir().unwrap();
        let store = at(dir.path()).unwrap();
        let p = dir.path().join("a.jpg");
        let s = stamp(10, 7);
        store.put_vector(&p, s, "small", &[1]);
        assert_eq!(store.get_vector(&p, s, "small"), None, "no hash, no vector");
        store.put(&p, s, LATER, "phash-3", &sample());
        store.put_vector(&p, s, "small", &[1]);
        store.put_vector(&p, s, "base", &[2, 2]);
        store.put_vector(&p, stamp(11, 7), "small", &[3]);
        assert_eq!(store.get_vector(&p, s, "small"), Some(vec![1]));
        assert_eq!(store.get_vector(&p, s, "base"), Some(vec![2, 2]));
        assert_eq!(store.get_vector(&p, stamp(10, 8), "small"), None);
        assert_eq!(store.get_vector(&p, s, "large"), None);
        let s2 = stamp(12, 9);
        store.put(&p, s2, LATER, "phash-3", &sample());
        assert_eq!(store.get_vector(&p, s2, "small"), None);
        store.put_vector(&p, s2, "small", &[4]);
        assert_eq!(store.get_vector(&p, s2, "small"), Some(vec![4]));
        store.forget(&[p.to_str().unwrap()]);
        assert_eq!(store.get_vector(&p, s2, "small"), None);
    }

    #[tokio::test]
    async fn the_store_is_kept_unless_turned_off() {
        let read = |extra: &str| {
            let text = format!("data_dir = \"/d\"\nlog_dir = \"/l\"\n{extra}");
            RwLock::new(toml::from_str::<Config>(&text).unwrap())
        };
        assert_eq!(kept(&read("")).await, Some(PathBuf::from("/d")));
        assert_eq!(
            kept(&read("[api]\nkeep_picture_hashes = false")).await,
            None
        );
    }

    /// A picture renamed where no change was followed (outside the watch paths) is found by its
    /// inode when asked for under its new name.
    #[cfg(unix)]
    #[test]
    fn a_renamed_picture_is_found_by_its_inode() {
        let dir = tempfile::tempdir().unwrap();
        let store = at(dir.path()).unwrap();
        let a = dir.path().join("a.jpg");
        let s = file(&a, b"picture");
        store.put(&a, s, LATER, "phash-3", &sample());
        store.put_vector(&a, s, "dinov2-small-1", &[1, 2]);
        let b = dir.path().join("b.jpg");
        std::fs::rename(&a, &b).unwrap();
        let s = Stamp::of(&std::fs::metadata(&b).unwrap());
        assert_eq!(store.get(&b, s, "phash-3").unwrap().phash, sample().phash);
        assert_eq!(store.get_vector(&b, s, "dinov2-small-1"), Some(vec![1, 2]));
        assert_eq!(store.get_vector(&a, s, "dinov2-small-1"), None);
        let left: Vec<String> = store.rows("", None).into_iter().map(|(p, _)| p).collect();
        assert_eq!(left, [b.to_str().unwrap()]);
    }
}
