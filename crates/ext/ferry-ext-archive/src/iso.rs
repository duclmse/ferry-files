//! Disc images (`.iso`): ISO 9660 with its long names (`iso9660`), and UDF, read with
//! `libmkiso`. A disc often has both over the same files, and not always the same files: a
//! Windows install disc's ISO 9660 side has only a note that the rest is in UDF. So UDF is
//! asked first.
//!
//! Nothing in one is compressed, but for zisofs, which isn't read: a file's bytes are read in
//! place.

mod iso9660;

use std::cell::RefCell;
use std::io::{Read, SeekFrom};

use libmkiso::preservation::{Field, Metadata, NativeTimestamp};
use libmkiso::{ReadAt, UdfEntryKind, UdfLimits, UdfReader};

use crate::{ReadSeek, When, clean, length};

/// The most files and folders, and bytes of names, a disc may have: well past real ones, so
/// that a damaged image can't fill the memory.
const ENTRIES: u64 = 2_000_000;
const NAMES: u64 = 512 * 1024 * 1024;
const DEPTH: usize = 256;

/// Why a file on a disc can't be read.
const CUT_OFF: &str = "the disc image ends before it does";
const PACKED: &str = "it's compressed inside the disc image (zisofs), which Ferry doesn't read";

/// A run of a file's bytes in the image; one with no place is all zeros (UDF's gaps).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Piece {
    at: Option<u64>,
    len: u64,
}

/// A file or folder on the disc.
pub(crate) struct OnDisc {
    pub name: String,
    pub size: u64,
    pub dir: bool,
    pub changed: When,
    pieces: Vec<Piece>,
    /// Why it can't be read, when it can't.
    trouble: Option<&'static str>,
}

impl OnDisc {
    /// Where its bytes lie, when they lie in one run.
    pub fn at(&self) -> Option<u64> {
        if self.dir || self.trouble.is_some() {
            return None;
        }
        let Some(first) = self.pieces.first() else {
            return (self.size == 0).then_some(0);
        };
        let start = first.at?;
        let mut end = start;
        for p in &self.pieces {
            if p.at? != end {
                return None;
            }
            end = end.checked_add(p.len)?;
        }
        (end - start == self.size).then_some(start)
    }

    /// Its bytes, read from the image `r`.
    pub fn reader<'a>(&'a self, r: &'a mut dyn ReadSeek) -> Result<impl Read + 'a, String> {
        if let Some(why) = self.trouble {
            return Err(format!("Couldn't read {}: {why}.", self.name));
        }
        Ok(Pieces {
            r,
            left: &self.pieces,
            done: 0,
        })
    }
}

struct Pieces<'a> {
    r: &'a mut dyn ReadSeek,
    left: &'a [Piece],
    /// How much of the first piece left has been read.
    done: u64,
}

impl Read for Pieces<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        while let Some(p) = self.left.first() {
            let want = (p.len - self.done).min(buf.len() as u64) as usize;
            if want == 0 {
                if buf.is_empty() {
                    return Ok(0);
                }
                self.left = &self.left[1..];
                self.done = 0;
                continue;
            }
            let n = match p.at {
                Some(at) => {
                    if self.done == 0 {
                        self.r.seek(SeekFrom::Start(at))?;
                    }
                    self.r.read(&mut buf[..want])?
                }
                None => {
                    buf[..want].fill(0);
                    want
                }
            };
            if n == 0 {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::UnexpectedEof,
                    "the disc image ends in the middle of it",
                ));
            }
            self.done += n as u64;
            return Ok(n);
        }
        Ok(0)
    }
}

/// The image as `libmkiso` reads UDF from it: any range, through a shared reference.
struct Ranges<'a> {
    r: RefCell<&'a mut dyn ReadSeek>,
    len: u64,
}

impl ReadAt for Ranges<'_> {
    fn len(&self) -> u64 {
        self.len
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> std::io::Result<usize> {
        let mut r = self.r.borrow_mut();
        r.seek(SeekFrom::Start(offset))?;
        r.read(buf)
    }
}

/// Every file and folder on the disc `r` (named `archive`), links and devices left out.
pub(crate) fn entries(r: &mut dyn ReadSeek, archive: &str) -> Result<Vec<OnDisc>, String> {
    let len = length(r).map_err(|e| format!("Couldn't read {archive}: {e}"))?;
    let refused = match udf(r, len) {
        Ok(all) => return Ok(all),
        Err(e) => e,
    };
    iso9660::entries(r, len).map_err(|e| {
        let e = if has_udf(r) { refused } else { e };
        format!("Couldn't read {archive}: it isn't a disc image, or it's damaged ({e}).")
    })
}

