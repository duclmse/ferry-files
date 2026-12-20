//! The picture hashes fsd made for clients (gRPC `PictureHashes`), kept on disk in
//! `data_dir/picture_hashes.sqlite` so a second client, or one whose cache was cleared, doesn't
//! make fsd decode every photo again. Nothing of it is held in memory but SQLite's small page
//! cache: a row is read when its picture is asked for, and used only while the file's size,
//! modified time and the hash's version are the same.
//!
//! It's a cache: when it can't be opened or written, pictures are hashed as if it weren't there,
//! and a file SQLite can't read is started again.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use fs_protocol::pictures::Hashed;
use rusqlite::{params, Connection, OptionalExtension};

pub const FILE: &str = "picture_hashes.sqlite";

/// How often rows of files that are gone are removed.
const TIDY_EVERY: Duration = Duration::from_secs(7 * 24 * 3600);
/// Rows looked at per transaction while tidying, so a request waits for one block at most.
const TIDY_BLOCK: usize = 500;

pub struct HashStore {
    db: Mutex<Connection>,
    path: PathBuf,
    tidying: std::sync::atomic::AtomicBool,
}

/// The store of each data folder, opened once (tests run several daemons in one process).
fn opened() -> &'static Mutex<HashMap<PathBuf, Arc<HashStore>>> {
    static OPENED: OnceLock<Mutex<HashMap<PathBuf, Arc<HashStore>>>> = OnceLock::new();
    OPENED.get_or_init(Default::default)
}

/// The store in `data_dir`, None when it can't be opened (said in the log).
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
         CREATE TABLE IF NOT EXISTS hashes (
             path TEXT PRIMARY KEY,
             size INTEGER NOT NULL,
             mtime INTEGER NOT NULL,
             how TEXT NOT NULL,
             width INTEGER NOT NULL,
             height INTEGER NOT NULL,
             phash INTEGER NOT NULL,
             d0 INTEGER NOT NULL, d1 INTEGER NOT NULL, d2 INTEGER NOT NULL, d3 INTEGER NOT NULL
         ) WITHOUT ROWID;
         CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value INTEGER NOT NULL);",
    )?;
    // Reading a row proves the file is a database, which opening alone doesn't.
    db.query_row("SELECT count(*) FROM meta", [], |_| Ok(()))?;
    Ok(db)
}

/// What identifies a version of a file: its size and modified time.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Stamp {
    pub size: u64,
    pub mtime: i64,
}

impl HashStore {
    /// The hash kept for `path`, if it was made from this version of the file by this hash.
    pub fn get(&self, path: &Path, stamp: Stamp, how: &str) -> Option<Hashed> {
        let key = path.to_str()?;
        let db = self.db.lock().ok()?;
        let row = db
            .query_row(
                "SELECT width, height, phash, d0, d1, d2, d3 FROM hashes
                 WHERE path = ?1 AND size = ?2 AND mtime = ?3 AND how = ?4",
                params![key, stamp.size as i64, stamp.mtime, how],
                |r| {
                    Ok(Hashed {
                        width: r.get(0)?,
                        height: r.get(1)?,
                        phash: r.get::<_, i64>(2)? as u64,
                        detail: [
                            r.get::<_, i64>(3)? as u64,
                            r.get::<_, i64>(4)? as u64,
                            r.get::<_, i64>(5)? as u64,
                            r.get::<_, i64>(6)? as u64,
                        ],
                    })
                },
            )
            .optional();
        match row {
            Ok(h) => h,
            Err(e) => {
                tracing::debug!("picture hashes: reading {key}: {e}");
                None
            }
        }
    }

