//! A photo's details from its EXIF block (camera, exposure, place), its histogram, and its
//! changes: turned and saved (a JPEG without compressing it again, by its EXIF orientation), and
//! cropped or resized into a new file.

use super::thumbs::{orientation, resized, shrunk, upright};
use image::{DynamicImage, ImageDecoder, ImageEncoder, ImageReader};
use std::io::Cursor;

/// The quality of the JPEGs saved from the preview.
const QUALITY: u8 = 92;

/// How much of a file is read for its details: a JPEG's EXIF block is in its first 64 KB, and a
/// PNG's or WebP's comes before the pixels.
pub const DETAILS_HEAD: u64 = 512 * 1024;

/// The EXIF block (a TIFF structure) of a JPEG, PNG or WebP starting `head`.
fn raw_exif(head: &[u8]) -> Option<Vec<u8>> {
    decoder(head)?.exif_metadata().ok().flatten()
}

fn decoder(data: &[u8]) -> Option<impl ImageDecoder> {
    let r = ImageReader::new(Cursor::new(data)).with_guessed_format();
    r.ok()?.into_decoder().ok()
}

/// What a picture written anew carries over from the one it's made from.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Carried {
    /// Its EXIF block, a TIFF structure.
    pub exif: Option<Vec<u8>>,
    /// Its colour profile: without it, a photo in Display P3 looks dull.
    pub icc: Option<Vec<u8>>,
}

impl Carried {
    pub(crate) fn of(data: &[u8]) -> Carried {
        let icc = |mut d: _| ImageDecoder::icc_profile(&mut d).ok().flatten();
        Carried {
            exif: raw_exif(data),
            icc: decoder(data).and_then(icc),
        }
    }

    pub(crate) fn of_heif(data: &[u8]) -> Carried {
        Carried {
            exif: super::heif::exif(data),
            icc: super::heif::icc(data),
        }
    }

    /// The picture was turned upright: its EXIF block says so too. One that can't is left out,
    /// or the picture would be turned again.
    pub(crate) fn turned_upright(&mut self) {
        let exif = self.exif.take();
        self.exif = exif.and_then(|x| with_tiff_orientation(&x, 1));
    }
}

/// A TIFF structure's numbers, in its byte order.
struct Tiff<'a> {
    d: &'a [u8],
    le: bool,
}

/// The tag that leads to where the photo was taken.
const GPS: u16 = 0x8825;

/// One entry of an IFD: its tag, type, count and where its value is.
#[derive(Clone, Copy)]
struct Field {
    tag: u16,
    kind: u16,
    count: u32,
    at: usize,
}

/// How many bytes `count` values of this kind take.
fn size_of(kind: u16, count: u32) -> usize {
    let one: usize = match kind {
        1 | 2 | 6 | 7 => 1,
        3 | 8 => 2,
        4 | 9 | 11 => 4,
        _ => 8,
    };
    one.saturating_mul(count as usize)
}

impl Field {
    fn size(self) -> usize {
        size_of(self.kind, self.count)
    }
}

impl<'a> Tiff<'a> {
    fn new(d: &'a [u8]) -> Option<Self> {
        let le = match d.get(..4)? {
            [b'I', b'I', 42, 0] => true,
            [b'M', b'M', 0, 42] => false,
            _ => return None,
        };
        Some(Tiff { d, le })
    }

    fn u16(&self, at: usize) -> Option<u16> {
        let b: [u8; 2] = self.d.get(at..at + 2)?.try_into().ok()?;
        Some(if self.le {
            u16::from_le_bytes(b)
        } else {
            u16::from_be_bytes(b)
        })
    }

    fn u32(&self, at: usize) -> Option<u32> {
        let b: [u8; 4] = self.d.get(at..at + 4)?.try_into().ok()?;
        Some(if self.le {
            u32::from_le_bytes(b)
        } else {
            u32::from_be_bytes(b)
        })
    }

    fn first_ifd(&self) -> Option<usize> {
        Some(self.u32(4)? as usize)
    }

    /// The entries of the IFD at `at`.
    fn ifd(&self, at: usize) -> Vec<Field> {
        let Some(n) = self.u16(at) else {
            return vec![];
        };
        (0..n as usize)
            .map_while(|i| {
                let e = at + 2 + i * 12;
                let (tag, kind, count) = (self.u16(e)?, self.u16(e + 2)?, self.u32(e + 4)?);
                let size = size_of(kind, count);
                let at = if size <= 4 {
                    e + 8
                } else {
                    self.u32(e + 8)? as usize
                };
                Some(Field {
                    tag,
                    kind,
                    count,
                    at,
                })
            })
            .collect()
    }

    fn find(&self, ifd: &[Field], tag: u16) -> Option<Field> {
        ifd.iter().find(|f| f.tag == tag).copied()
    }

