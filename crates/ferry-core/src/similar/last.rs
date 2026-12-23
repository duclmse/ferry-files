//! The last similar pictures search of each set of folders, kept in the cache's database
//! (`cache_file`) to be shown when those folders are picked again, and for the next search to
//! say what changed since (`ferry_logic::similar::changes`). A result is a few hundred bytes a
//! picture before it's compressed, so only the last `KEPT` sets are kept. Duplicates keeps its
//! last results here too (`dupes::keep`), through `save_raw` and `load_raw`.

use std::path::Path;

use rusqlite::{Connection, OptionalExtension, params};

use super::{Look, Model, Picture};

/// How many folder sets' results are kept; the least recently searched go first.
const KEPT: i64 = 32;
/// The layout of `encode`; a result of another is dropped.
const LAYOUT: u8 = 1;
/// No result unpacks to more than this (a few million pictures).
const MOST: usize = 2 << 30;

/// A search's result as it's kept.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Last {
    /// When it was found, in seconds since 1970.
    pub when: i64,
    /// The folders searched, in order: `Picture::at` indexes them. (device key, folder, whether
    /// it's the computer).
    pub folders: Vec<(String, String, bool)>,
    pub pictures: Vec<Picture>,
    /// The AI model's pairs (`Similar::looks`), and the model they're from.
    pub looks: Vec<Look>,
    pub model: Option<Model>,
    /// The AI's pairs checked for one photo (`same::confirm_same`) and whether they are.
    pub checked: Vec<(u32, u32, bool)>,
    pub files: u32,
    pub unread: u32,
}

/// What a set of folders is kept by: the same folders in any order, and whether hidden files
/// were looked at.
pub fn key<'a>(folders: impl IntoIterator<Item = (&'a str, &'a str)>, hidden: bool) -> String {
    let mut f: Vec<String> = folders
        .into_iter()
        .map(|(src, dir)| format!("{src}\u{1}{dir}"))
        .collect();
    f.sort();
    f.dedup();
    format!("{}\u{2}{}", hidden as u8, f.join("\u{2}"))
}

fn open(file: &Path) -> Result<Connection, String> {
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let c = Connection::open(file).map_err(|e| e.to_string())?;
    c.busy_timeout(std::time::Duration::from_secs(5))
        .map_err(|e| e.to_string())?;
    c.execute_batch(
        "CREATE TABLE IF NOT EXISTS results (
             key TEXT PRIMARY KEY, at INTEGER NOT NULL, data BLOB NOT NULL);",
    )
    .map_err(|e| e.to_string())?;
    Ok(c)
}

/// Keeps `last` as the result of the folders `key` names, in place of the one before.
pub fn save(file: &Path, key: &str, last: &Last) -> Result<(), String> {
    save_raw(file, key, last.when, &encode(last))
}

