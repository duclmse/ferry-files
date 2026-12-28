//! Similar pictures across folders on any devices: the same photo resized, recompressed,
//! converted or lightly edited. Each picture is decoded, turned upright, shrunk to 32×32 gray
//! (on white, where it's transparent) and given a perceptual hash and a finer one
//! (`ferry_logic::similar`); pictures whose hashes differ in few bits are grouped. The hashes are kept in a cache by device, path, size and modified time, so a
//! second search reads only what changed. `emit` gets how far along it is, in words.
//!
//! A mirrored or cropped copy has another hash. With the `ai` feature and its model downloaded,
//! an AI model looks too (`ai`, `docs/similar-pictures-plan.md` stage 2): it finds those, and
//! pictures with their colours changed or text stamped on them, and its pairs join the hashes'.

pub use ferry_logic::similar::changes::{Change, Changes, changes};
pub use ferry_logic::similar::{
    Near, cluster, detail_distance, distance, groups, groups_where, pairs_where,
};
pub use fs_protocol::pictures::{SIDE, detail, gray, phash};

#[cfg(feature = "ai")]
pub mod ai;
pub mod last;
#[cfg(feature = "ai")]
pub use fs_protocol::pictures::dino;
#[cfg(feature = "ai")]
pub mod same;

/// Stand-ins for a build without the AI model: no model loads, so the rest is never reached.
#[cfg(not(feature = "ai"))]
pub mod ai {
    use std::path::PathBuf;
    use std::sync::atomic::AtomicBool;

    use super::Model;

    const NOT_BUILT: &str = "This copy of Ferry was built without the AI model.";
    pub const BATCH: usize = 16;
    pub fn model_file(_: Model) -> PathBuf {
        PathBuf::new()
    }
    pub fn remove_model(_: Model) -> std::io::Result<()> {
        Ok(())
    }
    pub fn download(_: Model, _: &AtomicBool, _: impl Fn(u64, u64)) -> Result<PathBuf, String> {
        Err(NOT_BUILT.into())
    }
    pub struct Embedder;
    impl Embedder {
        pub fn load(_: Model) -> Result<Self, String> {
            Err(NOT_BUILT.into())
        }
        pub fn embed(&self, _: &[Vec<f32>]) -> Result<Vec<Vec<f32>>, String> {
            Ok(Vec::new())
        }
        pub fn pairs(&self, _: &[f32], _: f32) -> Result<Vec<super::Look>, String> {
            Ok(Vec::new())
        }
    }
    pub fn have_model(_: Model) -> bool {
        false
    }
    pub fn input(_: &image::DynamicImage) -> Vec<f32> {
        Vec::new()
    }
    pub fn pack(_: &[f32]) -> Vec<u8> {
        Vec::new()
    }
    pub fn unpack(_: &[u8], _: usize) -> Option<Vec<f32>> {
        None
    }
}

use crate::device::{Device, Entry};
use crate::preview::thumbs;
use image::DynamicImage;
use rusqlite::{Connection, OptionalExtension, params};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

/// Kinds of picture looked at, by extension, that the app decodes itself.
const EXTS: &[&str] = &["jpg", "jpeg", "png", "gif", "webp", "bmp"];
/// And those ffmpeg decodes, when there is one (`thumbs::heif_still`).
const HEIF: &[&str] = &["heic", "heif", "avif"];
/// Smaller files are icons and the like.
pub const MIN_SIZE: u64 = 8 << 10;
/// Bigger files aren't read: one is decoded whole in memory.
const MAX_SOURCE: u64 = 120 << 20;
/// Most pictures looked at in one search.
const MAX_FILES: usize = 200_000;
/// How many bits two hashes may differ in by default, and at most.
pub const DEFAULT_CLOSENESS: u32 = 4;
pub const MAX_CLOSENESS: u32 = 12;
/// How many of the finer hash's 256 bits two pictures may differ in, for each bit of closeness.
/// Measured: a copy resized, recompressed or converted differs in 0 to 2, an icon shrunk to a
/// tenth in up to 14, other screens of one app in 8 to 28, other pages of one document in 30
/// to 60, unrelated pictures in about 128.
pub const DETAIL_PER_BIT: u32 = 4;
/// Rows the cache keeps: past this, the least recently used are dropped down to 80% of it,
/// which still holds a drive of 2,000,000 pictures. A row is a few hundred bytes, an AI
/// model's embedding adds 0.75 KB (small) or 1.5 KB (base).
const CACHE_ROWS: i64 = 3_000_000;
/// Bytes read from a file for its size in pixels and its orientation, when the picture itself
/// comes from its thumbnail: a JPEG's EXIF block is at most 64 KiB.
const HEAD: u64 = 128 << 10;
/// How the hash is made: another value makes the cache's rows count for nothing.
use fs_protocol::pictures::HOW;

/// The AI models Find similar pictures can look with (Settings > Media). Both are Meta's DINOv2,
/// from Hugging Face; base is four times small's size and time, and better at telling another
/// shot of one scene from a picture of the same kind (`docs/similar-pictures-plan.md`).
pub use fs_protocol::pictures::Model;

/// How alike (the cosine of their vectors) a model must see two pictures to group them, by the
/// panel's choices. Pairs from `min` are kept, so the panel regroups without the model. A cosine
/// means another thing for each model: these are set from the same pictures seen by both
/// (`examples/similar_bench.rs`).
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Likeness {
    pub min: f32,
    pub close: f32,
    /// The default.
    pub alike: f32,
    pub loose: f32,
    /// From where its pairs are checked for one photo (`confirm_same`): the check, not the
    /// likeness, tells a crop from another shot, so it can start lower than grouping by
    /// likeness alone may.
    pub same_from: f32,
}

/// Both models' for now: on the same made-up pictures (`examples/similar_bench.rs`, the
/// test `the_ai_model_groups_crops_and_edits_the_hashes_miss`) base sees unrelated ones
/// about as alike as small does (0.003 more at the top) and edits within 0.01 of it. Real
/// photos may tell them apart.
pub fn likeness(m: Model) -> Likeness {
    match m {
        Model::Small | Model::Base => Likeness {
            min: 0.80,
            close: 0.97,
            alike: 0.94,
            loose: 0.90,
            same_from: 0.90,
        },
    }
}

/// The most pictures the AI model may see alike to one picture (that aren't copies of it by
/// their hashes) for its pairs to count. The model sees what a picture shows, not its text:
/// pages of one document are 0.99 alike, any two dialog windows 0.95. A copy or an edit stands
/// out from a picture's other neighbours; a page among its book's pages doesn't.
pub const CROWD: usize = 4;

/// Two pictures the AI model sees alike, as indexes into `Similar::pictures`, and how alike.
pub type Look = (u32, u32, f32);

/// Whether this build can look with the AI model (the `ai` feature).
pub const AI_BUILT: bool = cfg!(feature = "ai");

/// Whether the AI model `m` is downloaded.
pub fn have_model(m: Model) -> bool {
    ai::have_model(m)
}

/// Which of `pairs` (indexes into `pictures`, found under `devs`) are one photo: a crop, mirror,
/// colour change or smaller copy of the other, lined up on the AI model's patches and compared
/// pixel for pixel (`same::confirm`). Each smaller index first. Says how far it is through
/// `emit`; when stopped, returns the pairs found so far and false.
pub fn confirm_same(
    devs: &[(Arc<Device>, String)],
    pictures: &[Picture],
    pairs: &[(usize, usize)],
    model: Model,
    stop: &AtomicBool,
    emit: impl Fn(String),
) -> Result<(Vec<(usize, usize)>, bool), String> {
    #[cfg(feature = "ai")]
    return same::confirm(devs, pictures, pairs, model, stop, emit);
    #[cfg(not(feature = "ai"))]
    {
        let _ = (devs, pictures, pairs, model, stop, emit);
        Err("This copy of Ferry was built without the AI model.".into())
    }
}

/// A picture looked at; `at` is the index of the folder it was found under.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Picture {
    pub at: usize,
    pub path: String,
    pub name: String,
    pub size: u64,
    pub mtime: i64,
    /// Its size in pixels, upright; 0 when its header didn't say.
    pub w: u32,
    pub h: u32,
    pub hash: u64,
    /// Its finer hash (`ferry_logic::similar::detail`).
    pub detail: [u64; 4],
}

#[derive(Default)]
pub struct Similar {
    /// Every picture hashed, for `regroup`.
    pub pictures: Vec<Picture>,
    /// Groups of alike pictures, indexes into `pictures`, the one to keep first (`regroup`).
    pub groups: Vec<Vec<usize>>,
    /// Pictures looked at, hashed or not.
    pub files: u32,
    /// Pictures that couldn't be read or decoded (broken, a kind the app can't decode, too big).
    pub unread: u32,
    /// Pictures read now; the others' hashes came from the cache.
    pub read: u32,
    /// False when stopped, or the limits cut the search short.
    pub complete: bool,
    /// The pairs the AI model sees alike, from its `Likeness::min`, when it looked.
    pub looks: Vec<Look>,
    /// The AI model, when it looked at every picture read.
    pub ai_looked: Option<Model>,
    /// Pictures the AI model looked at now; the others' vectors came from the cache.
    pub embedded: u32,
    /// Why the AI model didn't look, when asked to.
    pub ai_problem: Option<String>,
}

