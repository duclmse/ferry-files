//! Thumbnails of image files and EPUB covers, for the thumbnail and column views, and photos
//! shrunk for the preview.
//!
//! A JPEG's thumbnail is the small picture the camera put in its EXIF block, when there's a good
//! one: that's in the first few KB, so the rest of the file isn't read. Otherwise the file is read
//! and shrunk to fit SIZE×SIZE. Either way the result is cached on the Mac under a key made of the
//! path, size and modified time, so a changed file gets a new one. A file that can't be shown as a
//! thumbnail is cached as "none" so it isn't read again.
//!
//! Both caches are trimmed (least recently used first) when the app starts.

use crate::books::epub::Book;
use crate::device::Device;
use image::codecs::jpeg::JpegEncoder;
use image::imageops::FilterType;
use image::metadata::Orientation;
use image::{DynamicImage, ImageFormat, ImageReader};
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// Longest side of a thumbnail, in pixels: the largest the UI shows one at is 140 points (a
/// tile's is 112), so this is sharp up to about 2× (1.8× for the biggest). It's also the size
/// Windows keeps thumbnails at (thumbcache_256.db): asked for more, it reads or makes its
/// bigger ones, which is slower.
pub(crate) const SIZE: u32 = 256;
/// Files bigger than this aren't read for a thumbnail.
pub const MAX_SOURCE: u64 = 60 * 1024 * 1024;
/// Files bigger than this aren't read to be shown in the preview: one is read whole into
/// memory, and decoding past the image crate's own allocation limit fails with a reason.
pub const PREVIEW_MAX: u64 = 512 * 1024 * 1024;
const IMAGE_EXTS: &[&str] = &["jpg", "jpeg", "png", "gif", "webp", "bmp"];
/// How much of a JPEG is read for the picture in its EXIF block (which is in the first 64 KB,
/// after at most a short JFIF block).
const HEAD: u64 = 96 * 1024;
/// An EXIF picture smaller than this on its longest side is too blurry for a thumbnail.
const MIN_EMBEDDED: u32 = 160;
/// Longest side of a photo shrunk for the preview: about a large preview's on a Retina screen.
pub const FIT: u32 = 2560;
/// How big each cache may grow before the least recently used files are deleted.
const THUMBS_MAX: u64 = 300 << 20;
const PREVIEWS_MAX: u64 = 500 << 20;

fn ext(path: &str) -> String {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.rsplit_once('.')
        .map(|(_, e)| e.to_lowercase())
        .unwrap_or_default()
}

/// Whether a file of this name can have a thumbnail.
pub fn supported(path: &str) -> bool {
    let e = ext(path);
    e == "epub" || IMAGE_EXTS.contains(&e.as_str()) || ferry_logic::raw::EXTS.contains(&e.as_str())
}

/// Whether a thumbnail is made for this file: a RAW file's is its embedded preview, read alone,
/// so its size doesn't matter.
pub fn wanted(path: &str, size: u64) -> bool {
    supported(path) && (size <= MAX_SOURCE || ferry_logic::raw::is_raw(path))
}

/// A RAW file's embedded JPEG preview and the EXIF orientation it's shown at (the JPEG's own,
/// else the RAW's), read from `dev` a block at a time: only the file's directories and the
/// preview are read.
pub(crate) fn raw_jpeg(dev: &Device, path: &str, size: u64) -> Option<(Vec<u8>, u8)> {
    raw_preview(dev, path, size).map(|(jpeg, o, _)| (jpeg, o))
}

/// A RAW file's preview: its JPEG, the orientation it's shown at and the photo's size.
type RawPreview = (Vec<u8>, u8, Option<(u32, u32)>);

/// `raw_jpeg`, and the photo's size in pixels as stored (before turning): the biggest the
/// RAW's directories name, else the preview's.
fn raw_preview(dev: &Device, path: &str, size: u64) -> Option<RawPreview> {
    const BLOCK: u64 = 64 * 1024;
    let mut blocks: std::collections::HashMap<u64, Vec<u8>> = Default::default();
    let mut read = |at: u64, len: usize| -> Option<Vec<u8>> {
        let end = (at + len as u64).min(size);
        let mut out = Vec::with_capacity(len);
        let mut b = at / BLOCK;
        while b * BLOCK < end {
            if !blocks.contains_key(&b) {
                if blocks.len() >= 64 {
                    blocks.clear();
                }
                let got = dev
                    .read_range(path, b * BLOCK, BLOCK.min(size - b * BLOCK))
                    .ok()?;
                blocks.insert(b, got);
            }
            let block = &blocks[&b];
            let from = at.max(b * BLOCK) - b * BLOCK;
            let to = (end - b * BLOCK).min(block.len() as u64);
            out.extend(block.get(from as usize..to as usize)?);
            if (block.len() as u64) < BLOCK {
                break;
            }
            b += 1;
        }
        Some(out)
    };
    let p = ferry_logic::raw::preview(size, &mut read)?;
    let jpeg = dev.read_range(path, p.at, p.len).ok()?;
    let own = orientation(&jpeg);
    let o = if own > 1 {
        own
    } else {
        p.orientation.unwrap_or(1)
    };
    let head = &jpeg[..jpeg.len().min(crate::preview::media::HEAD as usize)];
    let dims = p.pixels.or_else(|| crate::preview::media::picture(head));
    Some((jpeg, o, dims))
}

/// A RAW file's preview for `fitted` and `original`: its JPEG, its orientation and its size.
fn raw_for_preview(dev: &Device, path: &str, size: u64) -> Result<RawPreview, String> {
    raw_preview(dev, path, size)
        .ok_or_else(|| "This RAW file has no preview picture Ferry can show.".to_string())
}

/// A RAW file's embedded preview, decoded and upright.
fn raw_picture(dev: &Device, path: &str, size: u64) -> Option<DynamicImage> {
    let (jpeg, o) = raw_jpeg(dev, path, size)?;
    let img = image::load_from_memory_with_format(&jpeg, ImageFormat::Jpeg).ok()?;
    Some(upright(img, o))
}