/// Keeps `bytes`, found at `when`, by `key`, deflated.
pub fn save_raw(file: &Path, key: &str, when: i64, bytes: &[u8]) -> Result<(), String> {
    let data = miniz_oxide::deflate::compress_to_vec(bytes, 3);
    let c = open(file)?;
    c.execute(
        "INSERT OR REPLACE INTO results (key, at, data) VALUES (?1, ?2, ?3)",
        params![key, when, data],
    )
    .map_err(|e| e.to_string())?;
    c.execute(
        "DELETE FROM results WHERE key NOT IN
             (SELECT key FROM results ORDER BY at DESC LIMIT ?1)",
        params![KEPT],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

/// The result kept for the folders `key` names, if there's one this build can read.
pub fn load(file: &Path, key: &str) -> Option<Last> {
    decode(&load_raw(file, key)?)
}

/// What `save_raw` kept by `key`.
pub fn load_raw(file: &Path, key: &str) -> Option<Vec<u8>> {
    if !file.exists() {
        return None;
    }
    // Read only: looking for a result changes nothing, not even the tables.
    let c = Connection::open_with_flags(file, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).ok()?;
    c.busy_timeout(std::time::Duration::from_secs(5)).ok()?;
    let data: Vec<u8> = c
        .query_row(
            "SELECT data FROM results WHERE key = ?1",
            params![key],
            |r| r.get(0),
        )
        .optional()
        .ok()??;
    miniz_oxide::inflate::decompress_to_vec_with_limit(&data, MOST).ok()
}

/// Forgets the result kept for `key`.
pub fn forget(file: &Path, key: &str) {
    if let Ok(c) = open(file) {
        let _ = c.execute("DELETE FROM results WHERE key = ?1", params![key]);
    }
}

fn encode(l: &Last) -> Vec<u8> {
    let mut o = Vec::with_capacity(64 + l.pictures.len() * 96);
    o.push(LAYOUT);
    put_i64(&mut o, l.when);
    put_u32(&mut o, l.folders.len() as u32);
    for (src, dir, pc) in &l.folders {
        put_str(&mut o, src);
        put_str(&mut o, dir);
        o.push(*pc as u8);
    }
    put_str(&mut o, l.model.map(Model::key).unwrap_or(""));
    put_u32(&mut o, l.files);
    put_u32(&mut o, l.unread);
    put_u32(&mut o, l.pictures.len() as u32);
    for p in &l.pictures {
        put_u32(&mut o, p.at as u32);
        put_str(&mut o, &p.path);
        put_str(&mut o, &p.name);
        put_u64(&mut o, p.size);
        put_i64(&mut o, p.mtime);
        put_u32(&mut o, p.w);
        put_u32(&mut o, p.h);
        put_u64(&mut o, p.hash);
        for d in p.detail {
            put_u64(&mut o, d);
        }
    }
    put_u32(&mut o, l.looks.len() as u32);
    for &(a, b, s) in &l.looks {
        put_u32(&mut o, a);
        put_u32(&mut o, b);
        o.extend_from_slice(&s.to_le_bytes());
    }
    put_u32(&mut o, l.checked.len() as u32);
    for &(a, b, yes) in &l.checked {
        put_u32(&mut o, a);
        put_u32(&mut o, b);
        o.push(yes as u8);
    }
    o
}

fn decode(b: &[u8]) -> Option<Last> {
    let mut r = Reader(b);
    if r.u8()? != LAYOUT {
        return None;
    }
    let when = r.i64()?;
    let folders = (0..r.u32()?)
        .map(|_| Some((r.str()?, r.str()?, r.u8()? != 0)))
        .collect::<Option<Vec<_>>>()?;
    let model = Model::named(&r.str()?);
    let (files, unread) = (r.u32()?, r.u32()?);
    let n = r.u32()? as usize;
    let mut pictures = Vec::with_capacity(n.min(b.len() / 64));
    for _ in 0..n {
        let at = r.u32()? as usize;
        if at >= folders.len() {
            return None;
        }
        pictures.push(Picture {
            at,
            path: r.str()?,
            name: r.str()?,
            size: r.u64()?,
            mtime: r.i64()?,
            w: r.u32()?,
            h: r.u32()?,
            hash: r.u64()?,
            detail: [r.u64()?, r.u64()?, r.u64()?, r.u64()?],
        });
    }
    let fits = |a: u32, b: u32| (a as usize) < n && (b as usize) < n;
    let looks = (0..r.u32()?)
        .map(|_| {
            Some((
                r.u32()?,
                r.u32()?,
                f32::from_le_bytes(r.take(4)?.try_into().ok()?),
            ))
        })
        .collect::<Option<Vec<Look>>>()?;
    let checked = (0..r.u32()?)
        .map(|_| Some((r.u32()?, r.u32()?, r.u8()? != 0)))
        .collect::<Option<Vec<_>>>()?;
    if !looks.iter().all(|&(a, b, _)| fits(a, b)) || !checked.iter().all(|&(a, b, _)| fits(a, b)) {
        return None;
    }
    Some(Last {
        when,
        folders,
        pictures,
        looks,
        model,
        checked,
        files,
        unread,
    })
}

fn put_u32(o: &mut Vec<u8>, v: u32) {
    o.extend_from_slice(&v.to_le_bytes());
}
fn put_u64(o: &mut Vec<u8>, v: u64) {
    o.extend_from_slice(&v.to_le_bytes());
}
fn put_i64(o: &mut Vec<u8>, v: i64) {
    o.extend_from_slice(&v.to_le_bytes());
}
fn put_str(o: &mut Vec<u8>, s: &str) {
    put_u32(o, s.len() as u32);
    o.extend_from_slice(s.as_bytes());
}

struct Reader<'a>(&'a [u8]);

impl Reader<'_> {
    fn take(&mut self, n: usize) -> Option<&[u8]> {
        if self.0.len() < n {
            return None;
        }
        let (a, b) = self.0.split_at(n);
        self.0 = b;
        Some(a)
    }
    fn u8(&mut self) -> Option<u8> {
        Some(self.take(1)?[0])
    }
    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }
    fn u64(&mut self) -> Option<u64> {
        Some(u64::from_le_bytes(self.take(8)?.try_into().ok()?))
    }
    fn i64(&mut self) -> Option<i64> {
        Some(i64::from_le_bytes(self.take(8)?.try_into().ok()?))
    }
    fn str(&mut self) -> Option<String> {
        let n = self.u32()? as usize;
        String::from_utf8(self.take(n)?.to_vec()).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(when: i64) -> Last {
        let p = |at, path: &str, hash| Picture {
            at,
            path: path.into(),
            name: path.rsplit('/').next().unwrap_or(path).into(),
            size: 1000 + hash,
            mtime: 1_700_000_000,
            w: 640,
            h: 480,
            hash,
            detail: [hash, 2, 3, 4],
        };
        Last {
            when,
            folders: vec![
                ("pc".into(), "/a".into(), true),
                ("phone:1".into(), "/DCIM".into(), false),
            ],
            pictures: vec![
                p(0, "/a/x.jpg", 1),
                p(1, "/DCIM/y.jpg", 2),
                p(0, "/a/ü.png", 3),
            ],
            looks: vec![(0, 1, 0.91)],
            model: Some(Model::Base),
            checked: vec![(0, 1, true)],
            files: 3,
            unread: 1,
        }
    }

    #[test]
    fn a_result_comes_back_as_it_was_kept() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("similar.sqlite");
        let k = key([("pc", "/a"), ("phone:1", "/DCIM")], false);
        assert_eq!(k, key([("phone:1", "/DCIM"), ("pc", "/a")], false));
        assert_ne!(k, key([("phone:1", "/DCIM"), ("pc", "/a")], true));
        assert_eq!(load(&file, &k), None);
        save(&file, &k, &sample(5)).unwrap();
        assert_eq!(load(&file, &k), Some(sample(5)));
        save(&file, &k, &sample(6)).unwrap();
        assert_eq!(load(&file, &k).map(|l| l.when), Some(6));
        forget(&file, &k);
        assert_eq!(load(&file, &k), None);
    }

    #[test]
    fn only_the_last_sets_are_kept() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("similar.sqlite");
        let keys: Vec<String> = (0..KEPT + 2)
            .map(|i| key([("pc", format!("/f{i}").as_str())], false))
            .collect();
        for (i, k) in keys.iter().enumerate() {
            save(&file, k, &sample(i as i64)).unwrap();
        }
        assert_eq!(load(&file, &keys[0]), None);
        assert_eq!(load(&file, &keys[1]), None);
        assert!(load(&file, &keys[2]).is_some());
        assert!(load(&file, keys.last().unwrap()).is_some());
    }

    #[test]
    fn a_damaged_result_is_none() {
        let b = encode(&sample(1));
        for cut in [0, 1, 20, b.len() / 2, b.len() - 1] {
            assert_eq!(decode(&b[..cut]), None, "cut at {cut}");
        }
        let mut other = b.clone();
        other[0] = LAYOUT + 1;
        assert_eq!(decode(&other), None);
    }
}