    fn text(&self, f: Field) -> Option<String> {
        let b = self.d.get(f.at..f.at + f.count as usize)?;
        let s = String::from_utf8_lossy(b);
        let s = s.trim_matches(|c: char| c == '\0' || c.is_whitespace());
        (!s.is_empty()).then(|| s.to_string())
    }

    /// A number: the first of a short, long or (signed) rational.
    fn num(&self, f: Field) -> Option<f64> {
        self.nums(f).first().copied()
    }

    fn nums(&self, f: Field) -> Vec<f64> {
        (0..f.count as usize)
            .map_while(|i| match f.kind {
                1 | 7 => self.d.get(f.at + i).map(|b| *b as f64),
                3 => self.u16(f.at + i * 2).map(|v| v as f64),
                4 => self.u32(f.at + i * 4).map(|v| v as f64),
                9 => self.u32(f.at + i * 4).map(|v| v as i32 as f64),
                5 | 10 => {
                    let (a, b) = (self.u32(f.at + i * 8)?, self.u32(f.at + i * 8 + 4)?);
                    let (a, b) = if f.kind == 10 {
                        (a as i32 as f64, b as i32 as f64)
                    } else {
                        (a as f64, b as f64)
                    };
                    Some(if b == 0. { 0. } else { a / b })
                }
                _ => None,
            })
            .collect()
    }
}

/// A photo's details from the EXIF block in `head` (the start of the file), as (label, value)
/// in the order they're shown; empty when it has none.
pub fn details(head: &[u8]) -> Vec<(&'static str, String)> {
    raw_exif(head).map_or_else(Vec::new, |raw| details_of(&raw))
}

fn details_of(raw: &[u8]) -> Vec<(&'static str, String)> {
    let Some(t) = Tiff::new(raw) else {
        return vec![];
    };
    let ifd0 = t.first_ifd().map(|at| t.ifd(at)).unwrap_or_default();
    let sub = |tag| {
        t.find(&ifd0, tag)
            .and_then(|f| t.num(f))
            .map(|at| t.ifd(at as usize))
            .unwrap_or_default()
    };
    let (ex, gps) = (sub(0x8769), sub(0x8825));
    let text = |ifd: &[Field], tag| t.find(ifd, tag).and_then(|f| t.text(f));
    let num = |ifd: &[Field], tag| t.find(ifd, tag).and_then(|f| t.num(f));
    let mut out = vec![];
    let make = text(&ifd0, 0x010F).unwrap_or_default();
    let model = text(&ifd0, 0x0110).unwrap_or_default();
    let camera = if model.to_lowercase().starts_with(&make.to_lowercase()) {
        model
    } else {
        format!("{make} {model}").trim().to_string()
    };
    if !camera.is_empty() {
        out.push(("Camera", camera));
    }
    if let Some(lens) = text(&ex, 0xA434) {
        out.push(("Lens", lens));
    }
    if let Some(when) = text(&ex, 0x9003).or_else(|| text(&ifd0, 0x0132)) {
        out.push(("Taken", exif_date(&when)));
    }
    if let Some(s) = num(&ex, 0x829A).filter(|s| *s > 0.) {
        out.push(("Exposure", exposure(s)));
    }
    if let Some(f) = num(&ex, 0x829D).filter(|f| *f > 0.) {
        out.push(("Aperture", format!("f/{}", trim_num(f, 1))));
    }
    if let Some(iso) = num(&ex, 0x8827).filter(|i| *i > 0.) {
        out.push(("ISO", format!("{iso:.0}")));
    }
    if let Some(mm) = num(&ex, 0x920A).filter(|m| *m > 0.) {
        let mut s = format!("{} mm", trim_num(mm, 1));
        if let Some(eq) = num(&ex, 0xA405).filter(|m| *m > 0.) {
            s.push_str(&format!(" ({eq:.0} mm on 35 mm film)"));
        }
        out.push(("Focal length", s));
    }
    if let Some(ev) = num(&ex, 0x9204).filter(|e| e.abs() > 0.01) {
        out.push(("Exposure bias", format!("{ev:+.1} EV")));
    }
    if let Some(flash) = num(&ex, 0x9209) {
        let fired = (flash as u32) & 1 == 1;
        out.push(("Flash", if fired { "Fired" } else { "Didn't fire" }.into()));
    }
    if let Some(sw) = text(&ifd0, 0x0131) {
        out.push(("Software", sw));
    }
    let coord = |val: u16, refr: u16| -> Option<(f64, String)> {
        let v = t.nums(t.find(&gps, val)?);
        let deg = v.first()? + v.get(1).unwrap_or(&0.) / 60. + v.get(2).unwrap_or(&0.) / 3600.;
        Some((deg, text(&gps, refr).unwrap_or_default()))
    };
    if let (Some((lat, ns)), Some((lon, ew))) = (coord(2, 1), coord(4, 3))
        && (lat != 0. || lon != 0.)
    {
        let mut s = format!(
            "{lat:.5}° {}, {lon:.5}° {}",
            if ns == "S" { "S" } else { "N" },
            if ew == "W" { "W" } else { "E" }
        );
        if let Some(alt) = num(&gps, 6) {
            let below = num(&gps, 5).is_some_and(|r| r == 1.);
            s.push_str(&format!(", {}{alt:.0} m", if below { "−" } else { "" }));
        }
        out.push(("Place", s));
    }
    out
}