/// Groups `pictures` whose hashes are within `closeness` bits, each group's keeper first: the
/// most pixels, then the most bytes, then the oldest, then one on the computer. The groups with
/// the most to free come first. `pc` says which folders (by `at`) are on the computer. For the
/// panel's closeness setting: nothing is read again.
pub fn regroup(pc: &[bool], pictures: &[Picture], closeness: u32) -> Vec<Vec<usize>> {
    regroup_with(pc, pictures, closeness, &[], None)
}

/// Whether `b` is a copy of `a` by their hashes (within `closeness`), rather than only alike to
/// the AI model.
pub fn is_copy(pictures: &[Picture], closeness: u32, a: usize, b: usize) -> bool {
    let (p, q) = (&pictures[a], &pictures[b]);
    distance(p.hash, q.hash) <= closeness
        && detail_distance(&p.detail, &q.detail) <= closeness * DETAIL_PER_BIT
}

/// `regroup`, joining the pairs the AI model sees `likeness` alike or more (`looks`, from
/// `Similar`) to the hashes' when `likeness` is given. Two pictures are alike if either says so.
pub fn regroup_with(
    pc: &[bool],
    pictures: &[Picture],
    closeness: u32,
    looks: &[Look],
    likeness: Option<f32>,
) -> Vec<Vec<usize>> {
    let extra = likeness.map_or_else(Vec::new, |l| ai_pairs(pictures, closeness, looks, l));
    regroup_pairs(pc, pictures, closeness, &extra)
}

/// The pairs of `looks` the AI model sees `likeness` alike or more that aren't copies by their
/// hashes, without those of a picture alike to more than CROWD others: what `regroup_with` joins,
/// and what `ai::confirm` checks. Each pair smaller index first.
pub fn ai_pairs(
    pictures: &[Picture],
    closeness: u32,
    looks: &[Look],
    likeness: f32,
) -> Vec<(usize, usize)> {
    let near: Vec<(usize, usize)> = looks
        .iter()
        .filter(|l| l.2 >= likeness)
        .map(|&(a, b, _)| ((a as usize).min(b as usize), (a as usize).max(b as usize)))
        .filter(|&(a, b)| !is_copy(pictures, closeness, a, b))
        .collect();
    let mut count = vec![0usize; pictures.len()];
    for &(a, b) in &near {
        count[a] += 1;
        count[b] += 1;
    }
    near.into_iter()
        .filter(|&(a, b)| count[a] <= CROWD && count[b] <= CROWD)
        .collect()
}

/// `regroup`, joining `extra` pairs (smaller index first) to the hashes'.
pub fn regroup_pairs(
    pc: &[bool],
    pictures: &[Picture],
    closeness: u32,
    extra: &[(usize, usize)],
) -> Vec<Vec<usize>> {
    let hashes: Vec<u64> = pictures.iter().map(|p| p.hash).collect();
    let fine = closeness * DETAIL_PER_BIT;
    let alike =
        |a: usize, b: usize| detail_distance(&pictures[a].detail, &pictures[b].detail) <= fine;
    // `pairs_where` on every core: at the widest closeness, 210,000 pictures take seconds.
    let near = Near::new(&hashes, closeness);
    let mut pairs: Vec<(usize, usize)> = {
        use rayon::prelude::*;
        (0..hashes.len())
            .into_par_iter()
            .flat_map_iter(|i| {
                let mut mine = Vec::new();
                near.each(hashes[i], |j, _| {
                    if j > i && alike(i, j) {
                        mine.push((i, j));
                    }
                });
                mine
            })
            .collect()
    };
    let seen: HashSet<(usize, usize)> = extra.iter().copied().collect();
    pairs.extend(seen.iter().copied());
    pairs.sort_unstable();
    pairs.dedup();
    let on_pc = |p: &Picture| pc.get(p.at).copied().unwrap_or(false);
    let rank = |&i: &usize| {
        let p = &pictures[i];
        (
            std::cmp::Reverse(p.w as u64 * p.h as u64),
            std::cmp::Reverse(p.size),
            p.mtime,
            !on_pc(p),
            p.at,
            p.path.clone(),
        )
    };
    let far = |a: usize, b: usize| {
        !is_copy(pictures, closeness, a, b) && !seen.contains(&(a.min(b), a.max(b)))
    };
    let mut out = cluster(pictures.len(), &pairs, far);
    for g in &mut out {
        g.sort_by_key(rank);
    }
    let freed = |g: &Vec<usize>| g[1..].iter().map(|&i| pictures[i].size).sum::<u64>();
    out.sort_by_key(|g| std::cmp::Reverse(freed(g)));
    out
}

fn ext(name: &str) -> String {
    name.rsplit_once('.')
        .map(|(_, e)| e.to_lowercase())
        .unwrap_or_default()
}

/// Whether a file of this name is a HEIC, HEIF or AVIF photo, which ffmpeg decodes.
pub(crate) fn is_heif(name: &str) -> bool {
    HEIF.contains(&ext(name).as_str())
}

/// Whether a file of this name is looked at.
pub fn is_picture(name: &str) -> bool {
    let e = ext(name);
    EXTS.contains(&e.as_str())
        || crate::raw::EXTS.contains(&e.as_str())
        || HEIF.contains(&e.as_str()) && crate::preview::media::ffmpeg::available()
}

/// A RAW file's embedded preview decoded as `decode` does a JPEG, with the photo's upright size:
/// the rest of the file isn't read.
fn raw(dev: &Device, path: &str, size: u64, at: u16) -> Option<(DynamicImage, u32, u32)> {
    let (jpeg, o) = thumbs::raw_jpeg(dev, path, size)?;
    fs_protocol::pictures::raw_image(&jpeg, o, at)
}

/// The picture in `data`, a file named `name`: decoded (a JPEG at down to 1/8 of its size, which
/// is plenty for 32×32) and upright, with its whole size, upright too.
fn decode(
    name: &str,
    data: &[u8],
    native: Option<&Path>,
    at: u16,
) -> Option<(DynamicImage, u32, u32)> {
    let e = ext(name);
    if HEIF.contains(&e.as_str()) {
        let photo = match native {
            Some(p) => thumbs::Photo::File(p),
            None => thumbs::Photo::Bytes(data),
        };
        let bmp = thumbs::heif_still(photo, None)?;
        let img = image::load_from_memory(&bmp).ok()?;
        let (w, h) = (img.width(), img.height());
        return Some((img, w, h));
    }
    fs_protocol::pictures::decode(&e, data, at)
}

/// A picture's hash and upright size in pixels, read from `dev`. Another device's picture is
/// hashed from its cached thumbnail when there is one, so only the start of the file is read
/// (for its size); a thumbnail made from a JPEG's EXIF picture can be older than an edit, but on
/// a phone reading every file whole is what makes the search slow.
/// What reading a picture gives: its hash, finer hash, width and height.
type Seen = (u64, [u64; 4], u32, u32);

/// What reading a picture gives: its hashes and size, and for the AI model, when asked for, its
/// input or the vector a server made.
type Read = (Seen, Option<Ai>);

#[derive(Debug, PartialEq)]
enum Ai {
    Input(Vec<f32>),
    Vector(Vec<f32>),
}

fn hashes(img: &DynamicImage, w: u32, h: u32, ai: bool) -> Read {
    let x = fs_protocol::pictures::hashed(img, w, h);
    (
        (x.phash, x.detail, w, h),
        ai.then(|| Ai::Input(ai::input(img))),
    )
}

fn hash_of(dev: &Device, src: &str, e: &Entry, ai: bool) -> Option<Read> {
    if crate::raw::is_raw(&e.name) {
        let (img, w, h) = raw(dev, &e.path, e.size, 256)?;
        return Some(hashes(&img, w, h, ai));
    }
    if e.size > MAX_SOURCE {
        return None;
    }
    if dev.kind() != "pc" {
        if let Some(thumbs::Thumb::Image(t, _)) = thumbs::cached(src, &e.path, e.size, e.mtime)
            && let Ok(img) = image::load_from_memory(&t)
        {
            let head = dev.read_range(&e.path, 0, HEAD).unwrap_or_default();
            let (w, h) = ferry_logic::office::picture_size(&head).unwrap_or((0, 0));
            let (w, h) = if thumbs::orientation(&head) >= 5 {
                (h, w)
            } else {
                (w, h)
            };
            return Some(hashes(&img, w, h, ai));
        }
        // Made small where it is (fsd's gRPC server), so the photo doesn't cross the network.
        if EXTS.contains(&ext(&e.name).as_str())
            && let Some(t) = dev.thumbnail(&e.path, thumbs::SIZE)
            && let Ok(img) = image::load_from_memory(&t.bytes)
        {
            return Some(hashes(&img, t.width, t.height, ai));
        }
    }
    let native = (dev.kind() == "pc").then(|| crate::platform::native(&e.path));
    let data = match &native {
        // ffmpeg reads the computer's HEIF itself.
        Some(_) if HEIF.contains(&ext(&e.name).as_str()) => Vec::new(),
        _ => dev.read(&e.path).ok()?.0,
    };
    let (img, w, h) = decode(&e.name, &data, native.as_deref(), 256)?;
    Some(hashes(&img, w, h, ai))
}

