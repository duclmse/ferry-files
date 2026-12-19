//! Similar pictures across folders on any devices: the same photo resized, recompressed,
//! converted or lightly edited. Each picture is decoded, turned upright, shrunk to 32×32 gray
//! (on white, where it's transparent) and given a perceptual hash and a finer one
//! (`ferry_logic::similar`); pictures whose hashes differ in few bits are grouped. The hashes are kept in a cache by device, path, size and modified time, so a
//! second search reads only what changed. `emit` gets how far along it is, in words.
//!
//! A mirrored or cropped copy isn't found: its hash is another (`docs/similar-pictures-plan.md`,
//! stage 2).

pub use ferry_logic::similar::{
    cluster, detail, detail_distance, distance, groups, groups_where, phash, BkTree, SIDE,
};

use crate::device::{Device, Entry};
use crate::preview::thumbs;
use image::DynamicImage;
use rusqlite::{params, Connection, OptionalExtension};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;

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
/// Rows the cache keeps: past this, the least recently used are dropped down to 80% of it.
const CACHE_ROWS: i64 = 1_000_000;
/// Bytes read from a file for its size in pixels and its orientation, when the picture itself
/// comes from its thumbnail: a JPEG's EXIF block is at most 64 KiB.
const HEAD: u64 = 128 << 10;
/// How the hash is made: another value makes the cache's rows count for nothing.
const HOW: &str = "phash-3";

/// A picture looked at; `at` is the index of the folder it was found under.
#[derive(Clone, Debug)]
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
}