/// "2024:05:01 10:00:00" as "2024-05-01 10:00:00".
fn exif_date(s: &str) -> String {
    match s.split_once(' ') {
        Some((d, t)) => format!("{} {t}", d.replace(':', "-")),
        None => s.replace(':', "-"),
    }
}

/// An exposure time as a camera shows it: "1/250 s", "0.5 s", "2 s".
fn exposure(s: f64) -> String {
    if s < 0.5 {
        format!("1/{:.0} s", 1. / s)
    } else {
        format!("{} s", trim_num(s, 1))
    }
}

/// `v` with at most `places` decimals, without trailing zeros.
fn trim_num(v: f64, places: usize) -> String {
    let s = format!("{v:.places$}");
    if s.contains('.') {
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    } else {
        s
    }
}

/// How many pixels of each level (0–255) a picture has, in red, green, blue and brightness.
#[derive(Clone, Debug, PartialEq)]
pub struct Histogram {
    pub r: [u32; 256],
    pub g: [u32; 256],
    pub b: [u32; 256],
    pub l: [u32; 256],
}

/// The histogram of pixels in BGRA order (as GPUI draws them). A big picture is sampled: about
/// two million pixels are counted, evenly spread.
pub fn histogram(bgra: &[u8]) -> Histogram {
    let mut h = Histogram {
        r: [0; 256],
        g: [0; 256],
        b: [0; 256],
        l: [0; 256],
    };
    let px = bgra.as_chunks::<4>().0;
    let step = (px.len() / 2_000_000).max(1);
    for p in px.iter().step_by(step) {
        let (b, g, r) = (p[0] as usize, p[1] as usize, p[2] as usize);
        h.r[r] += 1;
        h.g[g] += 1;
        h.b[b] += 1;
        // Rec. 709 brightness, in 1/256ths.
        h.l[(54 * r + 183 * g + 19 * b) >> 8] += 1;
    }
    h
}

/// The EXIF orientation of a picture shown as orientation `o` turned `turns` quarter turns to the
/// right more. 1, 6, 3, 8 are turns of 0–3 quarters; 2, 7, 4, 5 the same of the mirrored picture.
/// With `MIRROR` in `turns`, mirrored (left for right) after those turns.
pub fn turned_orientation(o: u8, turns: u8) -> u8 {
    const PLAIN: [u8; 4] = [1, 6, 3, 8];
    const MIRRORED: [u8; 4] = [2, 7, 4, 5];
    let (row, other, k) = match PLAIN.iter().position(|x| *x == o) {
        Some(k) => (PLAIN, MIRRORED, k),
        None => match MIRRORED.iter().position(|x| *x == o) {
            Some(k) => (MIRRORED, PLAIN, k),
            None => (PLAIN, MIRRORED, 0),
        },
    };
    let k = (k + (turns % 4) as usize) % 4;
    if turns & MIRROR == 0 {
        return row[k];
    }
    // Mirrored after being turned k: the other row, turned the other way.
    other[(4 - k) % 4]
}

/// The bit of a picture's or video's turns that mirrors it (left for right) after its quarter
/// turns to the right, the two bits below. Kept below 8: each way a picture can be shown.
pub const MIRROR: u8 = 4;

/// `turns` turned `by` quarters more to the right (left when below 0), as the picture looks.
pub fn turn_by(turns: u8, by: i8) -> u8 {
    // Mirrored, the picture turns the other way round its own pixels.
    let by = if turns & MIRROR != 0 { -by } else { by };
    ((turns % 4) as i8 + by).rem_euclid(4) as u8 | (turns & MIRROR)
}

/// `turns` mirrored left for right as the picture looks, or put back.
pub fn mirror(turns: u8) -> u8 {
    turns ^ MIRROR
}

/// `turns` flipped upside down as the picture looks, or put back: half a turn, mirrored.
pub fn flip(turns: u8) -> u8 {
    ((turns % 4 + 2) % 4) | ((turns ^ MIRROR) & MIRROR)
}

/// `img` turned as `turns` says.
pub fn oriented(img: image::DynamicImage, turns: u8) -> image::DynamicImage {
    let img = match turns % 4 {
        1 => img.rotate90(),
        2 => img.rotate180(),
        3 => img.rotate270(),
        _ => img,
    };
    if turns & MIRROR != 0 {
        img.fliph()
    } else {
        img
    }
}