/// Whether the disc says it has UDF: a descriptor from its 16th sector on names it.
fn has_udf(r: &mut dyn ReadSeek) -> bool {
    (16..32).any(|n| {
        let mut b = [0; 6];
        r.seek(SeekFrom::Start(n * 2048)).is_ok()
            && r.read_exact(&mut b).is_ok()
            && b[1..].starts_with(b"NSR0")
    })
}

fn udf(r: &mut dyn ReadSeek, len: u64) -> Result<Vec<OnDisc>, String> {
    let disc = UdfReader::open_source(
        Ranges {
            r: RefCell::new(r),
            len,
        },
        UdfLimits {
            max_entries: ENTRIES,
            max_metadata_bytes: NAMES,
            max_entry_bytes: u64::MAX,
            max_total_bytes: u64::MAX,
            max_input_bytes: u64::MAX,
            max_nesting_depth: DEPTH,
        },
    )
    .map_err(|e| e.to_string())?;
    let mut all = Vec::new();
    for (i, e) in disc.entries().iter().enumerate() {
        let dir = match e.kind {
            UdfEntryKind::Directory => true,
            UdfEntryKind::File => false,
            _ => continue,
        };
        let mut pieces = Vec::new();
        if !dir {
            disc.visit_extents(i, |_, at, len| {
                pieces.push(Piece { at, len });
                Ok(())
            })
            .map_err(|e| e.to_string())?;
        }
        all.push(OnDisc {
            name: clean(&e.name, dir),
            size: e.size,
            dir,
            changed: disc.metadata(i).map_or(When::Unknown, changed),
            trouble: pieces
                .iter()
                .any(|p| p.at.is_some_and(|at| at + p.len > len))
                .then_some(CUT_OFF),
            pieces,
        });
    }
    Ok(all)
}

/// When a file was last changed: its time kept as "modified" (2), else as "created" (1).
fn changed(m: &Metadata) -> When {
    let Field::Present(times) = &m.timestamps else {
        return When::Unknown;
    };
    [2, 1]
        .iter()
        .find_map(|k| times.iter().find(|(kind, _)| kind == k))
        .map_or(When::Unknown, |(_, t)| when(t))
}

/// UDF's time: minutes from UTC in the low 12 bits, signed (-2047: not said), then the year,
/// month and so on.
fn when(t: &NativeTimestamp) -> When {
    let b = &t.bytes;
    if b.len() < 9 {
        return When::Unknown;
    }
    let zone = (i16::from_le_bytes([b[0], b[1]]) << 4) >> 4;
    at(
        i16::from_le_bytes([b[2], b[3]]) as i64,
        [b[4], b[5], b[6], b[7], b[8]],
        (zone != -2047).then_some(zone as i64),
    )
}

/// ISO 9660's time in 7 bytes: years since 1900, then a byte each, and how far from UTC in
/// quarters of an hour.
fn short_time(b: &[u8]) -> When {
    match *b {
        [y, mo, d, h, m, s, zone, ..] => at(
            1900 + y as i64,
            [mo, d, h, m, s],
            Some(zone as i8 as i64 * 15),
        ),
        _ => When::Unknown,
    }
}

/// The same in 17, as digits: "2026122512074000" and that last byte.
fn long_time(b: &[u8]) -> When {
    let n = |from: usize, len: usize| -> Option<i64> {
        std::str::from_utf8(b.get(from..from + len)?)
            .ok()?
            .parse()
            .ok()
    };
    let two = |i: usize| n(i, 2).and_then(|v| u8::try_from(v).ok());
    let read = || {
        let rest = [two(4)?, two(6)?, two(8)?, two(10)?, two(12)?];
        Some(at(n(0, 4)?, rest, Some(*b.get(16)? as i8 as i64 * 15)))
    };
    read().unwrap_or(When::Unknown)
}