/// Groups `pictures` whose hashes are within `closeness` bits, each group's keeper first: the
/// most pixels, then the most bytes, then the oldest, then one on the computer. The groups with
/// the most to free come first. `pc` says which folders (by `at`) are on the computer. For the
/// panel's closeness setting: nothing is read again.
pub fn regroup(pc: &[bool], pictures: &[Picture], closeness: u32) -> Vec<Vec<usize>> {
    let hashes: Vec<u64> = pictures.iter().map(|p| p.hash).collect();
    let fine = closeness * DETAIL_PER_BIT;
    let alike =
        |a: usize, b: usize| detail_distance(&pictures[a].detail, &pictures[b].detail) <= fine;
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
    let mut out = groups_where(&hashes, closeness, alike);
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

/// Whether a file of this name is looked at.
pub fn is_picture(name: &str) -> bool {
    let e = ext(name);
    EXTS.contains(&e.as_str()) || HEIF.contains(&e.as_str()) && crate::preview::ffmpeg::available()
}

/// `img` as SIDE×SIDE gray pixels: stretched to a square, as the hash is made from one, and on
/// white where it's transparent. Without the white, icons' transparent pixels (black, mostly)
/// would be all their hashes saw.
pub fn gray(img: &DynamicImage) -> [u8; SIDE * SIDE] {
    let small = thumbs::resized(img, SIDE as u32, SIDE as u32);
    let mut out = [0u8; SIDE * SIDE];
    if small.color().has_alpha() {
        let la = small.to_luma_alpha8();
        for (o, px) in out.iter_mut().zip(la.pixels()) {
            let [v, a] = px.0;
            *o = ((v as u32 * a as u32 + 255 * (255 - a as u32)) / 255) as u8;
        }
    } else {
        out.copy_from_slice(small.to_luma8().as_raw());
    }
    out
}

/// The picture in `data`, a file named `name`: decoded (a JPEG at down to 1/8 of its size, which
/// is plenty for 32×32) and upright, with its whole size, upright too.
fn decode(name: &str, data: &[u8], native: Option<&Path>) -> Option<(DynamicImage, u32, u32)> {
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
    let o = thumbs::orientation(data);
    let small = matches!(e.as_str(), "jpg" | "jpeg")
        .then(|| std::panic::catch_unwind(|| jpeg_small(data)).ok().flatten())
        .flatten();
    let (img, w, h) = match small {
        Some(x) => x,
        None => {
            let img = image::load_from_memory(data).ok()?;
            let (w, h) = (img.width(), img.height());
            (img, w, h)
        }
    };
    let (w, h) = if o >= 5 { (h, w) } else { (w, h) };
    Some((thumbs::upright(img, o), w, h))
}

/// A JPEG decoded at the smallest of 1/8, 1/4, 1/2 or whole that is still 256 pixels across, and
/// its whole size. None for what jpeg-decoder can't read, which the image crate then tries.
fn jpeg_small(data: &[u8]) -> Option<(DynamicImage, u32, u32)> {
    use jpeg_decoder::{Decoder, PixelFormat};
    let mut d = Decoder::new(data);
    d.read_info().ok()?;
    let whole = d.info()?;
    let (w, h) = (whole.width as u32, whole.height as u32);
    d.scale(256, 256).ok()?;
    let px = d.decode().ok()?;
    let info = d.info()?;
    let (sw, sh) = (info.width as u32, info.height as u32);
    let img = match info.pixel_format {
        PixelFormat::RGB24 => DynamicImage::ImageRgb8(image::RgbImage::from_raw(sw, sh, px)?),
        PixelFormat::L8 => DynamicImage::ImageLuma8(image::GrayImage::from_raw(sw, sh, px)?),
        // Adobe's CMYK JPEGs store it inverted; the hash only needs the gray, so leave those
        // (and 16-bit gray) to the image crate.
        PixelFormat::CMYK32 | PixelFormat::L16 => return None,
    };
    Some((img, w, h))
}

/// A picture's hash and upright size in pixels, read from `dev`. Another device's picture is
/// hashed from its cached thumbnail when there is one, so only the start of the file is read
/// (for its size); a thumbnail made from a JPEG's EXIF picture can be older than an edit, but on
/// a phone reading every file whole is what makes the search slow.
/// What reading a picture gives: its hash, finer hash, width and height.
type Seen = (u64, [u64; 4], u32, u32);

fn hashes(img: &DynamicImage, w: u32, h: u32) -> Seen {
    let g = gray(img);
    (phash(&g), detail(&g), w, h)
}

fn hash_of(dev: &Device, src: &str, e: &Entry) -> Option<Seen> {
    if e.size > MAX_SOURCE {
        return None;
    }
    if dev.kind() != "pc" {
        if let Some(thumbs::Thumb::Image(t, _)) = thumbs::cached(src, &e.path, e.size, e.mtime) {
            if let Ok(img) = image::load_from_memory(&t) {
                let head = dev.read_range(&e.path, 0, HEAD).unwrap_or_default();
                let (w, h) = ferry_logic::office::picture_size(&head).unwrap_or((0, 0));
                let (w, h) = if thumbs::orientation(&head) >= 5 {
                    (h, w)
                } else {
                    (w, h)
                };
                return Some(hashes(&img, w, h));
            }
        }
    }
    let native = (dev.kind() == "pc").then(|| crate::platform::native(&e.path));
    let data = match &native {
        // ffmpeg reads the computer's HEIF itself.
        Some(_) if HEIF.contains(&ext(&e.name).as_str()) => Vec::new(),
        _ => dev.read(&e.path).ok()?.0,
    };
    let (img, w, h) = decode(&e.name, &data, native.as_deref())?;
    Some(hashes(&img, w, h))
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
        c.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             CREATE TABLE IF NOT EXISTS pictures (
                 src TEXT NOT NULL, path TEXT NOT NULL, size INTEGER NOT NULL,
                 mtime INTEGER NOT NULL, w INTEGER NOT NULL, h INTEGER NOT NULL,
                 phash INTEGER NOT NULL, detail BLOB NOT NULL, how TEXT NOT NULL,
                 used INTEGER NOT NULL,
                 PRIMARY KEY (src, path));
             CREATE INDEX IF NOT EXISTS pictures_used ON pictures (used);",
        )
        .ok()?;
        Some(Cache(c))
    }

    /// The hash kept for this file as it is now.
    fn get(&self, src: &str, e: &Entry) -> Option<Seen> {
        self.0
            .query_row(
                "SELECT phash, detail, w, h FROM pictures
                 WHERE src = ?1 AND path = ?2 AND size = ?3 AND mtime = ?4 AND how = ?5",
                params![src, e.path, e.size as i64, e.mtime, HOW],
                |r| {
                    Ok((
                        r.get::<_, i64>(0)? as u64,
                        r.get::<_, Vec<u8>>(1)?,
                        r.get(2)?,
                        r.get(3)?,
                    ))
                },
            )
            .optional()
            .ok()
            .flatten()
            .and_then(|(hash, d, w, h)| Some((hash, unpack(&d)?, w, h)))
    }

    /// Keeps these hashes, and marks those `used` (by src and path) as used now, in one write.
    fn put(&mut self, made: &[(String, Entry, Seen)], used: &[(String, String)]) {
        let now = chrono_secs();
        let Ok(tx) = self.0.transaction() else { return };
        {
            let Ok(mut put) = tx.prepare_cached(
                "INSERT OR REPLACE INTO pictures
                 (src, path, size, mtime, w, h, phash, detail, how, used)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            ) else {
                return;
            };
            for (src, e, (hash, fine, w, h)) in made {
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
                    now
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

fn chrono_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// Where the hashes are kept.
pub fn cache_file() -> PathBuf {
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
        .chain(if crate::preview::ffmpeg::available() {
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
    let mut out = Vec::new();
    let mut queue = std::collections::VecDeque::from([dir.to_string()]);
    let mut told = 0;
    while let Some(d) = queue.pop_front() {
        if stop.load(Ordering::Relaxed) || out.len() >= max {
            return (out, false);
        }
        let Ok(items) = dev.listdir(&d) else { continue };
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

pub fn find_similar(
    devs: &[(Arc<Device>, String)],
    hidden: bool,
    closeness: u32,
    stop: &AtomicBool,
    emit: impl Fn(String),
) -> Similar {
    find_with(devs, hidden, closeness, &cache_file(), stop, emit)
}

/// `find_similar`, keeping its hashes in `cache` (tests and `examples/similar_bench.rs` use their
/// own).
pub fn find_with(
    devs: &[(Arc<Device>, String)],
    hidden: bool,
    closeness: u32,
    cache: &Path,
    stop: &AtomicBool,
    emit: impl Fn(String),
) -> Similar {
    let mut report = Similar {
        complete: true,
        ..Default::default()
    };
    let mut cache = Cache::open(cache);
    // Every picture: (folder index, entry), each file once.
    let mut todo: Vec<(usize, Entry)> = Vec::new();
    let mut seen_files = HashSet::new();
    // The folders looked at whole, for forgetting the cache's rows of files gone from them.
    let mut whole: Vec<(usize, HashSet<String>)> = Vec::new();
    for (at, (dev, dir)) in devs.iter().enumerate() {
        let room = MAX_FILES.saturating_sub(todo.len());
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

    // The cache's hashes first; what's left is read.
    let mut hashes: Vec<Option<Seen>> = todo
        .iter()
        .map(|(at, e)| cache.as_ref().and_then(|c| c.get(&srcs[*at], e)))
        .collect();
    let used: Vec<(String, String)> = todo
        .iter()
        .zip(&hashes)
        .filter(|(_, h)| h.is_some())
        .map(|((at, e), _)| (srcs[*at].clone(), e.path.clone()))
        .collect();
    let (here, there): (Vec<usize>, Vec<usize>) = (0..todo.len())
        .filter(|&i| hashes[i].is_none())
        .partition(|&i| devs[todo[i].0].0.kind() == "pc");
    let n = here.len() + there.len();
    if n > 0 {
        emit(format!("Reading pictures: 0 of {n}…"));
    }
    let made = read_all(devs, &srcs, &todo, &here, &there, stop, |done| {
        if done % 25 == 0 || done == n {
            emit(format!("Reading pictures: {done} of {n}…"));
        }
    });
    let mut to_keep = Vec::new();
    for (i, h) in made {
        report.read += 1;
        report.unread += h.is_none() as u32;
        hashes[i] = h;
        if let Some(seen) = h {
            let (at, e) = &todo[i];
            to_keep.push((srcs[*at].clone(), e.clone(), seen));
        }
    }
    if stop.load(Ordering::Relaxed) {
        report.complete = false;
    }
    if let Some(c) = cache.as_mut() {
        c.put(&to_keep, &used);
        if !stop.load(Ordering::Relaxed) {
            for (at, seen) in &whole {
                c.forget_gone(&srcs[*at], &devs[*at].1, seen);
            }
        }
        c.trim();
    }
    for ((at, e), h) in todo.into_iter().zip(hashes) {
        if let Some((hash, detail, w, h)) = h {
            report.pictures.push(Picture {
                at,
                path: e.path,
                name: e.name,
                size: e.size,
                mtime: e.mtime,
                w,
                h,
                hash,
                detail,
            });
        }
    }
    let pc: Vec<bool> = devs.iter().map(|(d, _)| d.kind() == "pc").collect();
    report.groups = regroup(&pc, &report.pictures, closeness);
    report
}

/// Hashes the pictures `here` (the computer's, on every core) and `there` (other devices', one
/// at a time beside them), as (index into `todo`, hash): None for one that couldn't be read.
/// `done` hears how many are done after each.
fn read_all(
    devs: &[(Arc<Device>, String)],
    srcs: &[String],
    todo: &[(usize, Entry)],
    here: &[usize],
    there: &[usize],
    stop: &AtomicBool,
    mut done: impl FnMut(usize),
) -> Vec<(usize, Option<Seen>)> {
    let hash = |i: usize| {
        let (at, e) = &todo[i];
        (i, hash_of(&devs[*at].0, &srcs[*at], e))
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
                for &i in there {
                    if stop.load(Ordering::Relaxed) || tx.send(hash(i)).is_err() {
                        break;
                    }
                }
            });
        }
        drop(tx);
        for r in rx {
            out.push(r);
            done(out.len());
        }
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Rgb, RgbImage};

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
        let w = |name: &str, data: &[u8]| std::fs::write(root.join(name), data).unwrap();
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
        let r = find_with(&devs, false, DEFAULT_CLOSENESS, &cache, &stop, |_| {});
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
        let again = find_with(&devs, false, DEFAULT_CLOSENESS, &cache, &stop, |_| {});
        assert_eq!(again.read, 0);
        assert_eq!(names(&again), got);
        // A strict closeness leaves only the closest together.
        let strict = regroup(&[true], &again.pictures, 0);
        assert!(strict.iter().all(|g| g.len() < 5), "{strict:?}");

        // A file that changed is read again; one gone is dropped from the cache.
        std::fs::remove_file(root.join("worse.jpg")).unwrap();
        w("other.jpg", &jpeg(&picture(1200, 900, 6), 80));
        let third = find_with(&devs, false, DEFAULT_CLOSENESS, &cache, &stop, |_| {});
        assert_eq!((third.files, third.read), (6, 1));
        let c = Cache::open(&cache).unwrap();
        let rows: i64 =
            c.0.query_row("SELECT COUNT(*) FROM pictures", [], |r| r.get(0))
                .unwrap();
        assert_eq!(rows, 6);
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
        let r = find_with(&devs, false, DEFAULT_CLOSENESS, &cache, &stop, |_| {});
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
        assert_eq!(c.get("pc", &e), None);
        let seen = (5, [1, 2, 3, u64::MAX], 10, 10);
        c.put(&[("pc".into(), e.clone(), seen)], &[]);
        assert_eq!(c.get("pc", &e), Some(seen));
    }
}