/// A file's bytes turned `turns` quarter turns to the right, and whether nothing else changed:
/// a JPEG gets a new EXIF orientation (its picture isn't compressed again); a PNG, WebP or BMP
/// is turned and written again, losing nothing either (WebP is written lossless). Other types
/// aren't turned.
pub fn turned(data: &[u8], turns: u8) -> Result<Vec<u8>, String> {
    let format = image::guess_format(data).map_err(|_| "Not a picture this can turn.")?;
    match format {
        image::ImageFormat::Jpeg => {
            let o = turned_orientation(orientation(data), turns);
            with_orientation(data, o).ok_or_else(|| "This JPEG's EXIF block can't be read.".into())
        }
        image::ImageFormat::Png | image::ImageFormat::WebP | image::ImageFormat::Bmp => {
            let img =
                image::load_from_memory_with_format(data, format).map_err(|e| e.to_string())?;
            // One with an orientation too is turned from how it looks.
            let img = upright(img, orientation(data));
            let mut carried = Carried::of(data);
            carried.turned_upright();
            encode(&oriented(img, turns), format, QUALITY, carried)
        }
        _ => Err("Only JPEG, PNG, WebP and BMP pictures can be turned and saved.".into()),
    }
}

/// `img` in `format` (a JPEG at `quality`, on white where it can be seen through), with what it
/// `carried`: a BMP can't.
pub(crate) fn encode(
    img: &DynamicImage,
    format: image::ImageFormat,
    quality: u8,
    carried: Carried,
) -> Result<Vec<u8>, String> {
    use image::codecs::{jpeg::JpegEncoder, png::PngEncoder, webp::WebPEncoder};
    let grey = !img.color().has_color();
    // One for other colours than the picture's would garble them (a CMYK JPEG's, decoded to RGB).
    let space: &[u8] = if grey { b"GRAY" } else { b"RGB " };
    let icc = carried.icc.filter(|p| p.get(16..20) == Some(space));
    let mut out = Vec::new();
    fn put(
        img: &DynamicImage,
        mut enc: impl ImageEncoder,
        exif: Option<Vec<u8>>,
        icc: Option<Vec<u8>>,
    ) -> Result<(), String> {
        if let Some(x) = exif {
            let _ = enc.set_exif_metadata(x);
        }
        if let Some(x) = icc {
            let _ = enc.set_icc_profile(x);
        }
        img.write_with_encoder(enc).map_err(|e| e.to_string())
    }
    match format {
        image::ImageFormat::Jpeg => {
            // A JPEG's segment holds no more.
            if carried.exif.as_ref().is_some_and(|x| x.len() > 65_000) {
                return Err("Its details (EXIF) are too big for a JPEG.".into());
            }
            let rgb = match img.color().has_alpha() {
                true => crate::files::picture::on_white(img.clone()),
                false => img.to_rgb8(),
            };
            let flat = DynamicImage::ImageRgb8(rgb);
            let flat = match grey {
                true => DynamicImage::ImageLuma8(flat.into_luma8()),
                false => flat,
            };
            let enc = JpegEncoder::new_with_quality(&mut out, quality);
            put(&flat, enc, carried.exif, icc)?;
        }
        image::ImageFormat::Png => put(img, PngEncoder::new(&mut out), carried.exif, icc)?,
        image::ImageFormat::WebP => {
            // It has 8 bits a colour, and no grey.
            let img = match img.color().has_alpha() {
                true => DynamicImage::ImageRgba8(img.to_rgba8()),
                false => DynamicImage::ImageRgb8(img.to_rgb8()),
            };
            let icc = icc.filter(|_| !grey);
            put(&img, WebPEncoder::new_lossless(&mut out), carried.exif, icc)?
        }
        f => img
            .write_to(&mut Cursor::new(&mut out), f)
            .map_err(|e| e.to_string())?,
    }
    Ok(out)
}

/// An EXIF block without where the photo was taken: what's in its GPS block is cleared, and the
/// entry that leads there taken out. None when the block can't be read.
pub fn without_place(tiff: &[u8]) -> Option<Vec<u8>> {
    let t = Tiff::new(tiff)?;
    let first = t.first_ifd()?;
    let ifd = t.ifd(first);
    let mut out = tiff.to_vec();
    let Some(k) = ifd.iter().position(|f| f.tag == GPS) else {
        // One past a damaged entry would be missed.
        return (ifd.len() == t.u16(first)? as usize).then_some(out);
    };
    let gps = t.u32(ifd[k].at)? as usize;
    let place = t.ifd(gps);
    let count = t.u16(gps)? as usize;
    if place.len() != count {
        return None;
    }
    for f in place {
        let end = f.at.checked_add(f.size())?;
        out.get_mut(f.at..end)?.fill(0);
    }
    let entries = count * 12;
    out.get_mut(gps..gps + 2 + entries)?.fill(0);
    // The entries after it, and where the next IFD is, move up.
    let n = t.u16(first)? as usize;
    let (at, end) = (first + 2 + k * 12, first + 2 + n * 12 + 4);
    let after = tiff.get(at + 12..end)?.to_vec();
    out[at..end - 12].copy_from_slice(&after);
    out[end - 12..end].fill(0);
    let n = (n - 1) as u16;
    let n = if t.le {
        n.to_le_bytes()
    } else {
        n.to_be_bytes()
    };
    out[first..first + 2].copy_from_slice(&n);
    // Read again: a damaged block can name the place twice, or keep it over its own header. It
    // ends, as each time there's an entry less.
    match Tiff::new(&out).and_then(|t| t.first_ifd()) {
        Some(at) if at == first => without_place(&out),
        _ => None,
    }
}

