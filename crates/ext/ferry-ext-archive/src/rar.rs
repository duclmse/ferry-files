//! What's in a RAR, from its block headers, read through any `Read + Seek`: only the headers are
//! read, each one's data skipped, so a phone's or server's RAR is listed a few bytes a file
//! without being copied. RAR 1.5-4.x and RAR 5 are both read, as RARLAB's technical notes
//! describe them. Unpacking a file is `unpack`'s, which reads only files on the computer;
//! a file held as it is (method "store") is read in place, from where its bytes lie.

use crate::When;
use std::io::{Read, Seek, SeekFrom};

const RAR4: &[u8; 7] = b"Rar!\x1a\x07\x00";
const RAR5: &[u8; 8] = b"Rar!\x1a\x07\x01\x00";

/// A file or folder found in the headers.
#[derive(Clone, Debug, PartialEq)]
pub struct Header {
    pub name: String,
    pub size: u64,
    /// Its size in the archive, unless it goes on in the next part of the archive.
    pub packed: Option<u64>,
    pub dir: bool,
    pub changed: When,
    /// Where its bytes lie as they are, when it's held without compression or encryption and
    /// whole in this part of the archive.
    pub at: Option<u64>,
}

fn bad(what: &str) -> String {
    format!("The RAR's headers are damaged ({what}).")
}

/// The RAR's names are encrypted: only `unpack`, with the password, lists them (`list` falls back
/// to it). Worded as `asks_password` knows.
const LOCKED: &str = "the RAR's names are locked with a password";

fn read_exact(r: &mut dyn ReadSeek, n: usize) -> Result<Vec<u8>, String> {
    let mut b = vec![0u8; n];
    r.read_exact(&mut b)
        .map_err(|_| bad("it ends in a header"))?;
    Ok(b)
}

/// A reader that can also seek.
pub trait ReadSeek: Read + Seek {}
impl<T: Read + Seek + ?Sized> ReadSeek for T {}

/// How far into a program its RAR is looked for: the part that unpacks it is far smaller.
const PROGRAM_MAX: u64 = 4 << 20;
/// What's read at a time while looking.
const LOOK: usize = 256 * 1024;

/// Where the RAR in the self-extracting program `r` starts, looked for in its first 4 MB. None
/// when there's none. The program itself may hold a RAR's first bytes, to look for them: they
/// count only with a RAR's first header after them.
pub fn start(r: &mut dyn ReadSeek) -> std::io::Result<Option<u64>> {
    // The first bytes of both kinds.
    let sig = &RAR5[..6];
    let mut buf: Vec<u8> = Vec::new();
    let mut at = 0u64;
    while at < PROGRAM_MAX {
        r.seek(SeekFrom::Start(at + buf.len() as u64))?;
        let got = (&mut *r).take(LOOK as u64).read_to_end(&mut buf)?;
        let mut from = 0;
        while let Some(i) = buf[from..].windows(sig.len()).position(|w| w == sig) {
            let found = at + (from + i) as u64;
            if is_rar(r, found)? {
                return Ok(Some(found));
            }
            from += i + 1;
        }
        if got == 0 {
            return Ok(None);
        }
        // The first bytes may go on in the next piece.
        let done = buf.len().saturating_sub(sig.len() - 1);
        buf.drain(..done);
        at += done as u64;
    }
    Ok(None)
}

/// Whether a RAR starts at `at`: its first bytes, then its first header.
fn is_rar(r: &mut dyn ReadSeek, at: u64) -> std::io::Result<bool> {
    let mut b = Vec::new();
    r.seek(SeekFrom::Start(at))?;
    (&mut *r).take(512).read_to_end(&mut b)?;
    if let Some(head) = b.strip_prefix(&RAR4[..]) {
        // The archive's header, of 13 bytes, more with a comment in it.
        return Ok(head.len() >= 7 && head[2] == 0x73 && u16_at(head, 5) >= 13);
    }
    let Some(head) = b.strip_prefix(&RAR5[..]) else {
        return Ok(false);
    };
    // The archive's header, or the one that says the rest are locked, and its checksum.
    let whole = || {
        let (size, n) = vint(head, 4)?;
        let sized = head.get(4..usize::try_from(size).ok()?.checked_add(4 + n)?)?;
        let (kind, _) = vint(sized, n)?;
        Some(matches!(kind, 1 | 4) && u64::from(crc32fast::hash(sized)) == u32_at(head, 0))
    };
    Ok(whole().unwrap_or(false))
}