/// The picture of `p` (found under `dev`) decoded and upright, `short` pixels or more on its
/// short side where the file has them (a JPEG's is decoded at the smallest scale that does):
/// for `ai::confirm`, which lines pictures up finer than a hash does.
#[cfg_attr(not(feature = "ai"), allow(dead_code))]
fn picture(dev: &Device, p: &Picture, short: u16) -> Option<DynamicImage> {
    // `scale` makes the long side at least this; the short one is what's wanted.
    let (w, h) = (p.w.max(1), p.h.max(1));
    let at = (short as u32 * w.max(h) / w.min(h)).min(u16::MAX as u32) as u16;
    if crate::raw::is_raw(&p.name) {
        return raw(dev, &p.path, p.size, at).map(|d| d.0);
    }
    if p.size > MAX_SOURCE {
        return None;
    }
    let native = (dev.kind() == "pc").then(|| crate::platform::native(&p.path));
    let data = match &native {
        Some(_) if HEIF.contains(&ext(&p.name).as_str()) => Vec::new(),
        _ => dev.read(&p.path).ok()?.0,
    };
    decode(&p.name, &data, native.as_deref(), at).map(|d| d.0)
}

/// Hashes already made, in SQLite beside the thumbnails: safe to delete.
struct Cache(Connection);

impl Cache {
    fn open(file: &Path) -> Option<Cache> {
        if let Some(dir) = file.parent() {
            std::fs::create_dir_all(dir).ok()?;
        }
        let c = Connection::open(file).ok()?;
        // A cache from before the finer hash: its rows are of no use now (HOW).
        if c.prepare("SELECT detail FROM pictures LIMIT 0").is_err() {
            let _ = c.execute_batch("DROP TABLE IF EXISTS pictures");
        }
        // One from before the AI model: its hashes still count.
        if c.prepare("SELECT emb FROM pictures LIMIT 0").is_err() {
            let _ = c.execute_batch(
                "ALTER TABLE pictures ADD COLUMN emb BLOB;
                 ALTER TABLE pictures ADD COLUMN emb_how TEXT;",
            );
        }
        c.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             CREATE TABLE IF NOT EXISTS pictures (
                 src TEXT NOT NULL, path TEXT NOT NULL, size INTEGER NOT NULL,
                 mtime INTEGER NOT NULL, w INTEGER NOT NULL, h INTEGER NOT NULL,
                 phash INTEGER NOT NULL, detail BLOB NOT NULL, how TEXT NOT NULL,
                 used INTEGER NOT NULL, emb BLOB, emb_how TEXT,
                 PRIMARY KEY (src, path));
             CREATE INDEX IF NOT EXISTS pictures_used ON pictures (used);",
        )
        .ok()?;
        Some(Cache(c))
    }

    /// The hash kept for this file as it is now, and the AI model's vector for it (packed,
    /// `ai::pack`) when there is one.
    fn get(&self, src: &str, e: &Entry, ai: Option<Model>) -> Option<(Seen, Option<Vec<u8>>)> {
        self.0
            .query_row(
                "SELECT phash, detail, w, h, CASE WHEN emb_how = ?6 THEN emb END FROM pictures
                 WHERE src = ?1 AND path = ?2 AND size = ?3 AND mtime = ?4 AND how = ?5",
                params![src, e.path, e.size as i64, e.mtime, HOW, ai.map(Model::how)],
                |r| {
                    Ok((
                        r.get::<_, i64>(0)? as u64,
                        r.get::<_, Vec<u8>>(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get::<_, Option<Vec<u8>>>(4)?,
                    ))
                },
            )
            .optional()
            .ok()
            .flatten()
            .and_then(|(hash, d, w, h, emb)| Some(((hash, unpack(&d)?, w, h), emb)))
    }

    /// Keeps these hashes (and vectors, packed), and marks those `used` (by src and path) as
    /// used now, in one write.
    fn put(
        &mut self,
        made: &[(String, Entry, Seen, Option<Vec<u8>>)],
        ai: Option<Model>,
        used: &[(String, String)],
    ) {
        let now = chrono_secs();
        let Ok(tx) = self.0.transaction() else { return };
        {
            let Ok(mut put) = tx.prepare_cached(
                "INSERT OR REPLACE INTO pictures
                 (src, path, size, mtime, w, h, phash, detail, how, used, emb, emb_how)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            ) else {
                return;
            };
            for (src, e, (hash, fine, w, h), emb) in made {
                let _ = put.execute(params![
                    src,
                    e.path,
                    e.size as i64,
                    e.mtime,
                    w,
                    h,
                    *hash as i64,
                    pack(fine),
                    HOW,
                    now,
                    emb,
                    emb.as_ref().and(ai).map(Model::how)
                ]);
            }
            let Ok(mut touch) =
                tx.prepare_cached("UPDATE pictures SET used = ?3 WHERE src = ?1 AND path = ?2")
            else {
                return;
            };
            for (src, path) in used {
                let _ = touch.execute(params![src, path, now]);
            }
        }
        let _ = tx.commit();
    }

    /// Drops the rows of files under `dir` on `src` that a full look at it didn't see.
    fn forget_gone(&mut self, src: &str, dir: &str, seen: &HashSet<String>) {
        let inside = format!("{}/", dir.trim_end_matches('/'));
        let end = format!("{}0", dir.trim_end_matches('/'));
        let gone: Vec<String> = {
            let Ok(mut q) = self
                .0
                .prepare("SELECT path FROM pictures WHERE src = ?1 AND path >= ?2 AND path < ?3")
            else {
                return;
            };
            let Ok(rows) = q.query_map(params![src, inside, end], |r| r.get::<_, String>(0)) else {
                return;
            };
            rows.flatten().filter(|p| !seen.contains(p)).collect()
        };
        let Ok(tx) = self.0.transaction() else { return };
        for p in &gone {
            let _ = tx.execute(
                "DELETE FROM pictures WHERE src = ?1 AND path = ?2",
                params![src, p],
            );
        }
        let _ = tx.commit();
    }

    /// Past CACHE_ROWS rows, drops the least recently used down to 80% of it.
    fn trim(&self) {
        let rows: i64 = self
            .0
            .query_row("SELECT COUNT(*) FROM pictures", [], |r| r.get(0))
            .unwrap_or(0);
        if rows > CACHE_ROWS {
            let _ = self.0.execute(
                "DELETE FROM pictures WHERE rowid IN
                 (SELECT rowid FROM pictures ORDER BY used LIMIT ?1)",
                [rows - CACHE_ROWS / 10 * 8],
            );
        }
    }
}

/// A finer hash as the cache keeps it: 32 bytes, little-endian.
fn pack(d: &[u64; 4]) -> Vec<u8> {
    d.iter().flat_map(|x| x.to_le_bytes()).collect()
}

fn unpack(b: &[u8]) -> Option<[u64; 4]> {
    let (words, []) = b.as_chunks::<8>() else {
        return None;
    };
    let [a, b, c, d] = words else { return None };
    Some([a, b, c, d].map(|w| u64::from_le_bytes(*w)))
}

/// Seconds a file's modified time must be older than the search for its hash to be kept: two,
/// the resolution of FAT's.
const SETTLED: i64 = 2;

fn chrono_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// Where the hashes are kept.
pub fn cache_file() -> PathBuf {
    if crate::platform::TESTING {
        return std::env::temp_dir().join("ferry-test-similar.sqlite");
    }
    dirs::cache_dir()
        .unwrap_or_else(|| PathBuf::from("/tmp"))
        .join("ferry-files/similar.sqlite")
}

/// The pictures under the computer's folder `dir`, from fsd's index when it has all of it: no
/// walk of the folder. None when it can't say, for the caller to walk it.
#[cfg(feature = "fsd")]
fn from_index(dir: &str, hidden: bool, max: usize) -> Option<(Vec<Entry>, bool)> {
    let exts: Vec<&str> = EXTS
        .iter()
        .chain(crate::raw::EXTS)
        .chain(if crate::preview::media::ffmpeg::available() {
            HEIF
        } else {
            &[]
        })
        .copied()
        .collect();
    let text = format!("file: ext:{} size:>={}", exts.join(";"), MIN_SIZE);
    let keep = |e: &Entry| !e.dir && e.size >= MIN_SIZE && is_picture(&e.name);
    let u = crate::fsd::find_under(
        dir,
        &text,
        hidden,
        keep,
        max,
        std::time::Duration::from_secs(60),
    )?;
    Some((u.entries, u.complete))
}