/// A JPEG with EXIF orientation `o`: the value changed where it is; else, with an EXIF block
/// but no orientation, a copy of its first IFD with one added, put at the block's end (so no
/// other offset moves); else a new EXIF block holding only the orientation. None when the block
/// can't be read, or would grow past a JPEG segment's 64 KB.
pub fn with_orientation(data: &[u8], o: u8) -> Option<Vec<u8>> {
    if data.get(..2)? != [0xFF, 0xD8] {
        return None;
    }
    // The segments before the picture: where an EXIF block is, or where one goes (after JFIF).
    let mut at = 2;
    let mut insert = 2;
    loop {
        let marker = *data.get(at + 1)?;
        if data[at] != 0xFF || marker == 0xDA || marker == 0xD9 {
            break;
        }
        let len = u16::from_be_bytes(data.get(at + 2..at + 4)?.try_into().ok()?) as usize;
        let body = data.get(at + 4..at + 2 + len)?;
        if marker == 0xE1 && body.starts_with(b"Exif\0\0") {
            let tiff = with_tiff_orientation(&body[6..], o)?;
            let mut seg = b"Exif\0\0".to_vec();
            seg.extend(tiff);
            return splice_segment(data, at, at + 2 + len, &seg);
        }
        if marker == 0xE0 {
            insert = at + 2 + len;
        }
        at += 2 + len;
    }
    // MM, 42, IFD at 8; one entry: orientation, a short; no next IFD.
    let mut seg = b"Exif\0\0MM\0\x2a\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01".to_vec();
    seg.extend([0, o, 0, 0, 0, 0, 0, 0]);
    splice_segment(data, insert, insert, &seg)
}

/// `data` with bytes `from..to` replaced by an APP1 segment holding `body`.
fn splice_segment(data: &[u8], from: usize, to: usize, body: &[u8]) -> Option<Vec<u8>> {
    let len = u16::try_from(body.len() + 2).ok()?;
    let mut out = Vec::with_capacity(data.len() + body.len() + 4);
    out.extend(&data[..from]);
    out.extend([0xFF, 0xE1]);
    out.extend(len.to_be_bytes());
    out.extend(body);
    out.extend(&data[to..]);
    Some(out)
}

/// A TIFF structure (an EXIF block) with orientation `o` in its first IFD.
fn with_tiff_orientation(tiff: &[u8], o: u8) -> Option<Vec<u8>> {
    let t = Tiff::new(tiff)?;
    let first = t.first_ifd()?;
    let ifd = t.ifd(first);
    let mut out = tiff.to_vec();
    let put16 = |out: &mut Vec<u8>, at: usize, v: u16| {
        let b = if t.le {
            v.to_le_bytes()
        } else {
            v.to_be_bytes()
        };
        out.get_mut(at..at + 2)
            .map(|s| s.copy_from_slice(&b))
            .is_some()
    };
    let put32 = |out: &mut Vec<u8>, v: u32| {
        out.extend(if t.le {
            v.to_le_bytes()
        } else {
            v.to_be_bytes()
        })
    };
    if let Some(f) = t.find(&ifd, 0x0112).filter(|f| f.kind == 3) {
        return put16(&mut out, f.at, o as u16).then_some(out);
    }
    // A new first IFD at the end (on a word boundary), its entries in tag order.
    let n = t.u16(first)? as usize;
    let next = t.u32(first + 2 + n * 12)?;
    if out.len() % 2 == 1 {
        out.push(0);
    }
    let new_at = u32::try_from(out.len()).ok()?;
    let mut entries: Vec<Vec<u8>> = (0..n)
        .map(|i| {
            tiff.get(first + 2 + i * 12..first + 14 + i * 12)
                .map(|e| e.to_vec())
        })
        .collect::<Option<_>>()?;
    let mut mine = vec![0u8; 12];
    put16(&mut mine, 0, 0x0112);
    put16(&mut mine, 2, 3);
    let one = if t.le {
        1u32.to_le_bytes()
    } else {
        1u32.to_be_bytes()
    };
    mine[4..8].copy_from_slice(&one);
    put16(&mut mine, 8, o as u16);
    let tag = |e: &Vec<u8>| {
        if t.le {
            u16::from_le_bytes([e[0], e[1]])
        } else {
            u16::from_be_bytes([e[0], e[1]])
        }
    };
    let k = entries.partition_point(|e| tag(e) < 0x0112);
    entries.insert(k, mine);
    let count = (n + 1) as u16;
    out.extend(if t.le {
        count.to_le_bytes()
    } else {
        count.to_be_bytes()
    });
    for e in entries {
        out.extend(e);
    }
    put32(&mut out, next);
    let at = if t.le {
        new_at.to_le_bytes()
    } else {
        new_at.to_be_bytes()
    };
    out[4..8].copy_from_slice(&at);
    Some(out)
}

