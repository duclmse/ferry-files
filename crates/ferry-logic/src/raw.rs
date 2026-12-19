//! Camera RAW files' embedded previews: where in the file the JPEG the camera made from the
//! sensor's picture is, so a thumbnail or a similar pictures search can use it without
//! decoding the RAW. Most RAW formats are TIFF inside (DNG, Canon's CR2, Nikon's NEF, Sony's
//! ARW, Olympus' ORF, Panasonic's RW2, Pentax's PEF, Samsung's SRW); Fuji's RAF has a header
//! of its own. Canon's CR3 (ISO media boxes) isn't read.
//!
//! The file is read a piece at a time through a callback, so a phone's or a server's RAW is
//! read only where its directories and its preview are.

/// The extensions of the RAW files read here.
pub const EXTS: &[&str] = &[
    "dng", "cr2", "nef", "nrw", "arw", "sr2", "srf", "orf", "rw2", "raw", "pef", "srw", "raf",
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
    tiff(&head, size, read)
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