/// A date and time on a clock `zone` minutes ahead of UTC, when that's known.
fn at(year: i64, [month, day, h, m, s]: [u8; 5], zone: Option<i64>) -> When {
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) || h > 23 || m > 59 || s > 60 {
        return When::Unknown;
    }
    // Days since 1970, counting years from March so that a leap day comes last.
    let (month, day) = (month as i64, day as i64);
    let y = if month <= 2 { year - 1 } else { year };
    let of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let days =
        y * 365 + y.div_euclid(4) - y.div_euclid(100) + y.div_euclid(400) + of_year - 719_468;
    let secs = days * 86_400 + h as i64 * 3600 + m as i64 * 60 + s as i64;
    match zone {
        Some(z) => When::Utc(secs - z * 60),
        None => When::Local(secs),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn udf_time(bytes: &[u8]) -> When {
        when(&NativeTimestamp {
            encoding: libmkiso::preservation::TimestampEncoding::Udf,
            bytes: bytes.to_vec(),
            precision: libmkiso::preservation::TimestampPrecision::Microseconds,
        })
    }

    #[test]
    fn times_are_read_with_their_zone() {
        // 2026-12-25 12:07:40 at UTC+7, each way a disc keeps it.
        let want = When::Utc(1_798_175_260);
        let udf = [164, 17, 234, 7, 12, 25, 12, 7, 40, 0, 0, 0];
        assert_eq!(udf_time(&udf), want);
        assert_eq!(short_time(&[126, 12, 25, 12, 7, 40, 28]), want);
        assert_eq!(long_time(b"2026122512074000\x1c"), want);
        // West of UTC, on a leap day, and with no zone said.
        assert_eq!(
            short_time(&[100, 2, 29, 19, 0, 0, -20i8 as u8]),
            When::Utc(951_868_800)
        );
        assert_eq!(
            udf_time(&[1, 0x18, 178, 7, 1, 1, 0, 0, 5, 0, 0, 0]),
            When::Local(5)
        );
        assert_eq!(short_time(&[0; 7]), When::Unknown);
        assert_eq!(short_time(&[1]), When::Unknown);
        assert_eq!(long_time(&[b'0'; 17]), When::Unknown);
    }

    #[test]
    fn a_file_in_pieces_is_read_in_order_with_its_gaps() {
        let mut image = std::io::Cursor::new(b"..world..hello ".to_vec());
        let piece = |at, len| Piece { at, len };
        let mut f = OnDisc {
            name: "f".into(),
            size: 14,
            dir: false,
            changed: When::Unknown,
            pieces: vec![piece(Some(9), 6), piece(None, 3), piece(Some(2), 5)],
            trouble: None,
        };
        let mut got = Vec::new();
        f.reader(&mut image).unwrap().read_to_end(&mut got).unwrap();
        assert_eq!(got, b"hello \0\0\0world");
        assert_eq!(f.at(), None);
        // Runs that follow each other are one.
        f.pieces = vec![piece(Some(2), 2), piece(Some(4), 3)];
        f.size = 5;
        assert_eq!(f.at(), Some(2));
        // An image cut short says so rather than giving less.
        f.pieces = vec![piece(Some(9), 60)];
        assert!(f.reader(&mut image).unwrap().read_to_end(&mut got).is_err());
    }
    /// The image `name` in tests/discs, unpacked.
    fn image(name: &str) -> Vec<u8> {
        let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/discs")
            .join(name);
        let mut out = Vec::new();
        flate2::read::GzDecoder::new(std::fs::File::open(p).unwrap())
            .read_to_end(&mut out)
            .unwrap();
        out
    }

    #[test]
    fn a_damaged_image_is_refused_not_a_crash() {
        for name in ["udf.iso.gz", "joliet.iso.gz", "rockridge.iso.gz"] {
            let whole = image(name);
            // The bytes that say something, outside big.bin's.
            let told: Vec<usize> = (0..whole.len())
                .filter(|&i| whole[i] != 0)
                .filter(|&i| whole[i / 2048 * 2048..].iter().take(2048).any(|&b| b == 0))
                .collect();
            let step = (told.len() / 400).max(1);
            for (n, &i) in told.iter().step_by(step).enumerate() {
                let mut bad = whole.clone();
                bad[i] = [0, 0xff, 0x80, bad[i].wrapping_add(1)][n % 4];
                let mut bad = std::io::Cursor::new(bad);
                for f in entries(&mut bad, "x.iso").unwrap_or_default() {
                    if let Ok(r) = f.reader(&mut bad) {
                        let _ = std::io::copy(&mut r.take(1 << 20), &mut std::io::sink());
                    }
                }
            }
            let cut = whole[..whole.len() / 3].to_vec();
            let _ = entries(&mut std::io::Cursor::new(cut), "x.iso");
        }
        let e = entries(&mut std::io::Cursor::new(vec![7; 100_000]), "x.iso").err();
        assert!(e.unwrap().contains("isn't a disc image"));
    }
}