/// `r` from its byte `start` on, as if it started there: the RAR in a program.
pub struct From<R> {
    r: R,
    start: u64,
}

impl<R: Seek> From<R> {
    pub fn new(mut r: R, start: u64) -> std::io::Result<From<R>> {
        r.seek(SeekFrom::Start(start))?;
        Ok(From { r, start })
    }
}

impl<R: Read> Read for From<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.r.read(buf)
    }
}

impl<R: Seek> Seek for From<R> {
    fn seek(&mut self, to: SeekFrom) -> std::io::Result<u64> {
        let before = || std::io::Error::from(std::io::ErrorKind::InvalidInput);
        let to = match to {
            SeekFrom::Start(n) => SeekFrom::Start(n.checked_add(self.start).ok_or_else(before)?),
            to => to,
        };
        self.r.seek(to)?.checked_sub(self.start).ok_or_else(before)
    }
}

/// The files and folders in the RAR `r` (`size` bytes long), in order, calling `each` with each
/// one; it returns false to stop. Files carried on from an earlier part of a multi-part RAR
/// aren't given (they're given in the part they start in).
pub fn walk(
    r: &mut dyn ReadSeek,
    size: u64,
    each: &mut dyn FnMut(Header) -> bool,
) -> Result<(), String> {
    r.seek(SeekFrom::Start(0)).map_err(|e| e.to_string())?;
    let sig = read_exact(r, 7).map_err(|_| "Not a RAR archive.".to_string())?;
    if sig == RAR4 {
        walk4(r, size, each)
    } else if sig[..] == RAR5[..7] {
        let last = read_exact(r, 1)?;
        if last[0] != 0 {
            return Err("This RAR is of a version newer than Ferry reads.".into());
        }
        walk5(r, size, each)
    } else {
        Err("Not a RAR archive.".into())
    }
}

fn u16_at(b: &[u8], at: usize) -> u64 {
    u16::from_le_bytes([b[at], b[at + 1]]) as u64
}

fn u32_at(b: &[u8], at: usize) -> u64 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]]) as u64
}

/// Where the block after `size` bytes from `from` starts. Sizes in a damaged file can add up past
/// the biggest number, which would lead back to blocks read already.
fn next_at(from: u64, size: u64) -> Result<u64, String> {
    from.checked_add(size).ok_or_else(|| bad("a file's size"))
}

/// RAR 1.5-4.x: blocks of a 7-byte head (CRC, type, flags, size), then their own fields.
fn walk4(
    r: &mut dyn ReadSeek,
    size: u64,
    each: &mut dyn FnMut(Header) -> bool,
) -> Result<(), String> {
    let mut at = 7u64;
    while size.checked_sub(7).is_some_and(|last| at <= last) {
        r.seek(SeekFrom::Start(at)).map_err(|e| e.to_string())?;
        let head = read_exact(r, 7)?;
        let (kind, flags, head_size) = (head[2], u16_at(&head, 3), u16_at(&head, 5));
        if head_size < 7 {
            return Err(bad("a header's size"));
        }
        let rest = read_exact(r, head_size as usize - 7)?;
        let add = |n: usize| -> u64 {
            if flags & 0x8000 != 0 && rest.len() >= n + 4 {
                u32_at(&rest, n)
            } else {
                0
            }
        };
        match kind {
            // The archive's header: names encrypted?
            0x73 => {
                if flags & 0x0080 != 0 {
                    return Err(LOCKED.into());
                }
                at = next_at(at, head_size + add(0))?;
            }
            0x74 => {
                if rest.len() < 25 {
                    return Err(bad("a file's header"));
                }
                let mut packed = u32_at(&rest, 0);
                let mut unpacked = u32_at(&rest, 4);
                let host = rest[8];
                let method = rest[18];
                let name_len = u16_at(&rest, 19) as usize;
                let mut n = 25;
                if flags & 0x0100 != 0 {
                    if rest.len() < n + 8 {
                        return Err(bad("a big file's header"));
                    }
                    packed |= u32_at(&rest, n) << 32;
                    unpacked |= u32_at(&rest, n + 4) << 32;
                    n += 8;
                }
                let raw = rest
                    .get(n..n + name_len)
                    .ok_or_else(|| bad("a file's name"))?;
                let name = name4(raw, flags & 0x0200 != 0);
                let name = if host == 0 || host == 2 {
                    // DOS and Windows write `\` between folders.
                    name.replace('\\', "/")
                } else {
                    name
                };
                // RAR 1.5 marks a folder as DOS does, later ones as a dictionary of no size.
                let version = rest[17];
                let dir = flags & 0x00E0 == 0x00E0
                    || (version < 20 && host <= 2 && u32_at(&rest, 21) & 0x10 != 0);
                let (before, after, locked) =
                    (flags & 0x01 != 0, flags & 0x02 != 0, flags & 0x04 != 0);
                let data = at + head_size;
                if !before {
                    let stored = method == 0x30 && !after && !locked && !dir;
                    let h = Header {
                        name,
                        size: unpacked,
                        packed: (!after).then_some(packed),
                        dir,
                        changed: When::of_dos(u32_at(&rest, 13) as u32),
                        at: stored.then_some(data),
                    };
                    if !each(h) {
                        return Ok(());
                    }
                }
                at = next_at(data, packed)?;
            }
            0x7B => return Ok(()),
            _ => at = next_at(at, head_size + add(0))?,
        }
    }
    Ok(())
}