#[cfg(not(feature = "fsd"))]
fn from_index(_: &str, _: bool, _: usize) -> Option<(Vec<Entry>, bool)> {
    None
}

/// Every picture under `dir` on `dev`, walked, up to `max`; and whether that was all of them.
fn walk(
    dev: &Device,
    dir: &str,
    hidden: bool,
    max: usize,
    stop: &AtomicBool,
    emit: &impl Fn(String),
) -> (Vec<Entry>, bool) {
    use rayon::prelude::*;
    let mut out = Vec::new();
    let mut queue = std::collections::VecDeque::from([dir.to_string()]);
    let mut told = 0;
    // The computer's folders are listed several at once, and looked at in their order; another
    // device takes one thing at a time.
    let together = dev.kind() == "pc" && !crate::inside::is_inside(dir);
    let list = |d: &String| match stop.load(Ordering::Relaxed) {
        true => None,
        false => dev.listdir(d).ok(),
    };
    let mut listed = std::collections::VecDeque::new();
    loop {
        if stop.load(Ordering::Relaxed) || out.len() >= max {
            // Nothing left to look in: that was all of them.
            let all = listed.is_empty() && queue.is_empty();
            return (out, all);
        }
        if listed.is_empty() {
            let some = if together { queue.len().min(64) } else { 1 };
            let next: Vec<String> = queue.drain(..some.min(queue.len())).collect();
            if next.is_empty() {
                break;
            }
            listed.extend(match next.len() {
                1 => next.iter().map(list).collect::<Vec<_>>(),
                _ => next.par_iter().map(list).collect(),
            });
        }
        let Some(Some(items)) = listed.pop_front() else {
            continue;
        };
        for e in items {
            if !hidden && e.is_hidden() {
                continue;
            }
            if e.dir {
                queue.push_back(e.path.clone());
            } else if e.size >= MIN_SIZE && is_picture(&e.name) {
                out.push(e);
            }
        }
        if out.len() >= told + 500 {
            told = out.len();
            emit(format!("Looked at {told} pictures…"));
        }
    }
    (out, true)
}

/// Similar pictures under the folders `devs`, looking with the AI model `ai` too (when it's
/// downloaded): see the module's comment. `so_far` gets the groups found before the end, to show
/// while it goes on: the cached pictures', then more as pictures are read, then (when the AI
/// model looks) the hashes' alone before its pairs join them. Each is grouped by hash only and
/// isn't `complete`; the groups may still join, split or reorder.
pub fn find_similar(
    devs: &[(Arc<Device>, String)],
    hidden: bool,
    closeness: u32,
    ai: Option<Model>,
    stop: &AtomicBool,
    emit: impl Fn(String),
    so_far: impl Fn(Similar),
) -> Similar {
    find_with(
        devs,
        hidden,
        closeness,
        ai,
        &cache_file(),
        stop,
        emit,
        so_far,
    )
}

/// The least time between two of `find_with`'s groups so far; more when grouping takes long.
const SHOW_EVERY: std::time::Duration = std::time::Duration::from_secs(2);

fn listed(at: usize, e: &Entry, (hash, detail, w, h): Seen) -> Picture {
    Picture {
        at,
        path: e.path.clone(),
        name: e.name.clone(),
        size: e.size,
        mtime: e.mtime,
        w,
        h,
        hash,
        detail,
    }
}

/// `find_similar`, keeping its hashes in `cache` (tests and `examples/similar_bench.rs` use their
/// own).
#[allow(clippy::too_many_arguments)]
pub fn find_with(
    devs: &[(Arc<Device>, String)],
    hidden: bool,
    closeness: u32,
    ai: Option<Model>,
    cache: &Path,
    stop: &AtomicBool,
    emit: impl Fn(String),
    so_far: impl Fn(Similar),
) -> Similar {
    find_up_to(
        devs, hidden, closeness, ai, cache, stop, emit, so_far, MAX_FILES,
    )
}

/// `find_with`, looking at `max` pictures at most instead of the panel's 200,000: for
/// `examples/drive_bench.rs`, which times a whole drive.
#[doc(hidden)]
#[allow(clippy::too_many_arguments)]
pub fn find_up_to(
    devs: &[(Arc<Device>, String)],
    hidden: bool,
    closeness: u32,
    ai: Option<Model>,
    cache: &Path,
    stop: &AtomicBool,
    emit: impl Fn(String),
    so_far: impl Fn(Similar),
    max: usize,
) -> Similar {
    let mut report = Similar {
        complete: true,
        ..Default::default()
    };
    let mut cache = Cache::open(cache);
    // Before any file is looked at: one modified within `SETTLED` of this may change again within
    // its modified time's resolution, unseen, so its hash isn't kept.
    let started = chrono_secs();
    // Every picture: (folder index, entry), each file once.
    let mut todo: Vec<(usize, Entry)> = Vec::new();
    let mut seen_files = HashSet::new();
    // The folders looked at whole, for forgetting the cache's rows of files gone from them.
    let mut whole: Vec<(usize, HashSet<String>)> = Vec::new();
    for (at, (dev, dir)) in devs.iter().enumerate() {
        let room = max.saturating_sub(todo.len());
        let indexed = if dev.kind() == "pc" {
            emit("Asking Ferry Service for the pictures…".into());
            from_index(dir, hidden, room)
        } else {
            None
        };
        let (found, all) = indexed.unwrap_or_else(|| walk(dev, dir, hidden, room, stop, &emit));
        report.complete &= all;
        if all {
            whole.push((at, found.iter().map(|e| e.path.clone()).collect()));
        }
        for e in found {
            // One file reached by two paths isn't a copy of itself (see `dupes::one_path_each`).
            let id = if dev.kind() == "pc" {
                crate::platform::file_id(&crate::platform::native(&e.path))
                    .map(|id| format!("{id:?}"))
            } else {
                None
            };
            let id = id.unwrap_or_else(|| format!("{}\n{}", dev.key(), e.path));
            if seen_files.insert(id) {
                todo.push((at, e));
            }
        }
    }
    report.files = todo.len() as u32;
    let srcs: Vec<String> = devs.iter().map(|(d, _)| d.key()).collect();
    let pc: Vec<bool> = devs.iter().map(|(d, _)| d.kind() == "pc").collect();
    let files = report.files;
    // The groups by hash of the pictures known so far, with how long they took to make.
    let partial = |pictures: Vec<Picture>, read: u32, unread: u32| {
        let t = std::time::Instant::now();
        let groups = regroup_with(&pc, &pictures, closeness, &[], None);
        so_far(Similar {
            pictures,
            groups,
            files,
            read,
            unread,
            ..Default::default()
        });
        t.elapsed()
    };
    let known = |hashes: &[Option<Seen>]| -> Vec<Picture> {
        todo.iter()
            .zip(hashes)
            .filter_map(|((at, e), h)| Some(listed(*at, e, (*h)?)))
            .collect()
    };

    let model = match ai {
        Some(m) if !todo.is_empty() && !stop.load(Ordering::Relaxed) => {
            emit("Loading the AI model…".into());
            ai::Embedder::load(m)
                .map_err(|e| report.ai_problem = Some(e))
                .ok()
                .map(|e| (m, e))
        }
        _ => None,
    };
    let looking = model.as_ref().map(|(m, _)| *m);
    let ai = looking.is_some();

    // The cache's hashes and vectors first; what's left is read.
    let cached: Vec<Option<(Seen, Option<Vec<u8>>)>> = todo
        .iter()
        .map(|(at, e)| cache.as_ref().and_then(|c| c.get(&srcs[*at], e, looking)))
        .collect();
    let mut hashes: Vec<Option<Seen>> = cached.iter().map(|c| c.as_ref().map(|c| c.0)).collect();
    let mut vectors: Vec<Option<Vec<f32>>> = cached
        .iter()
        .map(|c| ai::unpack(c.as_ref()?.1.as_deref()?, looking?.dim()))
        .collect();
    drop(cached);
    let wanted = |i: usize| hashes[i].is_none() || ai && vectors[i].is_none();
    let used: Vec<(String, String)> = (0..todo.len())
        .filter(|&i| !wanted(i))
        .map(|i| (srcs[todo[i].0].clone(), todo[i].1.path.clone()))
        .collect();
    let (here, there): (Vec<usize>, Vec<usize>) = (0..todo.len())
        .filter(|&i| wanted(i))
        .partition(|&i| devs[todo[i].0].0.kind() == "pc");
    let n = here.len() + there.len();
    // The cached pictures' groups, while the rest are read.
    let mut shown = std::time::Instant::now();
    let mut gap = SHOW_EVERY;
    if n > 0 && n < todo.len() && !stop.load(Ordering::Relaxed) {
        emit("Grouping the pictures seen before…".into());
        gap = gap.max(partial(known(&hashes), 0, 0) * 4);
        shown = std::time::Instant::now();
    }
    if n > 0 {
        emit(format!("Reading pictures: 0 of {n}…"));
    }
    let (mut read, mut unread) = (0u32, 0u32);
    // The model's inputs, a batch at a time, as the pictures are read.
    let mut batch: Vec<(usize, Vec<f32>)> = Vec::new();
    let mut problem = None;
    let mut run = |batch: &mut Vec<(usize, Vec<f32>)>, vectors: &mut Vec<Option<Vec<f32>>>| {
        let (Some((_, m)), None) = (&model, &problem) else {
            batch.clear();
            return;
        };
        let inputs: Vec<Vec<f32>> = batch.iter_mut().map(|(_, x)| std::mem::take(x)).collect();
        match m.embed(&inputs) {
            Ok(out) => {
                for ((i, _), v) in batch.iter().zip(out) {
                    vectors[*i] = Some(v);
                }
            }
            Err(e) => problem = Some(e),
        }
        batch.clear();
    };
    let made = read_all(
        devs,
        &srcs,
        &todo,
        &here,
        &there,
        looking,
        stop,
        |done, i, h| {
            if done % 25 == 0 || done == n {
                emit(format!("Reading pictures: {done} of {n}…"));
            }
            hashes[i] = h;
            read += 1;
            unread += h.is_none() as u32;
            // Grouping takes time from reading: at most a fifth of it.
            if done < n && shown.elapsed() >= gap && !stop.load(Ordering::Relaxed) {
                gap = SHOW_EVERY.max(partial(known(&hashes), read, unread) * 4);
                shown = std::time::Instant::now();
            }
        },
        |i, x| match x {
            Ai::Input(input) => {
                batch.push((i, input));
                if batch.len() >= ai::BATCH && !stop.load(Ordering::Relaxed) {
                    run(&mut batch, &mut vectors);
                }
            }
            Ai::Vector(v) => vectors[i] = Some(v),
        },
    );
    if !stop.load(Ordering::Relaxed) {
        run(&mut batch, &mut vectors);
    }
    report.ai_problem = report.ai_problem.take().or(problem);
    let mut to_keep = Vec::new();
    for (i, h) in made {
        report.read += 1;
        report.unread += h.is_none() as u32;
        hashes[i] = h;
        if let Some(seen) = h {
            let (at, e) = &todo[i];
            let packed = vectors[i].as_deref().map(ai::pack);
            report.embedded += packed.is_some() as u32;
            if e.mtime <= started - SETTLED {
                to_keep.push((srcs[*at].clone(), e.clone(), seen, packed));
            }
        }
    }
    if stop.load(Ordering::Relaxed) {
        report.complete = false;
    }
    if let Some(c) = cache.as_mut() {
        c.put(&to_keep, looking, &used);
        if !stop.load(Ordering::Relaxed) {
            for (at, seen) in &whole {
                c.forget_gone(&srcs[*at], &devs[*at].1, seen);
            }
        }
        c.trim();
    }
    // The vectors of the pictures kept, one after another, and whose they are.
    let mut flat = Vec::new();
    let mut whose = Vec::new();
    for (((at, e), h), v) in todo.iter().zip(&hashes).zip(vectors) {
        if let Some(seen) = *h {
            if let Some(v) = v {
                flat.extend(v);
                whose.push(report.pictures.len() as u32);
            }
            report.pictures.push(listed(*at, e, seen));
        }
    }
    if let (Some((which, m)), None, false) =
        (&model, &report.ai_problem, stop.load(Ordering::Relaxed))
    {
        // The hashes' groups, while the AI model compares.
        emit("Grouping…".into());
        partial(report.pictures.clone(), report.read, report.unread);
        emit("Comparing pictures…".into());
        match m.pairs(&flat, likeness(*which).min) {
            Ok(pairs) => {
                report.looks = pairs
                    .into_iter()
                    .map(|(a, b, s)| (whose[a as usize], whose[b as usize], s))
                    .collect();
                report.ai_looked = (whose.len() == report.pictures.len()).then_some(*which);
            }
            Err(e) => report.ai_problem = Some(e),
        }
    }
    let alike = report.ai_looked.map(|m| likeness(m).alike);
    emit("Grouping…".into());
    report.groups = regroup_with(&pc, &report.pictures, closeness, &report.looks, alike);
    report
}

