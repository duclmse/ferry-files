//! Camera RAW files' embedded previews: where in the file the JPEG the camera made from the
//! sensor's picture is, so a thumbnail or a similar pictures search can use it without
//! decoding the RAW. Most RAW formats are TIFF inside (DNG, Canon's CR2, Nikon's NEF, Sony's
//! ARW, Olympus' ORF, Panasonic's RW2, Pentax's PEF, Samsung's SRW); Fuji's RAF has a header
//! of its own; Canon's CR3 is ISO media boxes, the JPEG one of its tracks.
//!
//! The file is read a piece at a time through a callback, so a phone's or a server's RAW is
//! read only where its directories and its preview are.

/// The extensions of the RAW files read here.
pub const EXTS: &[&str] = &[
    "dng", "cr2", "nef", "nrw", "arw", "sr2", "srf", "orf", "rw2", "raw", "pef", "srw", "raf",
    "cr3",
];

/// Whether a file of this name is a RAW file read here.
pub fn is_raw(name: &str) -> bool {
    name.rsplit_once('.')
        .is_some_and(|(_, e)| EXTS.contains(&e.to_ascii_lowercase().as_str()))
}

/// A RAW file's biggest embedded JPEG.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Preview {
    /// Where the JPEG is in the file, and how long.
    pub at: u64,
    pub len: u64,
    /// The EXIF orientation of the photo, None when the JPEG's own EXIF says it.
    pub orientation: Option<u8>,
    /// The biggest picture size the file's directories name (the sensor's, mostly), as stored:
    /// before turning.
    pub pixels: Option<(u32, u32)>,
}

/// The orientation the preview `jpeg` is shown at: its own EXIF's when that turns it, else the
/// RAW's.
pub fn turn(p: &Preview, jpeg: &[u8]) -> u8 {
    let own = super::exif::orientation(jpeg);
    if own > 1 {
        own
    } else {
        p.orientation.unwrap_or(1)
    }
}

/// How a piece of the file is read: `len` bytes from `at`, or fewer at its end; None when it
/// can't be read.
pub type ReadAt<'a> = dyn FnMut(u64, usize) -> Option<Vec<u8>> + 'a;

/// Directories followed at most, against loops and damaged files.
const MAX_DIRS: usize = 64;
/// Fields read at most in one directory.
const MAX_FIELDS: usize = 1024;
/// JPEG segments looked through at most for the frame's kind.
const MAX_SEGMENTS: usize = 64;
/// A smaller JPEG isn't worth decoding: a 160×120 thumbnail, at most, fits in this.
const MIN_LEN: u64 = 4 * 1024;

/// The biggest JPEG preview in the RAW file `size` bytes long that `read` reads, if any.
pub fn preview(size: u64, read: &mut ReadAt) -> Option<Preview> {
    let head = read(0, 96)?;
    if head.starts_with(b"FUJIFILMCCD-RAW ") {
        return raf(&head, size, read);
    }
    if head.get(4..12) == Some(b"ftypcrx ") {
        return cr3(size, read);
    }
    tiff(&head, size, read)
}

/// Boxes looked at most in a CR3, against loops and damaged files.
const MAX_BOXES: usize = 256;
/// The `uuid` box in a CR3's `moov` with Canon's own boxes (`CMT1`, its TIFF IFD0, among them).
const CANON_UUID: [u8; 16] = [
    0x85, 0xc0, 0xb6, 0x87, 0x82, 0x0f, 0x11, 0xe0, 0x81, 0x11, 0xf4, 0xce, 0x46, 0x2b, 0x6a, 0x48,
];

/// An ISO media box: its type, and where its contents are and how long they are.
struct Box4 {
    kind: [u8; 4],
    at: u64,
    len: u64,
}