pub fn cache_dir() -> PathBuf {
    dirs::cache_dir()
        .unwrap_or_else(|| PathBuf::from("/tmp"))
        .join("ferry-files/thumbs")
}

fn previews_dir() -> PathBuf {
    dirs::cache_dir()
        .unwrap_or_else(|| PathBuf::from("/tmp"))
        .join("ferry-files/previews")
}

/// `src` ("pc" or names the device) is part of the key: the same path can be on several. `px`
/// is the size made, so a change to it makes new ones.
fn key(src: &str, path: &str, size: u64, mtime: i64, px: u32) -> String {
    // "2": made upright since; the ones made before may be on their side. "3" on Windows, where
    // the system makes them now, for files of any type: the ones marked "none" before may have one.
    let v = if crate::platform::SYSTEM_THUMBS { 3 } else { 2 };
    format!(
        "{:x}",
        md5::compute(format!("{src}\n{path}\n{size}\n{mtime}\n{px}\n{v}"))
    )
}

/// Marks a cached file used, for `trim`: its modified time, at most once a day.
fn touch(path: &Path) {
    let old = std::fs::metadata(path)
        .and_then(|m| m.modified())
        .is_ok_and(|t| t.elapsed().is_ok_and(|d| d > Duration::from_secs(86400)));
    if old {
        if let Ok(f) = std::fs::File::options().append(true).open(path) {
            let _ = f.set_modified(SystemTime::now());
        }
    }
}

/// Deletes the least recently used files of both caches past their limits, down to 80% of them.
pub fn trim_caches() {
    trim(&cache_dir(), THUMBS_MAX);
    trim(&previews_dir(), PREVIEWS_MAX);
}

fn trim(dir: &Path, max: u64) {
    let Ok(list) = std::fs::read_dir(dir) else {
        return;
    };
    let mut files: Vec<(SystemTime, u64, PathBuf)> = list
        .flatten()
        .filter_map(|f| {
            let m = f.metadata().ok().filter(|m| m.is_file())?;
            Some((
                m.modified().unwrap_or(SystemTime::UNIX_EPOCH),
                m.len(),
                f.path(),
            ))
        })
        .collect();
    let mut total: u64 = files.iter().map(|f| f.1).sum();
    if total <= max {
        return;
    }
    files.sort();
    for (_, len, path) in files {
        if total <= max / 10 * 8 {
            break;
        }
        if std::fs::remove_file(&path).is_ok() {
            total -= len;
        }
    }
}