/// What to make of a picture for Save a copy: turned, cut to `crop` (left, top, width, height,
/// as shares of the turned picture) and resized.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Edit {
    pub turns: u8,
    pub crop: Option<[f32; 4]>,
    pub size: Resize,
}

/// The size of a copy, after its crop.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Resize {
    /// A share of the cropped picture's size (at most 1), its sides in the same ratio.
    Share(f32),
    /// Exactly so many pixels across and down, larger or smaller.
    To(u32, u32),
}

/// The most pixels a copy may have on a side: as many as a picture is shown at.
pub const COPY_SIDE_MAX: u32 = super::thumbs::SIDE_MAX;

/// The picture `data` changed as `edit` says, upright, in its own type (JPEG, PNG, WebP or BMP;
/// others as PNG), with its extension. It keeps its colours' profile and its EXIF block, the
/// orientation there set upright.
pub fn edited(data: &[u8], edit: Edit) -> Result<(Vec<u8>, &'static str), String> {
    let format = image::guess_format(data).map_err(|_| "Not a picture this can change.")?;
    let img = image::load_from_memory(data).map_err(|e| e.to_string())?;
    let img = upright(img, orientation(data));
    let img = oriented(img, edit.turns);
    let img = match edit.crop {
        Some([l, t, w, h]) => {
            let (iw, ih) = (img.width() as f32, img.height() as f32);
            let x = (l.clamp(0., 1.) * iw).round() as u32;
            let y = (t.clamp(0., 1.) * ih).round() as u32;
            let cw = ((w * iw).round() as u32).clamp(1, img.width().saturating_sub(x).max(1));
            let ch = ((h * ih).round() as u32).clamp(1, img.height().saturating_sub(y).max(1));
            img.crop_imm(x, y, cw, ch)
        }
        None => img,
    };
    let img = match edit.size {
        Resize::Share(s) if s < 0.999 => {
            let side = ((img.width().max(img.height()) as f32 * s).round() as u32).max(1);
            shrunk(&img, side)
        }
        Resize::Share(_) => img,
        Resize::To(w, h) => {
            if w.max(h) > COPY_SIDE_MAX {
                return Err(format!(
                    "A copy can be at most {COPY_SIDE_MAX} pixels on a side."
                ));
            }
            resized(&img, w, h)
        }
    };
    let (format, ext) = match format {
        image::ImageFormat::Jpeg => (format, "jpg"),
        image::ImageFormat::WebP => (format, "webp"),
        image::ImageFormat::Bmp => (format, "bmp"),
        _ => (image::ImageFormat::Png, "png"),
    };
    let mut carried = Carried::of(data);
    carried.turned_upright();
    Ok((encode(&img, format, QUALITY, carried)?, ext))
}

/// The side of the tiles a picture too big for one texture is drawn in.
pub const TILE: u32 = 4096;

/// The picture `path` at its own size, upright and turned `turns` quarter turns to the right
/// more: for drawing in tiles (`tiles`) when it's bigger than a texture can be.
pub fn full_size(
    dev: &crate::device::Device,
    path: &str,
    size: u64,
    turns: u8,
) -> Result<image::RgbaImage, String> {
    if size > super::thumbs::PREVIEW_MAX {
        return Err("Too big to show at full size".into());
    }
    let (data, _) = dev.read(path).map_err(|e| e.to_string())?;
    let img = image::load_from_memory(&data).map_err(|e| e.to_string())?;
    let img = upright(img, orientation(&data));
    Ok(oriented(img, turns).into_rgba8())
}

/// `img` cut into tiles no bigger than `side`×`side`, as (left, top, tile), row by row.
pub fn tiles(img: &image::RgbaImage, side: u32) -> Vec<(u32, u32, image::RgbaImage)> {
    let side = side.max(1);
    let (w, h) = img.dimensions();
    let mut out = vec![];
    for y in (0..h).step_by(side as usize) {
        for x in (0..w).step_by(side as usize) {
            let (tw, th) = (side.min(w - x), side.min(h - y));
            out.push((
                x,
                y,
                image::imageops::crop_imm(img, x, y, tw, th).to_image(),
            ));
        }
    }
    out
}