/// The boxes from `at` to `end`, `budget` counting down every box read in the file.
fn boxes(at: u64, end: u64, budget: &mut usize, read: &mut ReadAt) -> Vec<Box4> {
    let mut out = Vec::new();
    let mut at = at;
    while at + 8 <= end && *budget > 0 {
        *budget -= 1;
        let Some(h) = read(at, 16).filter(|h| h.len() >= 8) else {
            break;
        };
        let kind: [u8; 4] = h[4..8].try_into().unwrap_or_default();
        let (head, len) = match u32::from_be_bytes(h[..4].try_into().unwrap_or_default()) {
            0 => (8, end - at),
            1 => match h.get(8..16) {
                Some(b) => (16, u64::from_be_bytes(b.try_into().unwrap_or_default())),
                None => break,
            },
            n => (8, n as u64),
        };
        if len < head || at.checked_add(len).is_none_or(|e| e > end) {
            break;
        }
        out.push(Box4 {
            kind,
            at: at + head,
            len: len - head,
        });
        at += len;
    }
    out
}

/// Canon's CR3: each track's first sample, the JPEG among them, and the orientation from `CMT1`.
fn cr3(size: u64, read: &mut ReadAt) -> Option<Preview> {
    let mut budget = MAX_BOXES;
    let budget = &mut budget;
    let top = boxes(0, size, budget, read);
    let moov = top.iter().find(|b| &b.kind == b"moov")?;
    let mut orientation = None;
    let mut pixels = None;
    let mut found: Vec<(u64, u64)> = Vec::new();
    for b in &boxes(moov.at, moov.at + moov.len, budget, read) {
        match &b.kind {
            b"uuid" if read(b.at, 16).as_deref() == Some(&CANON_UUID[..]) => {
                let canon = boxes(b.at + 16, b.at + b.len, budget, read);
                if let Some(c) = canon.iter().find(|c| &c.kind == b"CMT1") {
                    let base = c.at;
                    let mut sub = |at: u64, len: usize| read(base + at, len);
                    if let Some(t) = cmt1(c.len, &mut sub) {
                        (orientation, pixels) = t;
                    }
                }
            }
            b"trak" => {
                if let Some(s) = sample(b, budget, read) {
                    found.push(s);
                }
            }
            _ => {}
        }
    }
    found.sort_unstable_by_key(|&(at, len)| (std::cmp::Reverse(len), at));
    found.into_iter().find_map(|(at, len)| {
        let p = Preview {
            at,
            len,
            orientation: Some(orientation.unwrap_or(1)),
            pixels,
        };
        usable(&p, size, read).then_some(p)
    })
}

/// A track's first sample: where it is and how long, from its `stco` (or `co64`) and `stsz`.
fn sample(trak: &Box4, budget: &mut usize, read: &mut ReadAt) -> Option<(u64, u64)> {
    let (mut at, mut end) = (trak.at, trak.at + trak.len);
    for kind in [b"mdia", b"minf", b"stbl"] {
        let b = boxes(at, end, budget, read)
            .into_iter()
            .find(|c| &c.kind == kind)?;
        (at, end) = (b.at, b.at + b.len);
    }
    let stbl = boxes(at, end, budget, read);
    let be32 = |b: &[u8], o: usize| Some(u32::from_be_bytes(b.get(o..o + 4)?.try_into().ok()?));
    // Each a full box: version and flags, then the count and the first entries.
    let stsz = stbl.iter().find(|c| &c.kind == b"stsz")?;
    let z = read(stsz.at, 16)?;
    let len = match be32(&z, 4)? {
        0 if be32(&z, 8)? > 0 => be32(&z, 12)?,
        n => n,
    };
    let at = if let Some(c) = stbl.iter().find(|c| &c.kind == b"co64") {
        let b = read(c.at, 16)?;
        (be32(&b, 4)? > 0).then_some(())?;
        u64::from_be_bytes(b.get(8..16)?.try_into().ok()?)
    } else {
        let c = stbl.iter().find(|c| &c.kind == b"stco")?;
        let b = read(c.at, 12)?;
        (be32(&b, 4)? > 0).then_some(())?;
        be32(&b, 8)? as u64
    };
    Some((at, len as u64))
}

/// A photo's orientation and picture size, as a RAW's directory names them.
type Facts = (Option<u8>, Option<(u32, u32)>);