/// A RAR 4 file name: bytes in the system's code page, or with a Unicode name packed after a
/// zero byte (RARLAB's `EncodeFileName`), which is unpacked against them.
fn name4(raw: &[u8], unicode: bool) -> String {
    let lossy = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
    if !unicode {
        return lossy(raw);
    }
    let Some(zero) = raw.iter().position(|&b| b == 0) else {
        // Unicode with no packed part: the name is UTF-8.
        return lossy(raw);
    };
    let (plain, enc) = (&raw[..zero], &raw[zero + 1..]);
    decode_unicode(plain, enc).unwrap_or_else(|| lossy(plain))
}

fn decode_unicode(plain: &[u8], enc: &[u8]) -> Option<String> {
    let high = *enc.first()? as u16;
    let mut out: Vec<u16> = Vec::new();
    let (mut pos, mut flags, mut bits) = (1usize, 0u8, 0u8);
    while pos < enc.len() {
        if bits == 0 {
            flags = enc[pos];
            pos += 1;
            bits = 8;
        }
        match flags >> 6 {
            0 => {
                out.push(*enc.get(pos)? as u16);
                pos += 1;
            }
            1 => {
                out.push(*enc.get(pos)? as u16 + (high << 8));
                pos += 1;
            }
            2 => {
                out.push(*enc.get(pos)? as u16 + ((*enc.get(pos + 1)? as u16) << 8));
                pos += 2;
            }
            _ => {
                let len = *enc.get(pos)?;
                pos += 1;
                if len & 0x80 != 0 {
                    let fix = *enc.get(pos)? as u16;
                    pos += 1;
                    for _ in 0..(len & 0x7F) as usize + 2 {
                        let c = *plain.get(out.len())? as u16;
                        out.push(((c + fix) & 0xFF) + (high << 8));
                    }
                } else {
                    for _ in 0..len as usize + 2 {
                        out.push(*plain.get(out.len())? as u16);
                    }
                }
            }
        }
        flags <<= 2;
        bits -= 2;
    }
    String::from_utf16(&out).ok()
}

/// A RAR 5 variable-length number, and how many bytes it took.
fn vint(b: &[u8], at: usize) -> Option<(u64, usize)> {
    let mut v = 0u64;
    for (i, &byte) in b.get(at..)?.iter().take(10).enumerate() {
        v |= ((byte & 0x7F) as u64) << (7 * i);
        if byte & 0x80 == 0 {
            return Some((v, i + 1));
        }
    }
    None
}