    /// Keeps `h`, made from this version of `path`, over any older one.
    pub fn put(&self, path: &Path, stamp: Stamp, how: &str, h: &Hashed) {
        // A path that isn't text can't be a key: its picture is hashed each time.
        let Some(key) = path.to_str() else { return };
        let Ok(db) = self.db.lock() else { return };
        let d = h.detail.map(|w| w as i64);
        if let Err(e) = db.execute(
            "INSERT OR REPLACE INTO hashes VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            params![
                key,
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

    /// Whether a week has gone by since the rows of files that are gone were last removed.
    pub fn tidy_due(&self) -> bool {
        if self.tidying.load(std::sync::atomic::Ordering::Relaxed) {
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
        now() - last >= TIDY_EVERY.as_secs() as i64
    }

    /// Removes the rows of files that are gone, a block at a time: blocking, for
    /// `spawn_blocking`. Returns how many were removed.
    pub fn tidy(&self) -> usize {
        use std::sync::atomic::Ordering;
        if self.tidying.swap(true, Ordering::Relaxed) {
            return 0;
        }
        let mut removed = 0;
        let mut after = String::new();
        loop {
            let paths: Vec<String> = {
                let Ok(db) = self.db.lock() else { break };
                let block = db
                    .prepare_cached(
                        "SELECT path FROM hashes WHERE path > ?1 ORDER BY path LIMIT ?2",
                    )
                    .and_then(|mut q| {
                        q.query_map(params![after, TIDY_BLOCK as i64], |r| r.get(0))?
                            .collect::<rusqlite::Result<Vec<String>>>()
                    });
                match block {
                    Ok(b) => b,
                    Err(e) => {
                        tracing::debug!("picture hashes: tidying: {e}");
                        break;
                    }
                }
            };
            let Some(last) = paths.last() else { break };
            after = last.clone();
            // Looked for without the lock, so requests go on meanwhile.
            let gone: Vec<&String> = paths
                .iter()
                .filter(|p| matches!(std::fs::symlink_metadata(p), Err(e) if e.kind() == std::io::ErrorKind::NotFound))
                .collect();
            if !gone.is_empty() {
                let Ok(mut db) = self.db.lock() else { break };
                let done = db.transaction().and_then(|t| {
                    for p in &gone {
                        t.execute("DELETE FROM hashes WHERE path = ?1", [p])?;
                    }
                    t.commit()
                });
                match done {
                    Ok(()) => removed += gone.len(),
                    Err(e) => tracing::debug!("picture hashes: tidying: {e}"),
                }
            }
            if paths.len() < TIDY_BLOCK {
                break;
            }
        }
        if let Ok(db) = self.db.lock() {
            let _ = db.execute("INSERT OR REPLACE INTO meta VALUES ('tidied', ?1)", [now()]);
        }
        self.tidying.store(false, Ordering::Relaxed);
        if removed > 0 {
            tracing::info!(
                "picture hashes: removed {removed} of files that are gone ({})",
                self.path.display()
            );
        }
        removed
    }
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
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

    #[test]
    fn a_hash_is_given_back_only_for_the_same_file_and_version() {
        let dir = tempfile::tempdir().unwrap();
        let store = at(dir.path()).unwrap();
        let p = dir.path().join("a.jpg");
        let s = Stamp { size: 10, mtime: 7 };
        assert!(store.get(&p, s, "phash-3").is_none());
        store.put(&p, s, "phash-3", &sample());
        let h = store.get(&p, s, "phash-3").unwrap();
        assert_eq!(
            (h.phash, h.detail, h.width, h.height),
            (u64::MAX - 5, [1, u64::MAX, 3, 1 << 63], 4000, 3000)
        );
        assert!(store
            .get(&p, Stamp { size: 11, mtime: 7 }, "phash-3")
            .is_none());
        assert!(store
            .get(&p, Stamp { size: 10, mtime: 8 }, "phash-3")
            .is_none());
        assert!(store.get(&p, s, "phash-4").is_none());
        // A newer version replaces the old.
        let s2 = Stamp { size: 12, mtime: 9 };
        store.put(
            &p,
            s2,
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
        let s = Stamp { size: 1, mtime: 1 };
        store.put(&p, s, "phash-3", &sample());
        assert!(store.get(&p, s, "phash-3").is_some());
    }

    #[test]
    fn tidying_removes_the_rows_of_files_that_are_gone() {
        let dir = tempfile::tempdir().unwrap();
        let store = at(dir.path()).unwrap();
        let s = Stamp { size: 1, mtime: 1 };
        let mut kept = vec![];
        // More than a block, to go past the first.
        for i in 0..TIDY_BLOCK + 20 {
            let p = dir.path().join(format!("p{i:04}.jpg"));
            if i % 3 == 0 {
                std::fs::write(&p, b"x").unwrap();
                kept.push(p.clone());
            }
            store.put(&p, s, "phash-3", &sample());
        }
        assert!(store.tidy_due());
        let gone = TIDY_BLOCK + 20 - kept.len();
        assert_eq!(store.tidy(), gone);
        assert!(!store.tidy_due());
        for p in &kept {
            assert!(store.get(p, s, "phash-3").is_some());
        }
        assert!(store
            .get(&dir.path().join("p0001.jpg"), s, "phash-3")
            .is_none());
    }
}