/// The name for an edited copy of `name`, with extension `ext`: "beach (edited).jpg", then
/// "beach (edited 2).jpg" and on as `n` grows.
pub fn edited_name(name: &str, ext: &str, n: u32) -> String {
    let stem = name.rsplit_once('.').map_or(name, |(s, _)| s);
    if n <= 1 {
        format!("{stem} (edited).{ext}")
    } else {
        format!("{stem} (edited {n}).{ext}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn jpeg(w: u32, h: u32) -> Vec<u8> {
        let img = DynamicImage::new_rgb8(w, h);
        encode(&img, image::ImageFormat::Jpeg, QUALITY, Carried::default()).unwrap()
    }

    #[test]
    fn orientations_turn_and_keep_their_mirror() {
        assert_eq!(turned_orientation(1, 1), 6);
        assert_eq!(turned_orientation(6, 1), 3);
        assert_eq!(turned_orientation(8, 1), 1);
        assert_eq!(turned_orientation(2, 1), 7);
        assert_eq!(turned_orientation(5, 1), 2);
        assert_eq!(turned_orientation(0, 3), 8);
    }

    #[test]
    fn a_jpeg_is_turned_by_its_orientation_alone() {
        let plain = jpeg(40, 20);
        // No EXIF block: one is put in, the picture's bytes kept.
        let once = turned(&plain, 1).unwrap();
        assert_eq!(orientation(&once), 6);
        assert_eq!(once.len(), plain.len() + 36);
        assert!(once.ends_with(&plain[plain.len() - 200..]));
        // Turned again: the value changes in place.
        let twice = turned(&once, 1).unwrap();
        assert_eq!(orientation(&twice), 3);
        assert_eq!(twice.len(), once.len());
        // And it reads upright, as shown.
        let img = upright(image::load_from_memory(&once).unwrap(), orientation(&once));
        assert_eq!((img.width(), img.height()), (20, 40));
    }

    #[test]
    fn an_orientation_is_added_to_an_exif_block_without_one() {
        // An EXIF block with only Make ("Ab"), little-endian.
        let mut tiff = b"II\x2a\0\x08\0\0\0\x01\0\x0f\x01\x02\0\x03\0\0\0Ab\0\0\0\0\0\0".to_vec();
        tiff.extend(b"junk");
        let out = with_tiff_orientation(&tiff, 8).unwrap();
        let t = Tiff::new(&out).unwrap();
        let ifd = t.ifd(t.first_ifd().unwrap());
        assert_eq!(
            ifd.iter().map(|f| f.tag).collect::<Vec<_>>(),
            [0x010F, 0x0112]
        );
        assert_eq!(t.num(t.find(&ifd, 0x0112).unwrap()), Some(8.));
        assert_eq!(t.text(t.find(&ifd, 0x010F).unwrap()).as_deref(), Some("Ab"));
    }

    #[test]
    fn details_name_the_camera_and_exposure() {
        // Big-endian: IFD0 with Make, Model and the EXIF IFD; that with exposure and f-number.
        let mut t = b"MM\0\x2a\0\0\0\x08".to_vec();
        let be16 = |v: u16| v.to_be_bytes().to_vec();
        let be32 = |v: u32| v.to_be_bytes().to_vec();
        let entry = |tag: u16, kind: u16, count: u32, val: u32| {
            [be16(tag), be16(kind), be32(count), be32(val)].concat()
        };
        // IFD0 at 8: 3 entries (8 + 2 + 36 + 4 = 50).
        t.extend(be16(3));
        t.extend(entry(0x010F, 2, 4, u32::from_be_bytes(*b"Cam\0")));
        t.extend(entry(0x0110, 2, 4, u32::from_be_bytes(*b"X1\0\0")));
        t.extend(entry(0x8769, 4, 1, 50));
        t.extend(be32(0));
        // EXIF IFD at 50: 2 entries, values at 50 + 2 + 24 + 4 = 80.
        t.extend(be16(2));
        t.extend(entry(0x829A, 5, 1, 80));
        t.extend(entry(0x829D, 5, 1, 88));
        t.extend(be32(0));
        t.extend([be32(1), be32(250), be32(28), be32(10)].concat());
        let d = details_of(&t);
        assert_eq!(
            d,
            [
                ("Camera", "Cam X1".to_string()),
                ("Exposure", "1/250 s".into()),
                ("Aperture", "f/2.8".into())
            ]
        );
    }

    #[test]
    fn a_picture_is_cut_into_tiles_that_cover_it() {
        let img = image::RgbaImage::from_fn(10, 5, |x, y| image::Rgba([x as u8, y as u8, 0, 255]));
        let t = tiles(&img, 4);
        let places: Vec<_> = t
            .iter()
            .map(|(x, y, i)| (*x, *y, i.width(), i.height()))
            .collect();
        assert_eq!(
            places,
            [
                (0, 0, 4, 4),
                (4, 0, 4, 4),
                (8, 0, 2, 4),
                (0, 4, 4, 1),
                (4, 4, 4, 1),
                (8, 4, 2, 1)
            ]
        );
        assert_eq!(t[5].2.get_pixel(1, 0).0, [9, 4, 0, 255]);
    }

    #[test]
    fn a_histogram_counts_each_channel() {
        let h = histogram(&[0, 128, 255, 255, 0, 128, 255, 255]);
        assert_eq!((h.r[255], h.g[128], h.b[0]), (2, 2, 2));
        assert_eq!(h.l.iter().sum::<u32>(), 2);
    }

    #[test]
    fn a_copy_is_cropped_scaled_and_named() {
        let (out, ext) = edited(
            &jpeg(100, 50),
            Edit {
                turns: 1,
                crop: Some([0., 0., 1., 0.5]),
                size: Resize::Share(0.5),
            },
        )
        .unwrap();
        assert_eq!(ext, "jpg");
        let img = image::load_from_memory(&out).unwrap();
        assert_eq!((img.width(), img.height()), (25, 25));
        // Typed sizes: larger, and in another ratio.
        for (w, h) in [(300, 150), (40, 90)] {
            let (out, _) = edited(
                &jpeg(100, 50),
                Edit {
                    turns: 0,
                    crop: None,
                    size: Resize::To(w, h),
                },
            )
            .unwrap();
            let img = image::load_from_memory(&out).unwrap();
            assert_eq!((img.width(), img.height()), (w, h));
        }
        let too_big = Edit {
            turns: 0,
            crop: None,
            size: Resize::To(COPY_SIDE_MAX + 1, 10),
        };
        assert!(edited(&jpeg(100, 50), too_big).is_err());
        assert_eq!(edited_name("a.b.JPG", "jpg", 1), "a.b (edited).jpg");
        assert_eq!(edited_name("a", "png", 3), "a (edited 3).png");
    }

    #[test]
    fn mirrored_and_flipped_turns_compose() {
        use super::{MIRROR, flip, mirror, turn_by, turned_orientation};
        // Mirroring a plain picture: EXIF 2; flipping it: 4 (upside down mirrored).
        assert_eq!(turned_orientation(1, MIRROR), 2);
        assert_eq!(turned_orientation(1, flip(0)), 4);
        // Mirrored twice, or flipped twice, it's back.
        assert_eq!(mirror(mirror(3)), 3);
        assert_eq!(flip(flip(5)), 5);
        // Turned right then mirrored: EXIF 5 (transposed); and from there, mirrored back.
        assert_eq!(turned_orientation(1, 1 | MIRROR), 5);
        assert_eq!(turned_orientation(5, MIRROR), 6);
        // A mirrored picture turned right as it looks is three quarters round its own pixels.
        assert_eq!(turn_by(MIRROR, 1), 3 | MIRROR);
        // Every way shown matches turning the pixels.
        let img = image::DynamicImage::ImageRgba8(image::RgbaImage::from_fn(3, 2, |x, y| {
            image::Rgba([x as u8, y as u8, 0, 255])
        }));
        for q in 0..8 {
            let o = turned_orientation(1, q);
            assert_eq!(
                super::upright(img.clone(), o).to_rgba8(),
                super::oriented(img.clone(), q).to_rgba8(),
                "{q}"
            );
        }
    }

    #[test]
    fn a_place_named_twice_is_gone_and_a_wrecked_block_is_dropped() {
        // Two entries lead to a place, each with a latitude of its own.
        let mut t = b"II\x2a\0\x08\0\0\0\x02\0".to_vec();
        t.extend(b"\x25\x88\x04\0\x01\0\0\0\x26\0\0\0");
        t.extend(b"\x25\x88\x04\0\x01\0\0\0\x38\0\0\0");
        t.extend(b"\0\0\0\0");
        for at in [0x4a_u8, 0x62] {
            t.extend(b"\x01\0\x02\0\x05\0\x03\0\0\0");
            t.extend([at, 0, 0, 0, 0, 0, 0, 0]);
        }
        t.extend(b"LATITUDELATITUDELATITUDELONGITUDLONGITUDLONGITUD");
        let out = super::without_place(&t).unwrap();
        assert!(!out.windows(4).any(|w| w == b"LATI" || w == b"LONG"));
        // The place's own bytes are said to be the block's header.
        let mut t = b"II\x2a\0\x08\0\0\0\x01\0\x25\x88\x04\0\x01\0\0\0\x1a\0\0\0".to_vec();
        t.extend(b"\0\0\0\0\x01\0\x02\0\x05\0\x03\0\0\0\0\0\0\0\0\0\0\0");
        assert_eq!(super::without_place(&t), None);
    }
}