/// Hashes the pictures `here` (the computer's, on every core) and `there` (other devices', one
/// at a time beside them), as (index into `todo`, hash): None for one that couldn't be read.
/// `done` hears how many are done after each, and that one's index and hash; `input` gets, with
/// the AI model `ai`, each one's input for it or the vector its server made, on this thread.
#[allow(clippy::too_many_arguments)]
fn read_all(
    devs: &[(Arc<Device>, String)],
    srcs: &[String],
    todo: &[(usize, Entry)],
    here: &[usize],
    there: &[usize],
    ai: Option<Model>,
    stop: &AtomicBool,
    mut done: impl FnMut(usize, usize, Option<Seen>),
    mut input: impl FnMut(usize, Ai),
) -> Vec<(usize, Option<Seen>)> {
    let hash = |i: usize| {
        let (at, e) = &todo[i];
        (i, hash_of(&devs[*at].0, &srcs[*at], e, ai.is_some()))
    };
    // Decoding is the work: a core each, but not so many that big photos fill the memory.
    let threads = std::thread::available_parallelism()
        .map_or(4, |n| n.get())
        .clamp(1, 8);
    let (tx, rx) = std::sync::mpsc::sync_channel(64);
    let next = AtomicUsize::new(0);
    let mut out = Vec::with_capacity(here.len() + there.len());
    std::thread::scope(|s| {
        for _ in 0..threads.min(here.len()) {
            let (tx, next, hash) = (tx.clone(), &next, &hash);
            s.spawn(move || {
                while let Some(&i) = here.get(next.fetch_add(1, Ordering::Relaxed)) {
                    if stop.load(Ordering::Relaxed) || tx.send(hash(i)).is_err() {
                        break;
                    }
                }
            });
        }
        if !there.is_empty() {
            let (tx, hash) = (tx.clone(), &hash);
            s.spawn(move || {
                let rest = hashed_there(devs, todo, there, ai, stop, |r| tx.send(r).is_ok());
                for &i in &rest {
                    if stop.load(Ordering::Relaxed) || tx.send(hash(i)).is_err() {
                        break;
                    }
                }
            });
        }
        drop(tx);
        for (i, r) in rx {
            let seen = r.map(|(seen, x)| {
                if let Some(x) = x {
                    input(i, x);
                }
                seen
            });
            out.push((i, seen));
            done(out.len(), i, seen);
        }
    });
    out
}

/// Pictures asked for at once from a device that hashes them itself.
const ASKED: usize = 256;