/// `CMT1`, `len` bytes of TIFF read from its start: IFD0's orientation and picture size.
fn cmt1(len: u64, read: &mut ReadAt) -> Option<Facts> {
    let head = read(0, 8)?;
    let t = Tiff {
        le: match head.get(..2)? {
            b"II" => true,
            b"MM" => false,
            _ => return None,
        },
    };
    let at = t.u32(head.get(4..)?)? as u64;
    if at >= len {
        return None;
    }
    let (fields, _) = t.dir(at, read)?;
    let value = |tag: u16| {
        fields
            .iter()
            .find(|f| f.tag == tag)
            .and_then(|f| t.first(f))
    };
    let orientation = value(0x0112)
        .map(|o| o as u8)
        .filter(|o| (1..=8).contains(o));
    let pixels = value(0x0100).zip(value(0x0101));
    Some((orientation, pixels))
}

/// Fuji's RAF: a header with the JPEG's place, which has its own EXIF.
fn raf(head: &[u8], size: u64, read: &mut ReadAt) -> Option<Preview> {
    let be = |o: usize| Some(u32::from_be_bytes(head.get(o..o + 4)?.try_into().ok()?) as u64);
    let (at, len) = (be(84)?, be(88)?);
    let p = Preview {
        at,
        len,
        orientation: None,
        pixels: None,
    };
    usable(&p, size, read).then_some(p)
}

/// A field of a TIFF directory: its tag, type, count and the four bytes of its value (or of
/// where its values are).
#[derive(Clone, Copy)]
struct Field {
    tag: u16,
    kind: u16,
    count: u32,
    value: [u8; 4],
}

struct Tiff {
    le: bool,
}

impl Tiff {
    fn u16(&self, b: &[u8]) -> Option<u16> {
        let b: [u8; 2] = b.get(..2)?.try_into().ok()?;
        Some(if self.le {
            u16::from_le_bytes(b)
        } else {
            u16::from_be_bytes(b)
        })
    }

    fn u32(&self, b: &[u8]) -> Option<u32> {
        let b: [u8; 4] = b.get(..4)?.try_into().ok()?;
        Some(if self.le {
            u32::from_le_bytes(b)
        } else {
            u32::from_be_bytes(b)
        })
    }

    /// The field's first value, when it's a SHORT or a LONG.
    fn first(&self, f: &Field) -> Option<u32> {
        match f.kind {
            3 => self.u16(&f.value).map(u32::from),
            4 | 13 => self.u32(&f.value),
            _ => None,
        }
    }

    /// Every value of a SHORT, LONG or IFD field, read from where they are when they don't fit
    /// in the field.
    fn all(&self, f: &Field, read: &mut ReadAt) -> Vec<u32> {
        let width = match f.kind {
            3 => 2,
            4 | 13 => 4,
            _ => return vec![],
        };
        let n = (f.count as usize).min(MAX_DIRS);
        let bytes = if n * width <= 4 {
            f.value.to_vec()
        } else {
            let Some(at) = self.u32(&f.value) else {
                return vec![];
            };
            read(at as u64, n * width).unwrap_or_default()
        };
        bytes
            .chunks_exact(width)
            .take(n)
            .filter_map(|c| {
                if width == 2 {
                    self.u16(c).map(u32::from)
                } else {
                    self.u32(c)
                }
            })
            .collect()
    }

    /// The directory at `at`: its fields and where the next one is (0 for none).
    fn dir(&self, at: u64, read: &mut ReadAt) -> Option<(Vec<Field>, u64)> {
        let n = (self.u16(&read(at, 2)?)? as usize).min(MAX_FIELDS);
        let body = read(at + 2, n * 12 + 4)?;
        let fields = body
            .as_chunks::<12>()
            .0
            .iter()
            .take(n)
            .filter_map(|c| {
                Some(Field {
                    tag: self.u16(c)?,
                    kind: self.u16(&c[2..])?,
                    count: self.u32(&c[4..])?,
                    value: c[8..12].try_into().ok()?,
                })
            })
            .collect();
        let next = body.get(n * 12..).and_then(|b| self.u32(b)).unwrap_or(0);
        Some((fields, next as u64))
    }
}