pub enum Thumb {
    Image(Vec<u8>, &'static str),
    /// Not an image, too big, or can't be decoded.
    None,
}

/// The cached thumbnail, if there is one.
pub fn cached(src: &str, path: &str, size: u64, mtime: i64) -> Option<Thumb> {
    let base = cache_dir().join(key(src, path, size, mtime, SIZE));
    for (ext, mime) in [("jpg", "image/jpeg"), ("png", "image/png")] {
        let at = base.with_extension(ext);
        if let Ok(data) = std::fs::read(&at) {
            touch(&at);
            return Some(Thumb::Image(data, mime));
        }
    }
    let none = base.with_extension("none");
    none.exists().then(|| {
        touch(&none);
        Thumb::None
    })
}

fn encode(img: DynamicImage) -> Result<(Vec<u8>, &'static str), String> {
    // Shrunk, never enlarged.
    to_bytes(shrunk(&img, SIZE), 82)
}

fn to_bytes(img: DynamicImage, quality: u8) -> Result<(Vec<u8>, &'static str), String> {
    let mut out = Vec::new();
    if img.color().has_alpha() {
        img.write_to(&mut Cursor::new(&mut out), ImageFormat::Png)
            .map_err(|e| e.to_string())?;
        Ok((out, "image/png"))
    } else {
        JpegEncoder::new_with_quality(&mut out, quality)
            .encode_image(&img.to_rgb8())
            .map_err(|e| e.to_string())?;
        Ok((out, "image/jpeg"))
    }
}

/// The picture inside the file: the image itself (upright), or an EPUB's cover.
fn picture(path: &str, data: &[u8]) -> Option<DynamicImage> {
    if ext(path) == "epub" {
        let book = Book::open(data, path.to_string(), String::new()).ok()?;
        let cover = book.cover_path()?;
        image::load_from_memory(book.file(&cover)?).ok()
    } else {
        let img = image::load_from_memory(data).ok()?;
        Some(upright(img, exif(data).map_or(1, |x| x.orientation)))
    }
}

/// Turned (or flipped) the way EXIF orientation `o` says the camera was held, as the preview shows
/// the file itself.
pub(crate) fn upright(mut img: DynamicImage, o: u8) -> DynamicImage {
    if let Some(o) = Orientation::from_exif(o) {
        img.apply_orientation(o);
    }
    img
}

/// The EXIF orientation of the JPEG starting `data` (1, upright, when it has none).
pub(crate) fn orientation(data: &[u8]) -> u8 {
    exif(data).map_or(1, |x| x.orientation)
}

/// What a JPEG's EXIF block says: where its embedded picture is in the file (start, length), the
/// photo's size in pixels as stored (before turning), and its orientation (1 when upright).
#[derive(Debug, Default, PartialEq)]
struct Exif {
    thumb: Option<(usize, usize)>,
    size: Option<(u32, u32)>,
    orientation: u8,
}

/// The EXIF block of the JPEG starting `data`, if there's one before the image data.
fn exif(data: &[u8]) -> Option<Exif> {
    if data.get(..2)? != [0xFF, 0xD8] {
        return None;
    }
    let mut at = 2;
    loop {
        if *data.get(at)? != 0xFF {
            return None;
        }
        let marker = *data.get(at + 1)?;
        match marker {
            0xFF => at += 1, // Padding.
            0x01 | 0xD0..=0xD7 => at += 2,
            0xD9 | 0xDA => return None, // The image itself: no EXIF before it.
            _ => {
                let len = u16::from_be_bytes([*data.get(at + 2)?, *data.get(at + 3)?]) as usize;
                if marker == 0xE1 {
                    let body = data.get(at + 4..at + 2 + len)?;
                    if let Some(tiff) = body.strip_prefix(b"Exif\0\0") {
                        return read_tiff(tiff, at + 10);
                    }
                }
                at += 2 + len;
            }
        }
    }
}

/// The EXIF fields `Exif` has, from its TIFF structure `t`, which starts at `base` in the file.
fn read_tiff(t: &[u8], base: usize) -> Option<Exif> {
    let le = match t.get(..2)? {
        b"II" => true,
        b"MM" => false,
        _ => return None,
    };
    let u16_at = |o: usize| {
        t.get(o..o + 2).map(|b| {
            if le {
                u16::from_le_bytes([b[0], b[1]])
            } else {
                u16::from_be_bytes([b[0], b[1]])
            }
        })
    };
    let u32_at = |o: usize| {
        t.get(o..o + 4).map(|b| {
            let b = [b[0], b[1], b[2], b[3]];
            if le {
                u32::from_le_bytes(b)
            } else {
                u32::from_be_bytes(b)
            }
        })
    };
    // A directory's (tag, value) pairs (a SHORT's or LONG's value; offsets for the rest), and
    // where the next directory is (0 for none).
    let dir = |o: usize| -> Option<(Vec<(u16, u32)>, usize)> {
        let n = u16_at(o)? as usize;
        let fields = (0..n.min(512))
            .filter_map(|i| {
                let f = o + 2 + i * 12;
                let v = if u16_at(f + 2)? == 3 {
                    u16_at(f + 8)? as u32
                } else {
                    u32_at(f + 8)?
                };
                Some((u16_at(f)?, v))
            })
            .collect();
        Some((fields, u32_at(o + 2 + n * 12).unwrap_or(0) as usize))
    };
    let get = |fields: &[(u16, u32)], tag: u16| fields.iter().find(|f| f.0 == tag).map(|f| f.1);
    let (ifd0, next) = dir(u32_at(4)? as usize)?;
    let mut x = Exif {
        orientation: get(&ifd0, 0x0112).map_or(1, |o| o as u8),
        ..Exif::default()
    };
    if let Some((sub, _)) = get(&ifd0, 0x8769).and_then(|o| dir(o as usize)) {
        x.size = get(&sub, 0xA002)
            .zip(get(&sub, 0xA003))
            .filter(|&(w, h)| w > 0 && h > 0);
    }
    if next != 0 {
        if let Some((ifd1, _)) = dir(next) {
            if let Some((o, n)) = get(&ifd1, 0x0201).zip(get(&ifd1, 0x0202)) {
                let (o, n) = (o as usize, n as usize);
                if n > 0 && t.get(o..o + n).is_some() {
                    x.thumb = Some((base + o, n));
                }
            }
        }
    }
    Some(x)
}

/// The picture a camera put in a JPEG's EXIF block, upright, read from the start of the file
/// alone, when it's big enough and the photo's shape (one padded with black bars isn't).
fn embedded(dev: &Device, path: &str, size: u64) -> Option<DynamicImage> {
    if !matches!(ext(path).as_str(), "jpg" | "jpeg") {
        return None;
    }
    let head = dev.read_range(path, 0, size.min(HEAD)).ok()?;
    from_head(&head)
}

fn from_head(head: &[u8]) -> Option<DynamicImage> {
    let x = exif(head)?;
    let (at, n) = x.thumb?;
    let img = image::load_from_memory(head.get(at..at + n)?).ok()?;
    let (w, h) = (img.width(), img.height());
    if w.max(h) < MIN_EMBEDDED || h == 0 {
        return None;
    }
    if let Some((pw, ph)) = x.size {
        if ((w as f64 / h as f64) / (pw as f64 / ph as f64) - 1.0).abs() > 0.03 {
            return None;
        }
    }
    Some(upright(img, x.orientation))
}

/// `img` shrunk to fit `side`×`side`, never enlarged, with the triangle filter (each pixel a
/// weighted average of the ones it covers). fast_image_resize does it with SIMD on every core:
/// a 4032×3024 photo took 0.31 s to shrink to 2560 with `image`'s filter, now 12 ms.
pub(crate) fn shrunk(img: &DynamicImage, side: u32) -> DynamicImage {
    use fast_image_resize::{FilterType as Filter, ResizeAlg, ResizeOptions, Resizer};
    let (w, h) = (img.width(), img.height());
    if w.max(h) <= side {
        return img.clone();
    }
    let k = side as f64 / w.max(h) as f64;
    let fit = |n: u32| ((n as f64 * k).round() as u32).clamp(1, side);
    let mut out = DynamicImage::new(fit(w), fit(h), img.color());
    let how = ResizeOptions::new().resize_alg(ResizeAlg::Convolution(Filter::Bilinear));
    match Resizer::new().resize(img, &mut out, &how) {
        Ok(()) => out,
        // A pixel type it doesn't take.
        Err(_) => img.resize(side, side, FilterType::Triangle),
    }
}

/// `img` made exactly `w`×`h`, larger or smaller, its sides stretched apart if their ratio
/// changes: for a saved copy, so with Lanczos, sharper than the preview's filter.
pub(crate) fn resized(img: &DynamicImage, w: u32, h: u32) -> DynamicImage {
    use fast_image_resize::{FilterType as Filter, ResizeAlg, ResizeOptions, Resizer};
    let (w, h) = (w.max(1), h.max(1));
    if (img.width(), img.height()) == (w, h) {
        return img.clone();
    }
    let mut out = DynamicImage::new(w, h, img.color());
    let how = ResizeOptions::new().resize_alg(ResizeAlg::Convolution(Filter::Lanczos3));
    match Resizer::new().resize(img, &mut out, &how) {
        Ok(()) => out,
        // A pixel type it doesn't take.
        Err(_) => img.resize_exact(w, h, FilterType::Lanczos3),
    }
}

/// A photo for the preview, as `fitted` gives it.
pub enum Fit {
    /// Shrunk to fit FIT×FIT and upright, decoded: shown as they are, with nothing to decode.
    Pixels(image::RgbaImage),
    /// The file itself: no bigger than FIT×FIT and upright already, or not a picture this
    /// can decode.
    File(Vec<u8>),
}

/// The photo `path` for the preview, as `Fit` says, and its width and height as its header gives
/// them: read once, whole. A shrunk one is cached as a JPEG (a PNG with transparency) carrying
/// that size inside it (`with_size`), so seeing it again reads nothing from the device. The cache
/// is written after it's handed back, so encoding it doesn't hold the preview up: that took about
/// 0.1 s for each photo, and decoding it again as long.
pub fn fitted(
    src: &str,
    dev: &Device,
    path: &str,
    size: u64,
    mtime: i64,
) -> Result<(Fit, Option<(u32, u32)>), String> {
    let dir = previews_dir();
    let base = dir.join(key(src, path, size, mtime, FIT));
    for ext in ["jpg", "png"] {
        let at = base.with_extension(ext);
        if let Ok(data) = std::fs::read(&at) {
            // One without the size (not ours) or cut short (by a crash while it was written) is
            // made again.
            let Some(dims) = stored_size(&data) else {
                continue;
            };
            if let Ok(img) = image::load_from_memory(&data) {
                touch(&at);
                return Ok((Fit::Pixels(img.into_rgba8()), dims));
            }
        }
    }
    let (fit, img, dims) = if ferry_logic::raw::is_raw(path) {
        let (jpeg, o, dims) = raw_for_preview(dev, path, size)?;
        let (fit, img) = fit_of(jpeg, Some(o));
        (fit, img, dims)
    } else {
        // Part of the file to its end, not `read`: no version to work out (an MD5 of it, on a
        // phone through adb), and no waiting behind a copy to or from the device.
        let data = dev.read_range(path, 0, size).map_err(|e| e.to_string())?;
        let head = &data[..data.len().min(crate::preview::media::HEAD as usize)];
        let dims = crate::preview::media::picture(head);
        let (fit, img) = fit_of(data, None);
        (fit, img, dims)
    };
    if let Some(img) = img {
        std::thread::spawn(move || {
            if let Ok((out, mime)) = to_bytes(img, 85) {
                let png = mime == "image/png";
                if let Some(out) = with_size(out, png, dims) {
                    store(
                        &dir,
                        &base.with_extension(if png { "png" } else { "jpg" }),
                        &out,
                    );
                }
            }
        });
    }
    Ok((fit, dims))
}

/// Marks a cached preview as Ferry's and names the original's size in it: a JPEG's APP15 segment
/// or a PNG's private chunk, which viewers skip.
const SIZE_TAG: &[u8; 6] = b"Ferry\0";
const SIZE_CHUNK: &[u8; 4] = b"feRy";

/// `img` (a JPEG, or a PNG if `png`) with the original's width and height `dims` (0×0 when the
/// header didn't give them) put in as 8 bytes, before the picture. `None` if it isn't one.
fn with_size(img: Vec<u8>, png: bool, dims: Option<(u32, u32)>) -> Option<Vec<u8>> {
    let (w, h) = dims.unwrap_or((0, 0));
    let mut wh = w.to_be_bytes().to_vec();
    wh.extend(h.to_be_bytes());
    let mut out = Vec::with_capacity(img.len() + 32);
    if png {
        // The signature (8) and IHDR (25) come first.
        if img.len() < 33 || &img[12..16] != b"IHDR" {
            return None;
        }
        out.extend(&img[..33]);
        out.extend(8u32.to_be_bytes());
        let mut typed = SIZE_CHUNK.to_vec();
        typed.extend(&wh);
        out.extend(&typed);
        out.extend(crc32(&typed).to_be_bytes());
        out.extend(&img[33..]);
    } else {
        if !img.starts_with(&[0xFF, 0xD8]) {
            return None;
        }
        out.extend([0xFF, 0xD8, 0xFF, 0xEF]);
        out.extend(((2 + SIZE_TAG.len() + wh.len()) as u16).to_be_bytes());
        out.extend(SIZE_TAG);
        out.extend(&wh);
        out.extend(&img[2..]);
    }
    Some(out)
}

/// The size `with_size` put in `data`: `None` if it has none, `Some(None)` if it was unknown.
fn stored_size(data: &[u8]) -> Option<Option<(u32, u32)>> {
    let wh = |b: &[u8]| -> Option<Option<(u32, u32)>> {
        let w = u32::from_be_bytes(b.get(..4)?.try_into().ok()?);
        let h = u32::from_be_bytes(b.get(4..8)?.try_into().ok()?);
        Some((w > 0 && h > 0).then_some((w, h)))
    };
    if data.starts_with(b"\x89PNG\r\n\x1a\n") {
        let mut at = 8;
        while at + 8 <= data.len() {
            let len = u32::from_be_bytes(data[at..at + 4].try_into().ok()?) as usize;
            let kind = &data[at + 4..at + 8];
            if kind == SIZE_CHUNK && len == 8 {
                return wh(data.get(at + 8..at + 16)?);
            }
            if kind == b"IDAT" {
                return None;
            }
            at = at.checked_add(12 + len)?;
        }
    } else if data.starts_with(&[0xFF, 0xD8]) {
        let mut at = 2;
        while at + 4 <= data.len() && data[at] == 0xFF {
            let marker = data[at + 1];
            // Start of scan: the picture follows, and no more segments before it.
            if marker == 0xDA {
                return None;
            }
            let len = u16::from_be_bytes([data[at + 2], data[at + 3]]) as usize;
            let body = data.get(at + 4..at + 2 + len)?;
            if marker == 0xEF && body.starts_with(SIZE_TAG) {
                return wh(&body[SIZE_TAG.len()..]);
            }
            at += 2 + len;
        }
    }
    None
}

/// PNG's CRC-32 (ISO 3309), for the one small chunk `with_size` adds.
fn crc32(bytes: &[u8]) -> u32 {
    let mut c = !0u32;
    for &b in bytes {
        c ^= b as u32;
        for _ in 0..8 {
            c = if c & 1 == 1 {
                (c >> 1) ^ 0xEDB8_8320
            } else {
                c >> 1
            };
        }
    }
    !c
}

/// A photo's bytes for the preview as `fitted` gives them, kept nowhere (one in a ZIP).
pub fn fit_bytes(data: Vec<u8>) -> Fit {
    fit_of(data, None).0
}

/// A photo's bytes as they're shown: as they are when small enough and upright, else shrunk
/// and turned upright (and that picture, to cache). `turn` is the orientation when it isn't the
/// picture's own (a RAW's preview).
fn fit_of(data: Vec<u8>, turn: Option<u8>) -> (Fit, Option<DynamicImage>) {
    let orientation = turn.unwrap_or_else(|| exif(&data).map_or(1, |x| x.orientation));
    // The size is in the header: no need to decode a photo that's small enough.
    let dims = ImageReader::new(Cursor::new(&data))
        .with_guessed_format()
        .ok()
        .and_then(|r| r.into_dimensions().ok());
    if dims.is_none_or(|(w, h)| w.max(h) <= FIT) && orientation <= 1 {
        return (Fit::File(data), None);
    }
    let Ok(img) = image::load_from_memory(&data) else {
        return (Fit::File(data), None);
    };
    let img = upright(shrunk(&img, FIT), orientation);
    let pixels = img.to_rgba8();
    (Fit::Pixels(pixels), Some(img))
}

/// Writes `data` to `at` whole or not at all (through a file beside it), so a preview read
/// while it's written isn't cut short.
fn store(dir: &Path, at: &Path, data: &[u8]) {
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let _ = std::fs::create_dir_all(dir);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = at.with_extension(format!("part-{}-{n}", std::process::id()));
    if std::fs::write(&tmp, data).is_ok() && std::fs::rename(&tmp, at).is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
}

/// The longest side a picture is shown at: a GPU's textures go no bigger (Metal's and most
/// others' limit), and one that's bigger isn't drawn at all.
pub const SIDE_MAX: u32 = 16384;

/// The photo `path` at its full size and upright, for zooming past what `fitted` gives, but no
/// more than `side` on its longest side. The file itself when it's upright and fits; else
/// decoded, turned and shrunk. Not cached: it's wanted only while zoomed in.
pub fn original(dev: &Device, path: &str, size: u64, side: u32) -> Result<Fit, String> {
    if ferry_logic::raw::is_raw(path) {
        let (jpeg, o, _) = raw_for_preview(dev, path, size)?;
        return full(jpeg, side, Some(o));
    }
    if size > PREVIEW_MAX {
        return Err("Too big to show at full size".into());
    }
    let (data, _) = dev.read(path).map_err(|e| e.to_string())?;
    full(data, side, None)
}

/// A photo's bytes as `original` gives them; `turn` as `fit_of` takes it.
fn full(data: Vec<u8>, side: u32, turn: Option<u8>) -> Result<Fit, String> {
    let o = turn.unwrap_or_else(|| exif(&data).map_or(1, |x| x.orientation));
    let dims = ImageReader::new(Cursor::new(&data))
        .with_guessed_format()
        .ok()
        .and_then(|r| r.into_dimensions().ok());
    // One whose size can't be read is left to whatever shows it.
    if dims.is_none_or(|(w, h)| w.max(h) <= side) && o <= 1 {
        return Ok(Fit::File(data));
    }
    let img = image::load_from_memory(&data).map_err(|e| e.to_string())?;
    Ok(Fit::Pixels(upright(shrunk(&img, side), o).into_rgba8()))
}

/// Where a HEIC, HEIF or AVIF photo is read from by ffmpeg.
pub enum Photo<'a> {
    /// On the computer: ffmpeg reads it there.
    File(&'a std::path::Path),
    /// Its bytes, from another device: written to a scratch file first, as ffmpeg seeks in it
    /// (HEIF keeps its index at the end).
    Bytes(&'a [u8]),
}

/// A HEIC, HEIF or AVIF photo's picture as ffmpeg shows it (its tiles put together, upright) as
/// a BMP, shrunk to fit `fit`×`fit` when it's bigger (at its own size without `fit`). Decoded by
/// ffmpeg's libraries when they're here, else by the ffmpeg program; `None` without either, or
/// when the photo can't be read. A BMP, not a PNG: it's written as fast as it's sent (the
/// program took 950 ms for a 12-megapixel PNG, 250 ms for the fitted BMP), and it's read back
/// without decompressing.
pub fn heif_still(photo: Photo, fit: Option<u32>) -> Option<Vec<u8>> {
    if !super::ffmpeg::available() {
        return None;
    }
    let scratch = match photo {
        Photo::File(_) => None,
        Photo::Bytes(data) => {
            let tag = format!(
                "ferry-still-{}-{:x}.heif",
                std::process::id(),
                md5::compute(data.get(..data.len().min(4096))?)
            );
            let src = std::env::temp_dir().join(tag);
            std::fs::write(&src, data).ok()?;
            Some(src)
        }
    };
    let src = match (&photo, &scratch) {
        (Photo::File(p), _) => p.to_path_buf(),
        (_, Some(s)) => s.clone(),
        _ => return None,
    };
    if let Some(pic) = super::ffmpeg::decode::picture(&src.to_string_lossy()) {
        if let Some(s) = scratch {
            let _ = std::fs::remove_file(s);
        }
        let (w, h, mut px) = pic.ok()?;
        // BGRA to RGBA.
        px.as_chunks_mut::<4>()
            .0
            .iter_mut()
            .for_each(|p| p.swap(0, 2));
        let img = DynamicImage::ImageRgba8(image::RgbaImage::from_raw(w, h, px)?);
        let img = match fit {
            Some(fit) => shrunk(&img, fit),
            None => img,
        };
        let mut bmp = Cursor::new(vec![]);
        img.write_to(&mut bmp, ImageFormat::Bmp).ok()?;
        return Some(bmp.into_inner());
    }
    let Some(tools) = super::ffmpeg::tools() else {
        if let Some(s) = scratch {
            let _ = std::fs::remove_file(s);
        }
        return None;
    };
    let mut cmd = crate::platform::command(&tools.ffmpeg);
    cmd.args(["-v", "error", "-nostdin", "-i"])
        .arg(&src)
        .args(["-frames:v", "1"]);
    if let Some(fit) = fit {
        cmd.args([
            "-vf",
            &format!("scale='min({fit},iw)':'min({fit},ih)':force_original_aspect_ratio=decrease"),
        ]);
    }
    let out = cmd
        .args(["-pix_fmt", "bgra", "-c:v", "bmp", "-f", "image2pipe", "-"])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output();
    if let Some(s) = scratch {
        let _ = std::fs::remove_file(s);
    }
    let out = out.ok().filter(|o| o.status.success())?;
    Some(out.stdout).filter(|b| b.starts_with(b"BM"))
}

/// An EPUB's cover as it is in the book, and its type, for the preview when it's bigger than the
/// thumbnail. `None` when the book has none (or is too big to read for it).
pub fn cover(dev: &Device, path: &str, size: u64) -> Result<Option<(Vec<u8>, String)>, String> {
    if ext(path) != "epub" || size > MAX_SOURCE {
        return Ok(None);
    }
    // The zip is read a part at a time from the device, not fetched whole first.
    let src = crate::device_reader::DeviceReader::of(dev, path, size);
    Ok(Book::open_from(src, path.to_string(), String::new())
        .ok()
        .and_then(|b| cover_of(&b)))
}

fn cover_of(book: &Book) -> Option<(Vec<u8>, String)> {
    let at = book.cover_path()?;
    book.file(&at).map(|d| (d.to_vec(), book.media_type(&at)))
}

/// The thumbnail the system shows for one of this computer's files (on Windows), shrunk to fit.
fn system(src: &str, path: &str) -> Option<DynamicImage> {
    #[cfg(windows)]
    if src == "pc" && !crate::inside::is_inside(path) {
        let img = crate::platform::system_thumb(&crate::platform::native(path), SIZE)?;
        return Some(shrunk(&img, SIZE));
    }
    let _ = (src, path);
    None
}

/// Reads the file (from `dev`, the phone or the Mac), makes the thumbnail and caches it.
/// `size` and `mtime` are what the listing showed; they're only used for the cache key.
pub fn make(src: &str, dev: &Device, path: &str, size: u64, mtime: i64) -> Result<Thumb, String> {
    let dir = cache_dir();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let base = dir.join(key(src, path, size, mtime, SIZE));
    let thumb = if let Some(img) = system(src, path) {
        Some(encode(img)?)
    } else if !wanted(path, size) {
        None
    } else if ferry_logic::raw::is_raw(path) {
        raw_picture(dev, path, size).map(encode).transpose()?
    } else if let Some(t) = IMAGE_EXTS
        .contains(&ext(path).as_str())
        .then(|| dev.thumbnail(path, SIZE))
        .flatten()
    {
        Some((t.bytes, if t.png { "image/png" } else { "image/jpeg" }))
    } else if let Some(img) = embedded(dev, path, size) {
        Some(encode(img)?)
    } else {
        let (data, _) = dev.read(path).map_err(|e| e.to_string())?;
        picture(path, &data).map(encode).transpose()?
    };
    match thumb {
        Some((data, mime)) => {
            let ext = if mime == "image/png" { "png" } else { "jpg" };
            let _ = std::fs::write(base.with_extension(ext), &data);
            Ok(Thumb::Image(data, mime))
        }
        None => {
            let _ = std::fs::write(base.with_extension("none"), b"");
            Ok(Thumb::None)
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    /// An AVIF photo made by ffmpeg comes back as a BMP fitted to the size asked, read where
    /// it is and from its bytes alike. Needs an ffmpeg that writes AVIF; without one, there's
    /// nothing to check.
    #[test]
    fn a_heif_photo_comes_back_fitted_as_a_bmp() {
        let Some(t) = super::super::ffmpeg::tools() else {
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let avif = dir.path().join("p.avif");
        let made = crate::platform::command(&t.ffmpeg)
            .args([
                "-v",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=s=400x300",
            ])
            .args(["-frames:v", "1", "-still-picture", "1"])
            .arg(&avif)
            .status();
        if !made.is_ok_and(|s| s.success()) {
            return;
        }
        let size = |bmp: &[u8]| {
            let img = image::load_from_memory_with_format(bmp, image::ImageFormat::Bmp).unwrap();
            (img.width(), img.height())
        };
        let fitted = super::heif_still(super::Photo::File(&avif), Some(100)).unwrap();
        assert_eq!(size(&fitted), (100, 75));
        let data = std::fs::read(&avif).unwrap();
        let whole = super::heif_still(super::Photo::Bytes(&data), None).unwrap();
        assert_eq!(size(&whole), (400, 300));
    }

    use super::*;

    /// A big photo is read once for its picture and its size; seen again, it comes from the
    /// cache with the same size, its file not read (it's gone by then).
    #[test]
    fn a_fitted_photo_keeps_its_size_with_the_cached_copy() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("big.png");
        image::RgbaImage::from_pixel(FIT + 40, 30, image::Rgba([9, 99, 199, 255]))
            .save(&file)
            .unwrap();
        let dev = Device::new(Box::new(crate::local::Local));
        let p = crate::platform::app_path(&file);
        let size = std::fs::metadata(&file).unwrap().len();
        let src = format!("test-fitted-{}", std::process::id());
        let (fit, dims) = fitted(&src, &dev, &p, size, 1).unwrap();
        assert!(matches!(fit, Fit::Pixels(_)));
        assert_eq!(dims, Some((FIT + 40, 30)));
        let base = previews_dir().join(key(&src, &p, size, 1, FIT));
        // Cached in the background.
        for _ in 0..500 {
            if base.with_extension("png").exists() || base.with_extension("jpg").exists() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        std::fs::remove_file(&file).unwrap();
        let again = fitted(&src, &dev, &p, size, 1);
        for ext in ["png", "jpg"] {
            let _ = std::fs::remove_file(base.with_extension(ext));
        }
        let (fit, dims) = again.unwrap();
        assert!(matches!(fit, Fit::Pixels(_)));
        assert_eq!(dims, Some((FIT + 40, 30)));
    }

    /// The original's size goes into a cached JPEG and PNG and comes back out, the picture
    /// still read as before; an unknown size comes back unknown, and a file without it is
    /// not taken as one of ours.
    #[test]
    fn a_cached_preview_carries_the_size() {
        for png in [false, true] {
            let img = if png {
                DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
                    5,
                    4,
                    image::Rgba([1, 2, 3, 4]),
                ))
            } else {
                DynamicImage::ImageRgb8(image::RgbImage::from_pixel(5, 4, image::Rgb([1, 2, 3])))
            };
            let (plain, mime) = to_bytes(img, 85).unwrap();
            assert_eq!(mime == "image/png", png);
            assert_eq!(stored_size(&plain), None);
            let out = with_size(plain.clone(), png, Some((4000, 3000))).unwrap();
            assert_eq!(stored_size(&out), Some(Some((4000, 3000))));
            let back = image::load_from_memory(&out).unwrap();
            assert_eq!((back.width(), back.height()), (5, 4));
            let out = with_size(plain, png, None).unwrap();
            assert_eq!(stored_size(&out), Some(None));
        }
        assert_eq!(with_size(b"nope".to_vec(), false, None), None);
        assert_eq!(crc32(b"IEND"), 0xAE42_6082);
    }

    /// A JPEG's start: an EXIF block (orientation `o`, photo size `size`) holding `thumb`.
    fn exif_jpeg(o: u16, size: (u32, u32), thumb: &[u8]) -> Vec<u8> {
        let mut t: Vec<u8> = b"II*\0".to_vec();
        t.extend(8u32.to_le_bytes());
        let field = |t: &mut Vec<u8>, tag: u16, kind: u16, v: u32| {
            t.extend(tag.to_le_bytes());
            t.extend(kind.to_le_bytes());
            t.extend(1u32.to_le_bytes());
            t.extend(v.to_le_bytes());
        };
        // IFD0 at 8 (30 bytes), the EXIF IFD at 38, IFD1 at 68, the picture at 98.
        t.extend(2u16.to_le_bytes());
        field(&mut t, 0x0112, 3, o as u32);
        field(&mut t, 0x8769, 4, 38);
        t.extend(68u32.to_le_bytes());
        t.extend(2u16.to_le_bytes());
        field(&mut t, 0xA002, 4, size.0);
        field(&mut t, 0xA003, 4, size.1);
        t.extend(0u32.to_le_bytes());
        t.extend(2u16.to_le_bytes());
        field(&mut t, 0x0201, 4, 98);
        field(&mut t, 0x0202, 4, thumb.len() as u32);
        t.extend(0u32.to_le_bytes());
        t.extend(thumb);
        let mut f = vec![0xFF, 0xD8, 0xFF, 0xE1];
        f.extend(((t.len() + 8) as u16).to_be_bytes());
        f.extend(b"Exif\0\0");
        f.extend(t);
        f.extend([0xFF, 0xDA, 0, 2]);
        f
    }

    fn jpeg(w: u32, h: u32) -> Vec<u8> {
        to_bytes(DynamicImage::new_rgb8(w, h), 80).unwrap().0
    }

    #[test]
    fn reads_the_exif_picture() {
        let small = jpeg(200, 150);
        let f = exif_jpeg(6, (4000, 3000), &small);
        let x = exif(&f).unwrap();
        assert_eq!((x.orientation, x.size), (6, Some((4000, 3000))));
        assert_eq!(x.thumb, Some((12 + 98, small.len())));
        // Turned a quarter, as the camera was held.
        let img = from_head(&f).unwrap();
        assert_eq!((img.width(), img.height()), (150, 200));
        // Padded to another shape, or too small: not used.
        assert!(from_head(&exif_jpeg(1, (4000, 2000), &small)).is_none());
        assert!(from_head(&exif_jpeg(1, (4000, 3000), &jpeg(120, 90))).is_none());
        // Cut short (the picture isn't all in what was read), or no EXIF at all.
        assert!(from_head(&f[..f.len() - 50]).is_none());
        assert!(exif(&small).is_none_or(|x| x.thumb.is_none()));
    }

    #[test]
    fn a_photo_on_its_side_is_turned_upright() {
        // A real JPEG, 40 wide and 20 high, with an EXIF block (turn a quarter) put after its
        // start.
        let plain = jpeg(40, 20);
        assert!(matches!(
            full(plain.clone(), SIDE_MAX, None),
            Ok(Fit::File(_))
        ));
        let mut f = exif_jpeg(6, (40, 20), &jpeg(200, 100));
        f.truncate(f.len() - 4);
        f.extend(&plain[2..]);
        let Ok(Fit::Pixels(img)) = full(f, SIDE_MAX, None) else {
            panic!("not turned");
        };
        assert_eq!((img.width(), img.height()), (20, 40));
        // Upright already (orientation 1): used as it is.
        let mut g = exif_jpeg(1, (40, 20), &jpeg(200, 100));
        g.truncate(g.len() - 4);
        g.extend(&plain[2..]);
        assert!(matches!(full(g, SIDE_MAX, None), Ok(Fit::File(_))));
    }

    #[test]
    fn a_photo_too_wide_to_draw_is_shrunk_to_fit() {
        let Ok(Fit::Pixels(img)) = full(jpeg(40, 20), 10, None) else {
            panic!("not shrunk");
        };
        assert_eq!((img.width(), img.height()), (10, 5));
    }

    #[test]
    fn shrinks_and_keeps_alpha() {
        let rgb = DynamicImage::new_rgb8(1200, 800);
        let (data, mime) = encode(rgb).unwrap();
        assert_eq!(mime, "image/jpeg");
        let back = image::load_from_memory(&data).unwrap();
        assert_eq!((back.width(), back.height()), (SIZE, 171));
        let (_, mime) = encode(DynamicImage::new_rgba8(10, 10)).unwrap();
        assert_eq!(mime, "image/png");
        assert!(supported("/a/B.JPG") && supported("/a/b.epub") && !supported("/a/b.txt"));
    }

    /// A made-up RAW file at `file`: a big-endian TIFF whose first directory says the camera was
    /// on its side and names a 400×300 JPEG preview, after 200 KB of sensor data, so the
    /// directories and the preview are read in blocks of their own.
    pub(crate) fn raw_file(file: &Path) {
        let mut px = image::RgbImage::new(400, 300);
        for (x, y, p) in px.enumerate_pixels_mut() {
            *p = image::Rgb([((x * 7) ^ (y * 13)) as u8, (x * y) as u8, (x + y * 3) as u8]);
        }
        let mut jpeg = Vec::new();
        JpegEncoder::new_with_quality(&mut jpeg, 90)
            .encode_image(&px)
            .unwrap();
        let at = 8 + 2 + 3 * 12 + 4 + 200_000u32;
        let mut f = b"MM\0*\0\0\0\x08\0\x03".to_vec();
        for (tag, kind, v) in [
            (0x0112u16, 3u16, 6u32),
            (0x0201, 4, at),
            (0x0202, 4, jpeg.len() as u32),
        ] {
            f.extend(tag.to_be_bytes());
            f.extend(kind.to_be_bytes());
            f.extend(1u32.to_be_bytes());
            if kind == 3 {
                f.extend((v as u16).to_be_bytes());
                f.extend([0, 0]);
            } else {
                f.extend(v.to_be_bytes());
            }
        }
        f.extend([0; 4]);
        f.resize(at as usize, 0x5A);
        f.extend(&jpeg);
        std::fs::write(file, f).unwrap();
    }

    /// A RAW file's thumbnail is its embedded preview, turned upright by the RAW's orientation,
    /// whatever the file's size.
    #[test]
    fn a_raw_file_shows_its_embedded_preview_upright() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("IMG_1.NEF");
        raw_file(&file);
        let dev = Device::new(Box::new(crate::local::Local));
        let p = crate::platform::app_path(&file);
        let size = std::fs::metadata(&file).unwrap().len();
        let img = raw_picture(&dev, &p, size).unwrap();
        assert_eq!((img.width(), img.height()), (300, 400));
        assert!(wanted(&p, MAX_SOURCE * 4) && !wanted("/a/b.png", MAX_SOURCE + 1));
        // The preview pane shows the same picture, with the size the file names (here none
        // but the preview's), and at full size from the preview too.
        let src = format!("test-raw-{}", std::process::id());
        let (fit, dims) = fitted(&src, &dev, &p, size, 1).unwrap();
        let Fit::Pixels(px) = fit else {
            panic!("a RAW on its side comes turned")
        };
        assert_eq!(
            (px.width(), px.height(), dims),
            (300, 400, Some((400, 300)))
        );
        let Ok(Fit::Pixels(px)) = original(&dev, &p, size, SIDE_MAX) else {
            panic!("the full-size picture is the preview, turned")
        };
        assert_eq!(px.dimensions(), (300, 400));
        let base = previews_dir().join(key(&src, &p, size, 1, FIT));
        for _ in 0..500 {
            if base.with_extension("jpg").exists() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let _ = std::fs::remove_file(base.with_extension("jpg"));
        // Cut short: no preview.
        let cut = dir.path().join("cut.dng");
        std::fs::write(&cut, &std::fs::read(&file).unwrap()[..150_000]).unwrap();
        assert!(raw_picture(&dev, &crate::platform::app_path(&cut), 150_000).is_none());
    }

    #[test]
    fn shrunk_fits_the_side_either_way() {
        for (w, h, want) in [(6000, 4000, (2560, 1707)), (3000, 2000, (2560, 1707))] {
            let s = shrunk(&DynamicImage::new_rgba8(w, h), FIT);
            assert_eq!((s.width(), s.height()), want, "{w}×{h}");
            assert!(s.color().has_alpha());
        }
        let tall = shrunk(&DynamicImage::new_rgb8(1000, 9000), FIT);
        assert_eq!((tall.width(), tall.height()), (284, 2560));
        let small = shrunk(&DynamicImage::new_rgb8(100, 50), FIT);
        assert_eq!((small.width(), small.height()), (100, 50));
        // A colour comes out the same (but for rounding through the alpha), and transparency is
        // kept.
        let red = DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            900,
            300,
            image::Rgba([200, 10, 10, 128]),
        ));
        let s = shrunk(&red, 90).into_rgba8();
        assert_eq!(s.dimensions(), (90, 30));
        let px = s.get_pixel(45, 15).0;
        let want = [200, 10, 10, 128];
        assert!(
            px.iter().zip(want).all(|(&a, b)| a.abs_diff(b) <= 1),
            "{px:?}"
        );
    }
}