/// The pictures `there` (on other devices) that their devices hash themselves, given to `send`
/// as the answers come, with the AI model `ai`'s vectors; what's left, to be read, is returned:
/// those of a device that can't, those it couldn't hash (or, with `ai`, give a vector of: fsd
/// without the model), those changed since they were listed, and HEIF, which fsd doesn't decode.
fn hashed_there(
    devs: &[(Arc<Device>, String)],
    todo: &[(usize, Entry)],
    there: &[usize],
    ai: Option<Model>,
    stop: &AtomicBool,
    mut send: impl FnMut((usize, Option<Read>)) -> bool,
) -> Vec<usize> {
    let mut rest = Vec::new();
    let mut by_device: std::collections::BTreeMap<usize, Vec<usize>> = Default::default();
    for &i in there {
        let (at, e) = &todo[i];
        if HEIF.contains(&ext(&e.name).as_str())
            || e.size > MAX_SOURCE && !crate::raw::is_raw(&e.name)
        {
            rest.push(i);
        } else {
            by_device.entry(*at).or_default().push(i);
        }
    }
    for (at, mine) in by_device {
        let dev = &devs[at].0;
        let mut chunks = mine.chunks(ASKED);
        for chunk in chunks.by_ref() {
            if stop.load(Ordering::Relaxed) {
                rest.extend(chunk);
                continue;
            }
            let paths: Vec<String> = chunk.iter().map(|&i| todo[i].1.path.clone()).collect();
            let mut left: std::collections::HashMap<&str, usize> = chunk
                .iter()
                .map(|&i| (todo[i].1.path.as_str(), i))
                .collect();
            let mut going = true;
            let asked = dev.picture_hashes(&paths, ai, &mut |h| {
                let Some(&i) = left.get(h.path.as_str()) else {
                    return true;
                };
                let e = &todo[i].1;
                let vector = match ai {
                    Some(m) => match h.vector.as_deref().and_then(|v| ai::unpack(v, m.dim())) {
                        Some(v) => Some(Ai::Vector(v)),
                        None => return true,
                    },
                    None => None,
                };
                if let Some(x) = h.hashed.filter(|_| (h.size, h.mtime) == (e.size, e.mtime)) {
                    left.remove(h.path.as_str());
                    let seen = (x.phash, x.detail, x.width, x.height);
                    going = send((i, Some((seen, vector))));
                }
                going && !stop.load(Ordering::Relaxed)
            });
            rest.extend(left.into_values());
            if !going {
                return rest;
            }
            if !asked {
                // It can't: the rest of its pictures are read, without asking again.
                rest.extend(chunks.flatten());
                break;
            }
        }
    }
    rest
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Rgb, RgbImage};

    /// A RAW file is looked at through its embedded preview: hashed small, with its upright size,
    /// and decoded bigger for "Same photo".
    #[test]
    fn a_raw_file_is_hashed_from_its_preview() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.arw");
        crate::preview::thumbs::tests::raw_file(&file);
        let dev = Device::new(Box::new(crate::local::Local));
        let path = crate::platform::app_path(&file);
        let size = std::fs::metadata(&file).unwrap().len();
        assert!(is_picture("a.ARW"));
        let (img, w, h) = raw(&dev, &path, size, 64).unwrap();
        assert_eq!((w, h), (300, 400));
        assert!(
            img.width() < 300 && img.height() > img.width(),
            "decoded small and upright"
        );
        let (img, ..) = raw(&dev, &path, size, 400).unwrap();
        assert_eq!((img.width(), img.height()), (300, 400));
    }

    /// A server that makes thumbnails where it is (fsd's gRPC) and whose files can't be read:
    /// a picture there is hashed from its thumbnail, with the size the server names.
    #[test]
    fn a_servers_picture_is_hashed_from_the_thumbnail_it_makes() {
        use crate::device::{Result, SmallPicture, Transport, err};
        struct Shrinks(Vec<u8>);
        impl Transport for Shrinks {
            fn kind(&self) -> &'static str {
                "fsd"
            }
            fn label(&self) -> String {
                "nas".into()
            }
            fn default_dir(&self) -> String {
                "/".into()
            }
            fn quick_dirs(&self) -> Vec<(String, String)> {
                vec![]
            }
            fn listdir(&self, _: &str) -> Result<Vec<Entry>> {
                Ok(vec![])
            }
            fn stat(&self, _: &str) -> Result<Option<Entry>> {
                Ok(None)
            }
            fn read(&self, _: &str) -> Result<(Vec<u8>, String)> {
                err("the whole photo was read")
            }
            fn read_range(&self, _: &str, _: u64, _: u64) -> Result<Vec<u8>> {
                err("the photo was read")
            }
            fn version(&self, _: &str) -> Result<Option<String>> {
                Ok(None)
            }
            fn replace(&self, _: &str, _: &[u8], _: bool) -> Result<String> {
                err("read only")
            }
            fn delete(&self, _: &str, _: bool) -> Result<()> {
                err("read only")
            }
            fn make_dir(&self, _: &str) -> Result<()> {
                err("read only")
            }
            fn rename(&self, _: &str, _: &str) -> Result<()> {
                err("read only")
            }
            fn thumbnail(&self, path: &str, side: u32) -> Option<SmallPicture> {
                (path.ends_with(".jpg") && side == thumbs::SIZE).then(|| SmallPicture {
                    bytes: self.0.clone(),
                    png: false,
                    width: 4000,
                    height: 2000,
                })
            }
        }
        let mut jpeg = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgb8(picture(256, 128, 1))
            .write_to(&mut jpeg, image::ImageFormat::Jpeg)
            .unwrap();
        let dev = Device::new(Box::new(Shrinks(jpeg.into_inner())));
        let e = |name: &str| Entry {
            name: name.into(),
            path: format!("/photos/{name}"),
            dir: false,
            size: 5 << 20,
            mtime: 1,
            hidden: false,
        };
        let src = format!("test-shrinks-{}", std::process::id());
        let ((hash, _, w, h), embedding) = hash_of(&dev, &src, &e("a.jpg"), false).unwrap();
        assert_eq!((w, h, embedding), (4000, 2000, None));
        let g = gray(&image::DynamicImage::ImageRgb8(picture(256, 128, 1)));
        assert!(distance(hash, phash(&g)) <= 2, "the thumbnail's hash");
        // One it can't make small is read, which this server refuses.
        assert!(hash_of(&dev, &src, &e("b.png"), false).is_none());
    }

    /// A server that hashes its pictures itself (fsd's gRPC) and whose files can't be read: its
    /// copies are found from its hashes alone, one changed since it was listed or one it couldn't
    /// hash is read instead, and a second search asks only for what the cache lacks.
    #[test]
    fn a_servers_pictures_are_hashed_where_they_are() {
        use crate::device::{PictureHash, Result, Transport, err};
        use fs_protocol::pictures::Hashed;
        use std::sync::Mutex;
        /// The paths it was asked to hash.
        struct Hashes(Arc<Mutex<Vec<String>>>);
        impl Transport for Hashes {
            fn kind(&self) -> &'static str {
                "fsd"
            }
            fn label(&self) -> String {
                format!("hashes-{}", std::process::id())
            }
            fn default_dir(&self) -> String {
                "/".into()
            }
            fn quick_dirs(&self) -> Vec<(String, String)> {
                vec![]
            }
            fn listdir(&self, path: &str) -> Result<Vec<Entry>> {
                if path != "/photos" {
                    return err("no such folder");
                }
                Ok(["a.jpg", "b.jpg", "c.jpg", "d.jpg"]
                    .iter()
                    .map(|n| Entry {
                        name: n.to_string(),
                        path: format!("/photos/{n}"),
                        dir: false,
                        size: 2 << 20,
                        mtime: 7,
                        hidden: false,
                    })
                    .collect())
            }
            fn stat(&self, _: &str) -> Result<Option<Entry>> {
                Ok(None)
            }
            fn read(&self, _: &str) -> Result<(Vec<u8>, String)> {
                err("the whole photo was read")
            }
            fn read_range(&self, _: &str, _: u64, _: u64) -> Result<Vec<u8>> {
                err("the photo was read")
            }
            fn version(&self, _: &str) -> Result<Option<String>> {
                Ok(None)
            }
            fn replace(&self, _: &str, _: &[u8], _: bool) -> Result<String> {
                err("read only")
            }
            fn delete(&self, _: &str, _: bool) -> Result<()> {
                err("read only")
            }
            fn make_dir(&self, _: &str) -> Result<()> {
                err("read only")
            }
            fn rename(&self, _: &str, _: &str) -> Result<()> {
                err("read only")
            }
            fn picture_hashes(
                &self,
                paths: &[String],
                model: Option<Model>,
                got: &mut dyn FnMut(PictureHash) -> bool,
            ) -> bool {
                self.0.lock().unwrap().extend(paths.iter().cloned());
                for p in paths {
                    let copy = Hashed {
                        phash: 0x0123_4567_89ab_cdef,
                        detail: [1, 2, 3, 4],
                        width: 4000,
                        height: 3000,
                    };
                    let (mtime, hashed) = match p.rsplit('/').next() {
                        Some("a.jpg" | "b.jpg") => (7, Some(copy)),
                        // Changed since it was listed.
                        Some("c.jpg") => (8, Some(copy)),
                        _ => (7, None),
                    };
                    // a.jpg's vector, b.jpg's one of the wrong model.
                    let vector = model.and_then(|m| match p.rsplit('/').next() {
                        Some("a.jpg") => Some(vec![0x3c; 2 * m.dim()]),
                        Some("b.jpg") => Some(vec![0x3c; 2 * m.dim() - 2]),
                        _ => None,
                    });
                    got(PictureHash {
                        path: p.clone(),
                        size: 2 << 20,
                        mtime,
                        hashed,
                        vector,
                    });
                }
                true
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("similar.sqlite");
        let asked = Arc::new(Mutex::new(Vec::new()));
        let server = Arc::new(Device::new(Box::new(Hashes(asked.clone()))));
        let devs = [(server, "/photos".to_string())];
        let stop = AtomicBool::new(false);
        let r = find_with(
            &devs,
            false,
            DEFAULT_CLOSENESS,
            None,
            &cache,
            &stop,
            |_| {},
            |_| {},
        );
        assert_eq!((r.files, r.read, r.unread), (4, 4, 2));
        let names: Vec<Vec<&str>> = r
            .groups
            .iter()
            .map(|g| {
                let mut g: Vec<&str> = g.iter().map(|&i| r.pictures[i].name.as_str()).collect();
                g.sort();
                g
            })
            .collect();
        assert_eq!(names, [["a.jpg", "b.jpg"]]);
        let a = r.pictures.iter().find(|p| p.name == "a.jpg").unwrap();
        assert_eq!((a.w, a.h), (4000, 3000));

        // Again: the two it hashed come from the cache; the two read (and unreadable) are asked
        // for again, as they might be readable now.
        asked.lock().unwrap().clear();
        let again = find_with(
            &devs,
            false,
            DEFAULT_CLOSENESS,
            None,
            &cache,
            &stop,
            |_| {},
            |_| {},
        );
        assert_eq!(again.groups.len(), 1);
        let mut now = asked.lock().unwrap().clone();
        now.sort();
        assert_eq!(now, ["/photos/c.jpg", "/photos/d.jpg"]);

        // With the AI model, a picture is taken from the server only with its vector: one
        // without (or not this model's) is read and its vector made here.
        #[cfg(feature = "ai")]
        {
            let todo: Vec<(usize, Entry)> = devs[0]
                .0
                .listdir("/photos")
                .unwrap()
                .into_iter()
                .map(|e| (0, e))
                .collect();
            let mut sent = Vec::new();
            let mut rest = hashed_there(
                &devs,
                &todo,
                &[0, 1, 2, 3],
                Some(Model::Small),
                &stop,
                |r| {
                    sent.push(r);
                    true
                },
            );
            rest.sort();
            assert_eq!(rest, [1, 2, 3]);
            assert_eq!(sent.len(), 1);
            let (i, Some((seen, Some(Ai::Vector(v))))) = &sent[0] else {
                panic!("no vector: {:?}", sent[0]);
            };
            assert_eq!((*i, seen.2, v.len()), (0, 4000, Model::Small.dim()));
        }
    }

    /// A photo-like picture made here: a gradient with a disc, a bar and a ring, `seed` moving
    /// them about.
    fn picture(w: u32, h: u32, seed: u32) -> RgbImage {
        RgbImage::from_fn(w, h, |x, y| {
            let (fx, fy) = (x as f64 / w as f64, y as f64 / h as f64);
            let s = seed as f64;
            let mut c = [
                (60.0 + 150.0 * fx) as u8,
                (40.0 + 120.0 * fy) as u8,
                (200.0 - 100.0 * fx * fy) as u8,
            ];
            let (dx, dy) = (fx - 0.65 + 0.3 * (s * 1.7).sin(), fy - 0.35);
            if dx * dx + dy * dy < 0.02 {
                c = [240, 230, 90];
            }
            if (0.7..0.8).contains(&fy) && (0.1 + 0.05 * s % 0.3..0.5).contains(&fx) {
                c = [20, 30, 40];
            }
            let (rx, ry) = (fx - 0.3, fy - 0.6 + 0.2 * (s * 0.9).cos());
            let r = (rx * rx + ry * ry).sqrt();
            if (0.08..0.11).contains(&r) {
                c = [200, 40, 50];
            }
            Rgb(c)
        })
    }

    fn jpeg(img: &RgbImage, quality: u8) -> Vec<u8> {
        let mut out = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, quality)
            .encode_image(img)
            .unwrap();
        out
    }

    #[test]
    fn copies_are_grouped_and_others_are_not_and_a_second_search_reads_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("pictures");
        std::fs::create_dir_all(root.join("sub")).unwrap();
        // Settled: a picture modified just before a search isn't kept (`SETTLED`).
        let w = |name: &str, data: &[u8]| {
            std::fs::write(root.join(name), data).unwrap();
            std::fs::File::options()
                .write(true)
                .open(root.join(name))
                .unwrap()
                .set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(60))
                .unwrap();
        };
        let orig = picture(1200, 900, 1);
        w("original.jpg", &jpeg(&orig, 92));
        let half = image::imageops::resize(&orig, 600, 450, image::imageops::FilterType::Triangle);
        w("sub/half.jpg", &jpeg(&half, 90));
        w("worse.jpg", &jpeg(&orig, 50));
        let mut png = Vec::new();
        orig.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        w("copy.png", &png);
        let mut bright = orig.clone();
        bright
            .pixels_mut()
            .for_each(|p| p.0 = p.0.map(|v| (v as f64 * 1.15).min(255.0) as u8));
        w("brighter.jpg", &jpeg(&bright, 90));
        // Not copies: another picture, and the first mirrored (stage 1 doesn't see that).
        w("other.jpg", &jpeg(&picture(1200, 900, 4), 90));
        let mirrored = image::imageops::flip_horizontal(&orig);
        w("mirrored.jpg", &jpeg(&mirrored, 90));
        // Too small to look at, and not a picture.
        w("tiny.png", &[0x89, b'P', b'N', b'G']);
        w("notes.txt", &[b'x'; 20_000]);

        let devs = [(
            Arc::new(Device::new(Box::new(crate::local::Local))),
            crate::platform::app_path(&root),
        )];
        let cache = dir.path().join("similar.sqlite");
        let stop = AtomicBool::new(false);
        let r = find_with(
            &devs,
            false,
            DEFAULT_CLOSENESS,
            None,
            &cache,
            &stop,
            |_| {},
            |_| {},
        );
        assert!(r.complete);
        assert_eq!((r.files, r.read, r.unread), (7, 7, 0));
        let names = |r: &Similar| -> Vec<Vec<String>> {
            r.groups
                .iter()
                .map(|g| g.iter().map(|&i| r.pictures[i].name.clone()).collect())
                .collect()
        };
        let got = names(&r);
        assert_eq!(got.len(), 1, "{got:?}");
        let mut g = got[0].clone();
        // The biggest, most bytes first: the PNG of the full picture.
        assert_eq!(g[0], "copy.png", "{got:?}");
        g.sort();
        assert_eq!(
            g,
            [
                "brighter.jpg",
                "copy.png",
                "half.jpg",
                "original.jpg",
                "worse.jpg"
            ],
            "{got:?}"
        );
        let first = &r.pictures[r.groups[0][0]];
        assert_eq!((first.w, first.h), (1200, 900));

        // Again: every hash from the cache, the same groups.
        let again = find_with(
            &devs,
            false,
            DEFAULT_CLOSENESS,
            None,
            &cache,
            &stop,
            |_| {},
            |_| {},
        );
        assert_eq!(again.read, 0);
        assert_eq!(names(&again), got);
        // A strict closeness leaves only the closest together.
        let strict = regroup(&[true], &again.pictures, 0);
        assert!(strict.iter().all(|g| g.len() < 5), "{strict:?}");

        // A file that changed is read again; one gone is dropped from the cache.
        std::fs::remove_file(root.join("worse.jpg")).unwrap();
        w("other.jpg", &jpeg(&picture(1200, 900, 6), 80));
        let search = || {
            find_with(
                &devs,
                false,
                DEFAULT_CLOSENESS,
                None,
                &cache,
                &stop,
                |_| {},
                |_| {},
            )
        };
        // The cached pictures' groups are shown while the new one is read.
        let shown = std::sync::Mutex::new(vec![]);
        let third = find_with(
            &devs,
            false,
            DEFAULT_CLOSENESS,
            None,
            &cache,
            &stop,
            |_| {},
            |s| shown.lock().unwrap().push(s),
        );
        assert_eq!((third.files, third.read), (6, 1));
        let shown = shown.into_inner().unwrap();
        let early = &shown[0];
        assert!(!early.complete);
        assert_eq!((early.files, early.read, early.pictures.len()), (6, 0, 5));
        assert_eq!(names(early).len(), 1, "{:?}", names(early));
        assert!(!names(early)[0].contains(&"other.jpg".to_string()));
        let rows = || -> i64 {
            let c = Cache::open(&cache).unwrap();
            c.0.query_row("SELECT COUNT(*) FROM pictures", [], |r| r.get(0))
                .unwrap()
        };
        assert_eq!(rows(), 6);

        // One modified just now may change again within the same second, unseen: read each time
        // until it has settled.
        std::fs::write(root.join("other.jpg"), jpeg(&picture(1200, 900, 7), 85)).unwrap();
        assert_eq!(search().read, 1);
        assert_eq!(search().read, 1);
    }

    /// With a model: `FERRY_AI_MODEL=/path/to/dinov2-small.safetensors cargo test -p
    /// ferry-core --features ai the_ai_model -- --ignored` (or dinov2-base's).
    #[cfg(feature = "ai")]
    #[test]
    #[ignore]
    fn the_ai_model_groups_crops_and_edits_the_hashes_miss() {
        assert!(
            std::env::var_os("FERRY_AI_MODEL").is_some(),
            "FERRY_AI_MODEL names the model's file"
        );
        let model = Model::of_file(&ai::model_file(Model::Small)).expect("a DINOv2 small or base");
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("pictures");
        std::fs::create_dir_all(&root).unwrap();
        // Settled, so the second search takes them from the cache (`SETTLED`).
        let w = |name: &str, img: &RgbImage| {
            std::fs::write(root.join(name), jpeg(img, 90)).unwrap();
            std::fs::File::options()
                .write(true)
                .open(root.join(name))
                .unwrap()
                .set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(60))
                .unwrap();
        };
        let orig = picture(1200, 900, 1);
        w("original.jpg", &orig);
        w(
            "crop.jpg",
            &image::imageops::crop_imm(&orig, 120, 90, 960, 720).to_image(),
        );
        w("mirrored.jpg", &image::imageops::flip_horizontal(&orig));
        let mut vivid = orig.clone();
        for p in vivid.pixels_mut() {
            let g = p.0.iter().map(|&v| v as f32).sum::<f32>() / 3.0;
            p.0 =
                p.0.map(|v| (g + (v as f32 - g) * 1.2).clamp(0.0, 255.0) as u8);
        }
        w("vivid.jpg", &vivid);
        let mut stamped = orig.clone();
        for (x, y, p) in stamped.enumerate_pixels_mut() {
            if (780..840).contains(&y) && (100..700).contains(&x) && (x / 9 + y / 13) % 3 != 0 {
                p.0 = [255, 255, 255];
            }
        }
        w("stamped.jpg", &stamped);
        // Another picture: stripes and checks, nothing like the first. (The first's scene with
        // its shapes moved, `picture(_, _, 4)`, is 0.93 alike to it: as a burst shot would be.)
        let other = RgbImage::from_fn(1200, 900, |x, y| {
            let on = (x / 60 + y / 60) % 2 == 0;
            Rgb(if y > 450 {
                [(x % 255) as u8, 30, 90]
            } else if on {
                [250, 250, 240]
            } else {
                [10, 120, 40]
            })
        });
        w("other.jpg", &other);

        let devs = [(
            Arc::new(Device::new(Box::new(crate::local::Local))),
            crate::platform::app_path(&root),
        )];
        let cache = dir.path().join("similar.sqlite");
        let stop = AtomicBool::new(false);
        let r = find_with(
            &devs,
            false,
            DEFAULT_CLOSENESS,
            Some(model),
            &cache,
            &stop,
            |_| {},
            |_| {},
        );
        assert_eq!(r.ai_problem, None);
        assert_eq!(r.ai_looked, Some(model));
        assert_eq!(r.embedded, 6);
        let name = |i: u32| r.pictures[i as usize].name.as_str();
        let looks: Vec<String> = r
            .looks
            .iter()
            .map(|&(a, b, s)| format!("{} {} {s:.3}", name(a), name(b)))
            .collect();
        let mut got: Vec<Vec<&str>> = r
            .groups
            .iter()
            .map(|g| {
                let mut g: Vec<&str> = g.iter().map(|&i| name(i as u32)).collect();
                g.sort();
                g
            })
            .collect();
        got.sort();
        // The stamp hides enough that each model sees it about as alike as the default (0.94
        // to small, 0.937 to base): it may join or not.
        got.iter_mut()
            .for_each(|g| g.retain(|&n| n != "stamped.jpg"));
        assert_eq!(
            got,
            [["crop.jpg", "mirrored.jpg", "original.jpg", "vivid.jpg"]],
            "{looks:#?}"
        );
        // The hashes alone don't see the crop or the mirror.
        let pc = [true];
        let by_hash = regroup(&pc, &r.pictures, DEFAULT_CLOSENESS);
        assert!(by_hash.iter().all(|g| g.len() < 5), "{by_hash:?}");

        // Stage 3: which of the AI's pairs are one photo. The stamp hides too much of the
        // original; the crop shows little of it, so to the crop it's one photo.
        let pairs = ai_pairs(
            &r.pictures,
            DEFAULT_CLOSENESS,
            &r.looks,
            likeness(model).same_from,
        );
        let (same, all) = same::confirm(&devs, &r.pictures, &pairs, model, &stop, |_| {}).unwrap();
        assert!(all);
        let mut same: Vec<String> = same
            .iter()
            .map(|&(a, b)| {
                let mut p = [name(a as u32), name(b as u32)];
                p.sort();
                p.join(" ")
            })
            .collect();
        same.sort();
        for want in ["crop.jpg original.jpg", "mirrored.jpg original.jpg"] {
            assert!(same.iter().any(|s| s == want), "{want}: {same:?}");
        }
        assert!(
            same.iter()
                .all(|s| s != "original.jpg stamped.jpg" && !s.contains("other")),
            "{same:?}"
        );

        // Again: every vector from the cache.
        let again = find_with(
            &devs,
            false,
            DEFAULT_CLOSENESS,
            Some(model),
            &cache,
            &stop,
            |_| {},
            |_| {},
        );
        assert_eq!((again.read, again.embedded), (0, 0));
        assert_eq!(again.groups.len(), 1);
    }

    #[test]
    fn a_broken_picture_is_counted_not_grouped() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("broken.jpg"), [0xffu8; 20_000]).unwrap();
        let devs = [(
            Arc::new(Device::new(Box::new(crate::local::Local))),
            crate::platform::app_path(dir.path()),
        )];
        let stop = AtomicBool::new(false);
        let cache = dir.path().join("c.sqlite");
        let r = find_with(
            &devs,
            false,
            DEFAULT_CLOSENESS,
            None,
            &cache,
            &stop,
            |_| {},
            |_| {},
        );
        assert_eq!((r.files, r.unread, r.pictures.len()), (1, 1, 0));
        assert!(r.groups.is_empty());
    }

    #[test]
    fn transparent_pictures_are_seen_on_white() {
        // Two icons, a disc and a bar, on a transparent background whose colour is black.
        let icon = |disc: bool| {
            image::RgbaImage::from_fn(256, 256, |x, y| {
                let (dx, dy) = (x as f64 - 128.0, y as f64 - 128.0);
                let on = if disc {
                    dx * dx + dy * dy < 60.0 * 60.0
                } else {
                    dy.abs() < 25.0 && dx.abs() < 110.0
                };
                image::Rgba(if on { [0, 0, 0, 255] } else { [0, 0, 0, 0] })
            })
        };
        let hash = |img| phash(&gray(&DynamicImage::ImageRgba8(img)));
        let (disc, bar) = (hash(icon(true)), hash(icon(false)));
        assert!(
            distance(disc, bar) > MAX_CLOSENESS,
            "{}",
            distance(disc, bar)
        );
        // Without the alpha, both would be black all over.
        let flat =
            |img: image::RgbaImage| phash(&gray(&DynamicImage::ImageRgba8(img).to_rgb8().into()));
        assert_eq!(flat(icon(true)), flat(icon(false)));
    }

    #[test]
    fn a_cache_from_before_the_finer_hash_is_started_again() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("similar.sqlite");
        let old = Connection::open(&file).unwrap();
        old.execute_batch(
            "CREATE TABLE pictures (
                 src TEXT NOT NULL, path TEXT NOT NULL, size INTEGER NOT NULL,
                 mtime INTEGER NOT NULL, w INTEGER NOT NULL, h INTEGER NOT NULL,
                 phash INTEGER NOT NULL, how TEXT NOT NULL, used INTEGER NOT NULL,
                 PRIMARY KEY (src, path));
             INSERT INTO pictures VALUES ('pc', '/a.jpg', 9000, 1, 10, 10, 5, 'phash-2', 1);",
        )
        .unwrap();
        drop(old);
        let mut c = Cache::open(&file).unwrap();
        let e = Entry {
            path: "/a.jpg".into(),
            name: "a.jpg".into(),
            size: 9000,
            mtime: 1,
            ..Default::default()
        };
        let small = Some(Model::Small);
        assert_eq!(c.get("pc", &e, small), None);
        let seen = (5, [1, 2, 3, u64::MAX], 10, 10);
        c.put(&[("pc".into(), e.clone(), seen, None)], small, &[]);
        assert_eq!(c.get("pc", &e, small), Some((seen, None)));
        c.put(
            &[("pc".into(), e.clone(), seen, Some(vec![7; 4]))],
            small,
            &[],
        );
        assert_eq!(c.get("pc", &e, small), Some((seen, Some(vec![7; 4]))));
        // Another model's vector isn't this one's; the hashes still count.
        assert_eq!(c.get("pc", &e, Some(Model::Base)), Some((seen, None)));
        assert_eq!(c.get("pc", &e, None), Some((seen, None)));
    }

    #[test]
    fn the_ai_pairs_join_groups_unless_a_picture_has_a_crowd_of_them() {
        // Hashes far apart, so only the AI's pairs can group them.
        let pictures: Vec<Picture> = (0..9u32)
            .map(|i| Picture {
                path: format!("/{i}.jpg"),
                w: 100 - i,
                h: 100,
                hash: (0x9e37_79b9_7f4a_7c15u64).wrapping_mul(i as u64 + 1),
                detail: [(i as u64) << 40; 4],
                ..Default::default()
            })
            .collect();
        // 0 and 1 alike; 2 alike to 3..=8, as a page is to its book's other pages.
        let mut looks: Vec<Look> = vec![(0, 1, 0.95)];
        looks.extend((3..9).map(|b| (2, b, 0.99)));
        let pc = [true];
        assert!(regroup(&pc, &pictures, DEFAULT_CLOSENESS).is_empty());
        let groups = |l| regroup_with(&pc, &pictures, DEFAULT_CLOSENESS, &looks, Some(l));
        assert_eq!(groups(0.94), vec![vec![0, 1]]);
        assert!(groups(0.96).is_empty());
        assert!(regroup_with(&pc, &pictures, DEFAULT_CLOSENESS, &looks, None).is_empty());
    }
}