/// A TIFF-based RAW: every directory, its chain and its sub-directories, for JPEGs.
fn tiff(head: &[u8], size: u64, read: &mut ReadAt) -> Option<Preview> {
    let t = Tiff {
        le: match head.get(..2)? {
            b"II" => true,
            b"MM" => false,
            _ => return None,
        },
    };
    // TIFF's 42; Olympus' "RO" and "SR"; Panasonic's 0x55.
    if !matches!(t.u16(&head[2..])?, 42 | 0x4F52 | 0x5352 | 0x55) {
        return None;
    }
    let mut todo = vec![t.u32(head.get(4..)?)? as u64];
    let mut seen = Vec::new();
    let mut orientation = None;
    let mut pixels: Option<(u32, u32)> = None;
    let mut found: Vec<(u64, u64)> = Vec::new();
    while let Some(at) = todo.pop() {
        if at == 0 || at >= size || seen.contains(&at) || seen.len() >= MAX_DIRS {
            continue;
        }
        let first = seen.is_empty();
        seen.push(at);
        let Some((fields, next)) = t.dir(at, read) else {
            continue;
        };
        todo.push(next);
        let get = |tag: u16| fields.iter().find(|f| f.tag == tag);
        let value = |tag: u16| get(tag).and_then(|f| t.first(f));
        if first {
            orientation = value(0x0112)
                .map(|o| o as u8)
                .filter(|o| (1..=8).contains(o));
        }
        if let Some(f) = get(0x014A) {
            todo.extend(t.all(f, read).into_iter().map(u64::from));
        }
        if let (Some(w), Some(h)) = (value(0x0100), value(0x0101)) {
            if pixels.is_none_or(|(pw, ph)| w as u64 * h as u64 > pw as u64 * ph as u64) {
                pixels = Some((w, h));
            }
        }
        // A JPEG named as one: JPEGInterchangeFormat and its length.
        if let (Some(o), Some(n)) = (value(0x0201), value(0x0202)) {
            found.push((o as u64, n as u64));
        }
        // A picture of one strip, compressed as a JPEG (6, or 7 as DNG says it), that isn't
        // the sensor's data (a colour filter array or linear raw).
        let jpeg = matches!(value(0x0103), Some(6 | 7));
        let sensor = matches!(value(0x0106), Some(32803 | 34892));
        if jpeg && !sensor {
            if let (Some(o), Some(n)) = (get(0x0111), get(0x0117)) {
                if o.count == 1 && n.count == 1 {
                    if let (Some(o), Some(n)) = (t.first(o), t.first(n)) {
                        found.push((o as u64, n as u64));
                    }
                }
            }
        }
    }
    found.sort_unstable_by_key(|&(at, len)| (std::cmp::Reverse(len), at));
    found.dedup();
    found.into_iter().find_map(|(at, len)| {
        let p = Preview {
            at,
            len,
            orientation: Some(orientation.unwrap_or(1)),
            pixels,
        };
        usable(&p, size, read).then_some(p)
    })
}

/// Whether `p` is in the file and is a JPEG a decoder reads: baseline, extended or
/// progressive, not the lossless kind sensors' data is kept in.
fn usable(p: &Preview, size: u64, read: &mut ReadAt) -> bool {
    p.len >= MIN_LEN && p.at.checked_add(p.len).is_some_and(|end| end <= size) && frame(p, read)
}