/// RAR 5: blocks of a CRC, a size, then the header (type, flags, its fields) and data.
fn walk5(
    r: &mut dyn ReadSeek,
    size: u64,
    each: &mut dyn FnMut(Header) -> bool,
) -> Result<(), String> {
    let mut at = 8u64;
    while at < size.saturating_sub(5) {
        r.seek(SeekFrom::Start(at)).map_err(|e| e.to_string())?;
        // The CRC, then the header's size: a number of up to 3 bytes for any header there is.
        let start = read_exact(r, 7.min((size - at) as usize))?;
        let (head_size, n) = vint(&start, 4).ok_or_else(|| bad("a header's size"))?;
        if head_size == 0 || head_size > 2 * 1024 * 1024 {
            return Err(bad("a header's size"));
        }
        let head_at = at + 4 + n as u64;
        r.seek(SeekFrom::Start(head_at))
            .map_err(|e| e.to_string())?;
        let h = read_exact(r, head_size as usize)?;
        let mut p = 0;
        let next = |p: &mut usize| -> Result<u64, String> {
            let (v, n) = vint(&h, *p).ok_or_else(|| bad("a header"))?;
            *p += n;
            Ok(v)
        };
        let kind = next(&mut p)?;
        let flags = next(&mut p)?;
        let extra = if flags & 0x0001 != 0 {
            next(&mut p)?
        } else {
            0
        };
        let data_size = if flags & 0x0002 != 0 {
            next(&mut p)?
        } else {
            0
        };
        let data = head_at + head_size;
        match kind {
            // The archive's names are encrypted.
            4 => return Err(LOCKED.into()),
            5 => return Ok(()),
            2 => {
                let file_flags = next(&mut p)?;
                let unpacked = next(&mut p)?;
                let _attributes = next(&mut p)?;
                let mut changed = When::Unknown;
                if file_flags & 0x0002 != 0 {
                    if let Some(b) = h.get(p..p + 4) {
                        changed = When::Utc(u32_at(b, 0) as i64);
                    }
                    p += 4;
                }
                if file_flags & 0x0004 != 0 {
                    p += 4;
                }
                let compression = next(&mut p)?;
                let _host = next(&mut p)?;
                let name_len = next(&mut p)? as usize;
                let name = (h.get(p..).and_then(|h| h.get(..name_len)))
                    .ok_or_else(|| bad("a file's name"))?;
                let name = String::from_utf8_lossy(name).into_owned();
                p += name_len;
                let more = if extra > 0 {
                    h.get(p..).unwrap_or_default()
                } else {
                    &[]
                };
                let locked = record5(more, 1).is_some();
                if let Some(time) = record5(more, 3).and_then(changed5) {
                    changed = time;
                }
                let dir = file_flags & 0x0001 != 0;
                let (before, after) = (flags & 0x0008 != 0, flags & 0x0010 != 0);
                let stored = (compression >> 7) & 0x7 == 0;
                if !before {
                    let whole = stored && !after && !locked && !dir;
                    let header = Header {
                        name,
                        size: unpacked,
                        packed: (!after).then_some(data_size),
                        dir,
                        changed,
                        at: whole.then_some(data),
                    };
                    if !each(header) {
                        return Ok(());
                    }
                }
            }
            _ => {}
        }
        at = next_at(data, data_size)?;
    }
    Ok(())
}

/// The record of type `want` in a RAR 5 file header's extra area (1: encryption, 3: times),
/// without its size and type.
fn record5(extra: &[u8], want: u64) -> Option<&[u8]> {
    let mut p = 0;
    while p < extra.len() {
        let (size, n) = vint(extra, p)?;
        let (kind, k) = vint(extra, p + n)?;
        let end = usize::try_from(size).ok()?.checked_add(p + n)?;
        if kind == want {
            return Some(extra.get(p + n + k..end).unwrap_or_default());
        }
        if size == 0 {
            return None;
        }
        p = end;
    }
    None
}