fn frame(p: &Preview, read: &mut ReadAt) -> bool {
    if read(p.at, 2).as_deref() != Some(&[0xFF, 0xD8]) {
        return false;
    }
    let mut at = p.at + 2;
    for _ in 0..MAX_SEGMENTS {
        let Some(h) = read(at, 4) else { return false };
        if h.len() < 4 || h[0] != 0xFF {
            return false;
        }
        match h[1] {
            0xFF => at += 1,
            0xC0..=0xC2 => return true,
            // Lossless, hierarchical and arithmetic-coded frames: what decoders don't read.
            0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF => return false,
            0xD9 | 0xDA => return false,
            0x01 | 0xD0..=0xD7 => at += 2,
            _ => at += 2 + u16::from_be_bytes([h[2], h[3]]) as u64,
        }
        if at >= p.at + p.len {
            return false;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A JPEG's start, `kind` its frame marker (0xC0 baseline, 0xC3 lossless), padded to `len`.
    fn jpeg(kind: u8, len: usize) -> Vec<u8> {
        let mut j = vec![0xFF, 0xD8, 0xFF, 0xE0, 0, 4, 0, 0, 0xFF, kind, 0, 8];
        j.resize(len, 0);
        j
    }

    /// A little-endian TIFF: IFD0 (orientation 6, a 4,000-byte-strip JPEG preview at 0x201 and a
    /// SubIFD), the SubIFD a sensor's lossless JPEG strip, and IFD1 a bigger baseline strip.
    fn tiff_raw() -> (Vec<u8>, u64, u64) {
        let mut f = vec![0u8; 0x400];
        f[..8].copy_from_slice(b"II*\0\x08\0\0\0");
        let put = |f: &mut Vec<u8>, at: usize, fields: &[(u16, u16, u32, u32)], next: u32| {
            f[at..at + 2].copy_from_slice(&(fields.len() as u16).to_le_bytes());
            for (i, &(tag, kind, count, v)) in fields.iter().enumerate() {
                let o = at + 2 + i * 12;
                f[o..o + 2].copy_from_slice(&tag.to_le_bytes());
                f[o + 2..o + 4].copy_from_slice(&kind.to_le_bytes());
                f[o + 4..o + 8].copy_from_slice(&count.to_le_bytes());
                if kind == 3 {
                    f[o + 8..o + 10].copy_from_slice(&(v as u16).to_le_bytes());
                } else {
                    f[o + 8..o + 12].copy_from_slice(&v.to_le_bytes());
                }
            }
            let end = at + 2 + fields.len() * 12;
            f[end..end + 4].copy_from_slice(&next.to_le_bytes());
        };
        let small = (0x400u32, 5000u32);
        let sensor = (small.0 + small.1, 90_000u32);
        let big = (sensor.0 + sensor.1, 20_000u32);
        put(
            &mut f,
            0x08,
            &[
                (0x0100, 4, 1, 6000),
                (0x0101, 4, 1, 4000),
                (0x0112, 3, 1, 6),
                (0x014A, 4, 1, 0x100),
                (0x0201, 4, 1, small.0),
                (0x0202, 4, 1, small.1),
            ],
            0x200,
        );
        put(
            &mut f,
            0x100,
            &[
                (0x0100, 4, 1, 6016),
                (0x0101, 4, 1, 4016),
                (0x0103, 3, 1, 7),
                (0x0106, 3, 1, 32803),
                (0x0111, 4, 1, sensor.0),
                (0x0117, 4, 1, sensor.1),
            ],
            0,
        );
        put(
            &mut f,
            0x200,
            &[
                (0x0103, 3, 1, 6),
                (0x0111, 4, 1, big.0),
                (0x0117, 4, 1, big.1),
            ],
            0,
        );
        f.extend(jpeg(0xC0, small.1 as usize));
        f.extend(jpeg(0xC3, sensor.1 as usize));
        f.extend(jpeg(0xC2, big.1 as usize));
        (f, big.0 as u64, big.1 as u64)
    }

    fn reader(f: &[u8]) -> impl FnMut(u64, usize) -> Option<Vec<u8>> + '_ {
        |at, len| {
            let at = at as usize;
            f.get(at..(at + len).min(f.len())).map(<[u8]>::to_vec)
        }
    }

    #[test]
    fn the_biggest_jpeg_a_decoder_reads_is_the_preview() {
        let (f, at, len) = tiff_raw();
        let p = preview(f.len() as u64, &mut reader(&f)).unwrap();
        assert_eq!(
            p,
            Preview {
                at,
                len,
                orientation: Some(6),
                pixels: Some((6016, 4016)),
            }
        );
    }

    #[test]
    fn a_preview_past_the_end_or_lossless_is_left() {
        let (f, at, _) = tiff_raw();
        // Cut inside the big preview: the small one is what's left.
        let cut = &f[..at as usize + 100];
        let p = preview(cut.len() as u64, &mut reader(cut)).unwrap();
        assert_eq!((p.at, p.len), (0x400, 5000));
        // Only the sensor's lossless data: nothing.
        let mut lossless = f.clone();
        lossless[0x400 + 9] = 0xC3;
        let cut = &lossless[..at as usize + 100];
        assert_eq!(preview(cut.len() as u64, &mut reader(cut)), None);
    }

    #[test]
    fn a_raf_names_its_jpeg_in_its_header() {
        let mut f = b"FUJIFILMCCD-RAW 0201FF383501".to_vec();
        f.resize(0x100, 0);
        f[84..88].copy_from_slice(&0x100u32.to_be_bytes());
        f[88..92].copy_from_slice(&8000u32.to_be_bytes());
        f.extend(jpeg(0xC0, 8000));
        let p = preview(f.len() as u64, &mut reader(&f)).unwrap();
        assert_eq!((p.at, p.len, p.orientation), (0x100, 8000, None));
    }

    /// An ISO media box.
    fn iso(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut b = ((8 + body.len()) as u32).to_be_bytes().to_vec();
        b.extend(kind);
        b.extend(body);
        b
    }

    /// A track whose first sample is at `at`, `len` long: `stco`, or `co64` when `wide`.
    fn track(at: u64, len: u32, wide: bool) -> Vec<u8> {
        let mut z = vec![0; 4];
        z.extend(0u32.to_be_bytes());
        z.extend(1u32.to_be_bytes());
        z.extend(len.to_be_bytes());
        let mut c = vec![0; 4];
        c.extend(1u32.to_be_bytes());
        let co = if wide {
            c.extend(at.to_be_bytes());
            iso(b"co64", &c)
        } else {
            c.extend((at as u32).to_be_bytes());
            iso(b"stco", &c)
        };
        let stbl = iso(
            b"stbl",
            &[iso(b"stsd", &[0; 8]), iso(b"stsz", &z), co].concat(),
        );
        iso(b"trak", &iso(b"mdia", &iso(b"minf", &stbl)))
    }

    /// A CR3: Canon's `uuid` box with `CMT1` (big-endian, orientation 8), the sensor's track
    /// (not a JPEG, and bigger) and the JPEG's track, both in `mdat`.
    fn cr3_file() -> (Vec<u8>, u64) {
        let mut cmt1 = b"MM\0*\0\0\0\x08\0\x01".to_vec();
        cmt1.extend([0x01, 0x12, 0, 3, 0, 0, 0, 1, 0, 8, 0, 0]);
        cmt1.extend([0; 4]);
        let canon = iso(b"uuid", &[&CANON_UUID[..], &iso(b"CMT1", &cmt1)].concat());
        let jpeg = jpeg(0xC0, 6000);
        let sensor = vec![0x12; 9000];
        let ftyp = iso(b"ftyp", b"crx \0\0\0\x01crx isom");
        // The tracks' places depend on moov's length, which doesn't on their values.
        let moov = iso(
            b"moov",
            &[canon.clone(), track(0, 0, false), track(0, 0, true)].concat(),
        );
        let data = (ftyp.len() + moov.len()) as u64 + 8;
        let (s_at, j_at) = (data, data + sensor.len() as u64);
        let moov = iso(
            b"moov",
            &[canon, track(s_at, 9000, false), track(j_at, 6000, true)].concat(),
        );
        let f = [ftyp, moov, iso(b"mdat", &[sensor, jpeg].concat())].concat();
        (f, j_at)
    }

    #[test]
    fn a_cr3s_jpeg_is_the_track_that_is_one() {
        let (f, at) = cr3_file();
        assert!(is_raw("IMG_0001.CR3"));
        let p = preview(f.len() as u64, &mut reader(&f)).unwrap();
        assert_eq!(
            (p.at, p.len, p.orientation, p.pixels),
            (at, 6000, Some(8), None)
        );
        // A box longer than the file ends the walk, with nothing found.
        let cut = &f[..f.len() - 10];
        assert_eq!(preview(cut.len() as u64, &mut reader(cut)), None);
    }

    #[test]
    fn loops_and_other_files_end() {
        // IFD0 whose next is itself.
        let mut f = b"MM\0*\0\0\0\x08\0\0\0\0\0\x08".to_vec();
        f.resize(64, 0);
        assert_eq!(preview(f.len() as u64, &mut reader(&f)), None);
        let png = b"\x89PNG\r\n\x1a\n";
        assert_eq!(preview(8, &mut reader(png)), None);
        assert!(is_raw("IMG_0001.CR2") && is_raw("a.dng") && !is_raw("a.jpg"));
    }
}