/// When the file was changed, from its record of times: RAR writes it there rather than in the
/// header.
fn changed5(record: &[u8]) -> Option<When> {
    let (flags, n) = vint(record, 0)?;
    if flags & 0x2 == 0 {
        return None;
    }
    Some(if flags & 0x1 != 0 {
        When::Utc(u32_at(record.get(n..n + 4)?, 0) as i64)
    } else {
        When::of_windows(u64::from_le_bytes(record.get(n..n + 8)?.try_into().ok()?))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The samples' first bytes after a program's, wherever the pieces read of it end.
    #[test]
    fn a_rar_is_found_in_a_program() {
        use std::io::Cursor;
        let data = |name: &str| {
            let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data");
            std::fs::read(dir.join(name)).unwrap()
        };
        let program = |n: usize| {
            // What it looks for, as it may hold it itself: with nothing of a RAR's after it.
            let mut b = [b"MZ", &RAR5[..], &[7; 40], &RAR4[..], &[7; 40]].concat();
            b.resize(n, 0x90);
            b
        };
        for rar in [
            "version.rar",
            "packed/v15.rar",
            "packed/v20.rar",
            "packed/enc-headers.rar",
            "packed/enc-solid-headers.rar",
            "comment.rar",
            "packed/vol.part1.rar",
        ] {
            let rar_bytes = data(rar);
            for n in [200, LOOK - 3, LOOK, LOOK + 1, 700_000] {
                let b = [program(n), rar_bytes.clone()].concat();
                let got = start(&mut Cursor::new(b)).unwrap();
                assert_eq!(got, Some(n as u64), "{rar} after {n}");
            }
            assert_eq!(
                start(&mut Cursor::new(rar_bytes)).unwrap(),
                Some(0),
                "{rar}"
            );
        }
        assert_eq!(start(&mut Cursor::new(program(700_000))).unwrap(), None);
        assert_eq!(start(&mut Cursor::new(b"Rar!".to_vec())).unwrap(), None);
        assert_eq!(start(&mut Cursor::new(vec![])).unwrap(), None);
        // Too far in to be one.
        let far = [vec![0; PROGRAM_MAX as usize + LOOK], data("version.rar")].concat();
        assert_eq!(start(&mut Cursor::new(far)).unwrap(), None);
    }

    #[test]
    fn numbers_take_seven_bits_a_byte() {
        assert_eq!(vint(&[0x05], 0), Some((5, 1)));
        assert_eq!(vint(&[0x80 | 0x01, 0x02], 0), Some((1 + (2 << 7), 2)));
        assert_eq!(vint(&[0x80], 0), None);
    }

    /// Found by fuzzing: adding such sizes up overflowed, which led back to an earlier block, for
    /// ever.
    #[test]
    fn sizes_past_the_biggest_number_are_refused() {
        let walked = |rest: &[u8]| {
            let b = [&RAR5[..], &[0; 4], &[rest.len() as u8], rest].concat();
            let size = b.len() as u64;
            walk(&mut std::io::Cursor::new(b), size, &mut |_| true)
        };
        // A number of 10 bytes, seven bits in each: 2^64 less `n`.
        let near = |n: u64| {
            let v = 0u64.wrapping_sub(n);
            let mut b: Vec<u8> = (0..10).map(|i| (v >> (7 * i)) as u8 | 0x80).collect();
            b[9] &= 0x7F;
            b
        };
        // Blocks of kind 9 that say how much data follows them.
        let block = |n| [&[9, 0x2][..], &near(n)].concat();
        assert_eq!(walked(&block(1)), Err(bad("a file's size")));
        // One that ends just before the biggest number (8 + 5 + 12 bytes in), and is the last.
        assert_eq!(walked(&block(8 + 5 + 12 + 1)), Ok(()));
        // A file whose name is said to be that long.
        let name = [&[2, 0, 0, 1, 0, 0, 0][..], &near(1)].concat();
        assert_eq!(walked(&name), Err(bad("a file's name")));
    }

    #[test]
    fn a_rar5_time_is_read_in_either_form() {
        // An encryption record of 2 bytes, then the times: Unix's, then Windows'.
        let mut extra = vec![3, 1, 9, 9, 6, 3, 0x3];
        extra.extend(1_700_000_000u32.to_le_bytes());
        assert_eq!(record5(&extra, 1), Some(&[9u8, 9][..]));
        let got = record5(&extra, 3).and_then(changed5);
        assert_eq!(got, Some(When::Utc(1_700_000_000)));
        let mut times = vec![0x2];
        times.extend(133_444_736_000_000_000u64.to_le_bytes());
        assert_eq!(changed5(&times), Some(When::Utc(1_700_000_000)));
        // Only the time it was made, one cut short, and no records at all.
        assert_eq!(changed5(&[0x5, 1, 2, 3, 4]), None);
        assert_eq!(changed5(&[0x3, 1]), None);
        assert_eq!(record5(&[200], 3), None);
    }

    #[test]
    fn a_rar4_unicode_name_unpacks_against_its_plain_name() {
        // "ab" plain, then: high byte 0x04, flags 0b00_01_00_00 (a plain byte, then one in
        // the high page): "a" and U+0431 (б).
        let s = decode_unicode(b"ab", &[0x04, 0b0001_0000, b'a', 0x31]).unwrap();
        assert_eq!(s, "aб");
        // Copied from the plain name: flag 3, length 0 (+2).
        let s = decode_unicode(b"xyz", &[0x00, 0b1100_0000, 0x00]).unwrap();
        assert_eq!(s, "xy");
    }
}
