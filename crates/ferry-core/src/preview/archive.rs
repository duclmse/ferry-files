//! What's in a ZIP file (and APK, JAR…), from its central directory at the end: only the end of
//! the file and that directory are read, never the files packed in it.

pub mod packed;
pub mod zipped;

use crate::preview::media::Read;
use ferry_zip::{EntryReader, Error, Zip};
use serde::Serialize;

#[derive(Serialize, Debug, PartialEq)]
pub struct Packed {
    pub name: String,
    /// Unpacked.
    pub size: u64,
    /// Its size in the archive, when it has one of its own: a file compressed together with others
    /// (most 7z archives, a `.tar.gz`) has none.
    pub packed: Option<u64>,
    pub dir: bool,
    /// When it was last changed, in seconds since 1970; 0 when the archive doesn't say.
    pub mtime: i64,
    /// Packed without compression or encryption: it can be read in place, a range at a time.
    pub stored: bool,
    /// Its checksum, when the archive's listing says it.
    pub crc: Option<u32>,
}

#[derive(Serialize, Debug, PartialEq)]
pub struct Listing {
    /// The first `LIST_MAX`.
    pub items: Vec<Packed>,
    /// How many there are in all.
    pub total: u64,
}

/// Items listed of an archive: enough for an archive opened as a folder (`inside`) to show
/// everything in all but the biggest.
pub const LIST_MAX: usize = 200_000;
/// The biggest central directory read.
const DIR_MAX: u64 = 32 * 1024 * 1024;
/// End-of-directory record (22 bytes) and a comment of up to 64 KB.
const TAIL: u64 = 22 + 65535;

fn u16_at(d: &[u8], at: usize) -> Option<u64> {
    Some(u16::from_le_bytes(d.get(at..at + 2)?.try_into().ok()?) as u64)
}
fn u32_at(d: &[u8], at: usize) -> Option<u64> {
    Some(u32::from_le_bytes(d.get(at..at + 4)?.try_into().ok()?) as u64)
}
fn u64_at(d: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(d.get(at..at + 8)?.try_into().ok()?))
}

/// What a clock here showed, counted from 1970 as if it were UTC, as a time: archives keep the
/// local time of the computer that made them, taken here for this one's. 0 for none.
pub(crate) fn from_local(secs: i64) -> i64 {
    use chrono::TimeZone;
    chrono::DateTime::from_timestamp(secs, 0)
        .and_then(|t| chrono::Local.from_local_datetime(&t.naive_utc()).earliest())
        .map_or(0, |t| t.timestamp())
}

/// The time in an entry's extended timestamp (extra field 0x5455), which is UTC.
fn extended_time(extra: &[u8]) -> Option<i64> {
    let mut at = 0;
    loop {
        let (id, len) = (u16_at(extra, at)?, u16_at(extra, at + 2)? as usize);
        if id == 0x5455 {
            let has = len >= 5 && extra.get(at + 4)? & 1 != 0;
            return has
                .then(|| u32_at(extra, at + 5))?
                .map(|v| i64::from(v as u32 as i32));
        }
        at += 4 + len;
    }
}

pub fn list(size: u64, read: &mut Read) -> Result<Listing, String> {
    let bad = || "Not a ZIP file, or a damaged one.".to_string();
    let tail_at = size.saturating_sub(TAIL);
    let tail = read(tail_at, size - tail_at)?;
    // The last end-of-directory signature.
    let end = (0..tail.len().saturating_sub(21))
        .rev()
        .find(|&i| tail[i..i + 4] == [0x50, 0x4B, 0x05, 0x06])
        .ok_or_else(bad)?;
    let (mut total, mut dir_size, mut dir_at) = (
        u16_at(&tail, end + 10),
        u32_at(&tail, end + 12),
        u32_at(&tail, end + 16),
    );
    let mut zip64 = false;
    // ZIP64: the real numbers are in another record, found through the locator just before.
    if [total, dir_size, dir_at]
        .iter()
        .any(|v| matches!(v, Some(0xFFFF) | Some(0xFFFF_FFFF)))
        && end >= 20
        && tail[end - 20..end - 16] == [0x50, 0x4B, 0x06, 0x07]
    {
        let rec_at = u64_at(&tail, end - 12).ok_or_else(bad)?;
        let rec = read(rec_at, 56)?;
        if rec.get(0..4) == Some(&[0x50, 0x4B, 0x06, 0x06]) {
            (total, dir_size, dir_at) = (u64_at(&rec, 32), u64_at(&rec, 40), u64_at(&rec, 48));
            zip64 = true;
        }
    }
    let (Some(total), Some(dir_size), Some(mut dir_at)) = (total, dir_size, dir_at) else {
        return Err(bad());
    };
    // With something before the ZIP (a self-extracting one), offsets are from the ZIP's start:
    // the directory ends where the end record starts.
    // A ZIP64 record, with its locator, comes between them, even where the numbers fit without
    // it (`zip` writing to a pipe).
    let has = |at: usize, sign: [u8; 4]| tail.get(at..at + 4) == Some(&sign);
    let between = match end.checked_sub(76) {
        Some(at) if has(end - 20, [0x50, 0x4B, 6, 7]) && has(at, [0x50, 0x4B, 6, 6]) => 76,
        _ => 0,
    };
    let end_at = tail_at + (end - between) as u64;
    if !zip64 && dir_at + dir_size < end_at {
        dir_at = end_at - dir_size;
    }
    let dir = read(dir_at, dir_size.min(DIR_MAX))?;
    let mut items = Vec::new();
    let mut at = 0usize;
    while items.len() < LIST_MAX && dir.get(at..at + 4) == Some(&[0x50, 0x4B, 0x01, 0x02]) {
        let stored =
            u16_at(&dir, at + 10) == Some(0) && u16_at(&dir, at + 8).is_some_and(|f| f & 1 == 0);
        let (Some(mut packed), Some(mut size), Some(name_len), Some(extra_len), Some(note_len)) = (
            u32_at(&dir, at + 20),
            u32_at(&dir, at + 24),
            u16_at(&dir, at + 28),
            u16_at(&dir, at + 30),
            u16_at(&dir, at + 32),
        ) else {
            break;
        };
        let name_at = at + 46;
        let Some(name) = dir.get(name_at..name_at + name_len as usize) else {
            break;
        };
        let extra = dir
            .get(name_at + name_len as usize..name_at + (name_len + extra_len) as usize)
            .unwrap_or(&[]);
        // Named as `ferry_zip` finds them. Some Windows tools write \ between folders.
        let flags = u16_at(&dir, at + 8).unwrap_or(0) as u16;
        let name = ferry_zip::name_of(name, flags, extra).replace('\\', "/");
        if size == 0xFFFF_FFFF || packed == 0xFFFF_FFFF {
            // The ZIP64 extra field has the sizes that didn't fit, the unpacked one first.
            let mut e = 0;
            while let (Some(id), Some(len)) = (u16_at(extra, e), u16_at(extra, e + 2)) {
                if id == 1 {
                    let mut at = e + 4;
                    for v in [&mut size, &mut packed] {
                        if *v == 0xFFFF_FFFF {
                            *v = u64_at(extra, at).unwrap_or(*v);
                            at += 8;
                        }
                    }
                    break;
                }
                e += 4 + len as usize;
            }
        }
        let mtime = extended_time(extra).unwrap_or_else(|| {
            let (time, date) = (u16_at(&dir, at + 12), u16_at(&dir, at + 14));
            time.zip(date)
                .and_then(|(t, d)| ferry_zip::unix_time(t as u16, d as u16))
                .map_or(0, from_local)
        });
        items.push(Packed {
            dir: name.ends_with('/'),
            name,
            size,
            packed: Some(packed),
            mtime,
            stored,
            // A file locked with AES can have none, said as 0.
            crc: u32_at(&dir, at + 16)
                .map(|crc| crc as u32)
                .filter(|crc| *crc != 0 || size == 0),
        });
        at = name_at + (name_len + extra_len + note_len) as usize;
    }
    Ok(Listing { items, total })
}

/// Reads a file through `read` a block at a time, for `ferry_zip::Zip`.
struct Ranged<'r, 'a> {
    read: &'r mut Read<'a>,
    size: u64,
    at: u64,
    /// The block last read, and where it starts.
    block: (u64, Vec<u8>),
}

const BLOCK: u64 = 256 * 1024;

impl std::io::Read for Ranged<'_, '_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.at >= self.size || buf.is_empty() {
            return Ok(0);
        }
        let (start, data) = &self.block;
        if self.at < *start || self.at >= start + data.len() as u64 {
            let len = BLOCK.max(buf.len() as u64).min(self.size - self.at);
            let data = (self.read)(self.at, len).map_err(std::io::Error::other)?;
            if data.is_empty() {
                return Ok(0);
            }
            self.block = (self.at, data);
        }
        let (start, data) = &self.block;
        let from = (self.at - start) as usize;
        let n = buf.len().min(data.len() - from);
        buf[..n].copy_from_slice(&data[from..from + n]);
        self.at += n as u64;
        Ok(n)
    }
}

impl std::io::Seek for Ranged<'_, '_> {
    fn seek(&mut self, to: std::io::SeekFrom) -> std::io::Result<u64> {
        let at = match to {
            std::io::SeekFrom::Start(n) => n as i64,
            std::io::SeekFrom::End(n) => self.size as i64 + n,
            std::io::SeekFrom::Current(n) => self.at as i64 + n,
        };
        if at < 0 {
            return Err(std::io::Error::other("Seek before the start."));
        }
        self.at = at as u64;
        Ok(self.at)
    }
}

/// The ZIP `read` reads, its directory read.
fn open<'r, 'a>(size: u64, read: &'r mut Read<'a>) -> Result<Zip<Ranged<'r, 'a>>, String> {
    opened(Ranged {
        read,
        size,
        at: 0,
        block: (0, Vec::new()),
    })
}

/// What a ZIP is read from.
trait ReadSeek: std::io::Read + std::io::Seek {}
impl<T: std::io::Read + std::io::Seek> ReadSeek for T {}

/// The ZIP `src` reads, its directory read.
fn opened<R: ReadSeek>(src: R) -> Result<Zip<R>, String> {
    Zip::open(src).map_err(|e| format!("Not a ZIP file, or a damaged one ({e})."))
}

/// Which entry of `zip` is the file `name`.
fn find<R: std::io::Read + std::io::Seek>(zip: &Zip<R>, name: &str) -> Result<usize, String> {
    zip.find(name)
        .ok_or_else(|| format!("{name}: not in the archive."))
}

/// Where the file `name` lies in the ZIP, as (offset, length), when it's packed without
/// compression or encryption: it can then be read in place. Only the directory is read.
pub fn stored_span(size: u64, read: &mut Read, name: &str) -> Result<Option<(u64, u64)>, String> {
    span_in(&mut open(size, read)?, name)
}

/// `stored_span` in a ZIP whose directory is read.
fn span_in<R: std::io::Read + std::io::Seek>(
    zip: &mut Zip<R>,
    name: &str,
) -> Result<Option<(u64, u64)>, String> {
    let i = find(zip, name)?;
    if !zip.entries[i].plain() {
        return Ok(None);
    }
    let start = zip.data_start(i).map_err(|e| zip_error(name, e))?;
    Ok(Some((start, zip.entries[i].size)))
}

/// One file packed in the ZIP, unpacked; only its part of the ZIP (and the directory) is read.
/// Refused when it unpacks to more than `max` bytes.
pub fn unpack(size: u64, read: &mut Read, name: &str, max: u64) -> Result<Vec<u8>, String> {
    unpack_each(size, read, max, |get| get(name))?
}

/// One file packed in the ZIP, unpacked into `out` as it's read, so neither it nor its packed
/// bytes are held in memory whatever its size. How many bytes were written.
pub fn unpack_to(
    size: u64,
    read: &mut Read,
    name: &str,
    out: &mut dyn std::io::Write,
) -> Result<u64, String> {
    let mut zip = open(size, read)?;
    let i = find(&zip, name)?;
    let mut f = reader(&mut zip, i, name)?;
    std::io::copy(&mut f, out).map_err(|e| zip_error(name, e))
}

/// Entry `i` of `zip`, the file `name`, with the password given for the archive
/// (`password::with`).
pub(crate) fn reader<'z, R: std::io::Read + std::io::Seek>(
    zip: &'z mut Zip<R>,
    i: usize,
    name: &str,
) -> Result<EntryReader<'z, R>, String> {
    let pw = crate::preview::password::current();
    zip.reader(i, pw.as_ref().map(|p| p.as_bytes()))
        .map_err(|e| zip_error(name, e))
}

/// A ZIP error about the file `name`: a locked one in the words `password::asks` knows. Reading
/// can say the password is wrong too, not only opening.
pub(crate) fn zip_error(name: &str, e: impl Into<Error>) -> String {
    match e.into() {
        Error::Encrypted | Error::WrongPassword => crate::preview::password::locked(name),
        e => format!("{name}: {e}"),
    }
}

/// Unpacks the files `with` asks `get` for, reading the directory once. Each is refused when it
/// unpacks to more than `max` bytes.
pub fn unpack_each<T>(
    size: u64,
    read: &mut Read,
    max: u64,
    with: impl FnOnce(&mut dyn FnMut(&str) -> Result<Vec<u8>, String>) -> T,
) -> Result<T, String> {
    let mut zip = open(size, read)?;
    let mut get = |name: &str| {
        let i = find(&zip, name)?;
        let mut f = reader(&mut zip, i, name)?;
        if f.size() > max {
            return Err(format!(
                "Too big to show ({} MB unpacked).",
                f.size() / (1024 * 1024)
            ));
        }
        let mut out = Vec::with_capacity(f.size() as usize);
        std::io::Read::read_to_end(&mut f, &mut out).map_err(|e| zip_error(name, e))?;
        Ok(out)
    };
    Ok(with(&mut get))
}

/// Up to `len` bytes from `start` of the file `name` packed in the ZIP, and how big the file is
/// unpacked. One stored as it is is read in place; a compressed one is unpacked up to there, the
/// part before `start` let go of as it goes. Refused when the bytes asked for are more than `max`.
pub fn unpack_part(
    size: u64,
    read: &mut Read,
    name: &str,
    start: u64,
    len: u64,
    max: u64,
) -> Result<(Vec<u8>, u64), String> {
    use std::io::Read as _;
    let mut zip = open(size, read)?;
    let i = find(&zip, name)?;
    let e = &zip.entries[i];
    if e.is_dir() {
        return Err(format!("{name}: a folder in the archive, not a file."));
    }
    let (full, plain) = (e.size, e.plain());
    let want = len.min(full.saturating_sub(start));
    if want > max {
        return Err(format!(
            "{name}: that's {} MB, more than the {} MB read at once.",
            want.div_ceil(1024 * 1024),
            max / 1024 / 1024
        ));
    }
    if want == 0 {
        return Ok((Vec::new(), full));
    }
    if plain {
        let at = zip.data_start(i).map_err(|e| zip_error(name, e))?;
        let r = zip.into_inner();
        return Ok(((r.read)(at + start, want)?, full));
    }
    let mut f = reader(&mut zip, i, name)?;
    let bad = |e: std::io::Error| zip_error(name, e);
    std::io::copy(&mut (&mut f).take(start), &mut std::io::sink()).map_err(bad)?;
    let mut out = Vec::with_capacity(want as usize);
    (&mut f).take(want).read_to_end(&mut out).map_err(bad)?;
    if start + want == full {
        // Its end is where the data is checked.
        f.read(&mut [0]).map_err(bad)?;
    }
    Ok((out, full))
}

#[cfg(test)]
mod tests {
    #[test]
    fn lists_without_reading_the_files() {
        let mut file = ferry_zip::write([
            ("pics/", &b""[..], false),
            ("pics/a.txt", &[b'x'; 100_000], false),
            ("é.txt", b"hi", false),
        ])
        .unwrap();
        // With a comment at its end, whose length is the last thing before it.
        let comment = b"a comment";
        let at = file.len() - 2;
        file[at] = comment.len() as u8;
        file.extend(comment);
        let mut read_bytes = 0;
        let mut read = |at: u64, len: u64| {
            let v: Vec<u8> = file
                .iter()
                .skip(at as usize)
                .take(len as usize)
                .copied()
                .collect();
            read_bytes += v.len();
            Ok(v)
        };
        let l = super::list(file.len() as u64, &mut read).unwrap();
        assert_eq!(l.total, 3);
        let got: Vec<_> = l
            .items
            .iter()
            .map(|p| (p.name.as_str(), p.size, p.dir))
            .collect();
        assert_eq!(
            got,
            [
                ("pics/", 0, true),
                ("pics/a.txt", 100_000, false),
                ("é.txt", 2, false)
            ]
        );
        assert_eq!(l.items[1].packed, Some(100_000));
        // The end of the file (the last 64 KB and a bit) and the directory, not the 100 KB file.
        assert!(read_bytes < 66_000, "{read_bytes}");

        let mut read = |_: u64, _: u64| Ok(b"not a zip at all, just some text".to_vec());
        assert!(super::list(32, &mut read).is_err());
    }

    #[test]
    fn sizes_too_big_for_the_directory_are_in_its_extra_field() {
        // One entry, whose extra field has `sizes`; then the end record.
        let list = |size: u32, packed: u32, sizes: &[u64]| {
            let mut extra = vec![1, 0, 8 * sizes.len() as u8, 0];
            extra.extend(sizes.iter().flat_map(|v| v.to_le_bytes()));
            let mut dir = vec![0; 46];
            dir[..4].copy_from_slice(b"PK\x01\x02");
            dir[10] = 8;
            dir[20..24].copy_from_slice(&packed.to_le_bytes());
            dir[24..28].copy_from_slice(&size.to_le_bytes());
            dir[28] = 1;
            dir[30] = extra.len() as u8;
            dir.push(b'a');
            dir.extend(extra);
            let mut file = dir.clone();
            file.extend(b"PK\x05\x06\0\0\0\0\x01\0\x01\0");
            file.extend((dir.len() as u32).to_le_bytes());
            file.extend([0; 6]);
            let mut read = |at: u64, len: u64| Ok(file[at as usize..(at + len) as usize].to_vec());
            let l = super::list(file.len() as u64, &mut read).unwrap();
            (l.items[0].size, l.items[0].packed)
        };
        const BIG: u32 = u32::MAX;
        assert_eq!(
            list(BIG, BIG, &[6 << 30, 5 << 30]),
            (6 << 30, Some(5 << 30))
        );
        assert_eq!(list(BIG, 9, &[6 << 30]), (6 << 30, Some(9)));
        assert_eq!(list(9, 4, &[]), (9, Some(4)));
    }

    #[test]
    fn lists_when_files_changed() {
        use super::{extended_time, from_local};
        use chrono::TimeZone;
        let mut file = ferry_zip::write([("a.txt", &b"hi"[..], false)]).unwrap();
        let dir = file
            .windows(4)
            .position(|w| w == [0x50, 0x4B, 0x01, 0x02])
            .unwrap();
        // 2024-03-05 06:07:08, as zips keep it: what the clock showed.
        let (time, date) = (6 << 11 | 7 << 5 | 4u16, 44 << 9 | 3 << 5 | 5u16);
        file[dir + 12..dir + 14].copy_from_slice(&time.to_le_bytes());
        file[dir + 14..dir + 16].copy_from_slice(&date.to_le_bytes());
        let of = |file: &[u8]| {
            let mut read = |at: u64, len: u64| Ok(file[at as usize..(at + len) as usize].to_vec());
            super::list(file.len() as u64, &mut read).unwrap().items[0].mtime
        };
        let want = chrono::Local.with_ymd_and_hms(2024, 3, 5, 6, 7, 8);
        assert_eq!(of(&file), want.earliest().unwrap().timestamp());
        // Month 0: no date.
        file[dir + 14..dir + 16].copy_from_slice(&0u16.to_le_bytes());
        assert_eq!(of(&file), 0);
        assert_eq!(from_local(i64::MAX), 0);
        // The extended timestamp, after another field; without its time; cut short.
        let mut extra = vec![1, 0, 2, 0, 9, 9, 0x55, 0x54, 5, 0, 1];
        extra.extend(1_700_000_000u32.to_le_bytes());
        assert_eq!(extended_time(&extra), Some(1_700_000_000));
        extra[10] = 2;
        assert_eq!(extended_time(&extra), None);
        assert_eq!(extended_time(&extra[..9]), None);
    }

    #[test]
    fn reads_part_of_a_packed_file() {
        let text: Vec<u8> = (0..200_000u32).map(|i| (i % 251) as u8).collect();
        let file = ferry_zip::write([
            ("stored.bin", &text[..], false),
            ("packed.bin", &text, true),
            ("d/", b"", false),
        ])
        .unwrap();
        let mut read = |at: u64, len: u64| {
            let from = (at as usize).min(file.len());
            let to = (at.saturating_add(len) as usize).min(file.len());
            Ok(file[from..to].to_vec())
        };
        let size = file.len() as u64;
        for name in ["stored.bin", "packed.bin"] {
            let (got, full) =
                super::unpack_part(size, &mut read, name, 150_000, 10, 1 << 20).unwrap();
            assert_eq!(
                (got.as_slice(), full),
                (&text[150_000..150_010], 200_000),
                "{name}"
            );
            // Past the end: what's left, then nothing.
            let (got, _) =
                super::unpack_part(size, &mut read, name, 199_995, 100, 1 << 20).unwrap();
            assert_eq!(got, &text[199_995..]);
            let (got, _) =
                super::unpack_part(size, &mut read, name, 300_000, 100, 1 << 20).unwrap();
            assert!(got.is_empty());
        }
        // More than max, a folder, and a name that isn't there are refused.
        assert!(
            super::unpack_part(size, &mut read, "packed.bin", 0, u64::MAX, 1000)
                .unwrap_err()
                .contains("more than")
        );
        assert!(super::unpack_part(size, &mut read, "d/", 0, 10, 1000).is_err());
        assert!(super::unpack_part(size, &mut read, "nope", 0, 10, 1000).is_err());
    }

    #[test]
    fn unpacks_one_file() {
        let file = ferry_zip::write([
            ("big.bin", &[7u8; 600_000][..], true),
            ("dir/hi.txt", b"hello", true),
        ])
        .unwrap();
        let mut read = |at: u64, len: u64| {
            Ok(file
                .iter()
                .skip(at as usize)
                .take(len as usize)
                .copied()
                .collect())
        };
        assert_eq!(
            super::unpack(file.len() as u64, &mut read, "dir/hi.txt", 100).unwrap(),
            b"hello"
        );
        assert_eq!(
            super::unpack(file.len() as u64, &mut read, "big.bin", 1 << 20)
                .unwrap()
                .len(),
            600_000
        );
        assert!(super::unpack(file.len() as u64, &mut read, "big.bin", 1000).is_err());
        assert!(super::unpack(file.len() as u64, &mut read, "nope", 1000).is_err());
    }

    #[test]
    fn lists_a_zip_with_something_before_it() {
        let mut file = vec![b'#'; 1000];
        file.extend(ferry_zip::write([("a\\b.txt", &b"hi"[..], false)]).unwrap());
        let mut read = |at: u64, len: u64| {
            Ok(file
                .iter()
                .skip(at as usize)
                .take(len as usize)
                .copied()
                .collect())
        };
        let l = super::list(file.len() as u64, &mut read).unwrap();
        let got: Vec<_> = l.items.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(got, ["a/b.txt"]);
    }

    #[test]
    fn finds_stored_files_in_place() {
        let clip: Vec<u8> = (0..300_000u32).map(|i| (i % 251) as u8).collect();
        let zip = ferry_zip::write([
            ("small.txt", &[b'a'; 5000][..], true),
            ("clip.mp4", &clip, false),
        ]);
        // With something before the ZIP, the offset is still where the bytes are in the file.
        let mut file = vec![b'#'; 700];
        file.extend(zip.unwrap());
        let mut read = |at: u64, len: u64| {
            Ok(file
                .iter()
                .skip(at as usize)
                .take(len as usize)
                .copied()
                .collect())
        };
        let l = super::list(file.len() as u64, &mut read).unwrap();
        let got: Vec<_> = l
            .items
            .iter()
            .map(|p| (p.name.as_str(), p.stored))
            .collect();
        assert_eq!(got, [("small.txt", false), ("clip.mp4", true)]);
        assert_eq!(
            super::stored_span(file.len() as u64, &mut read, "small.txt").unwrap(),
            None
        );
        let (at, len) = super::stored_span(file.len() as u64, &mut read, "clip.mp4")
            .unwrap()
            .unwrap();
        assert_eq!(len, 300_000);
        assert_eq!(
            &file[at as usize + 1000..at as usize + 1004],
            &[1000 % 251, 1001 % 251, 1002 % 251, 1003 % 251].map(|v| v as u8)
        );
        assert!(super::stored_span(file.len() as u64, &mut read, "nope").is_err());
    }
}

/// A row of a ZIP's tree: its full name in the ZIP (a folder's ends in `/`), its name, how deep it
/// is, its unpacked size (a folder's: all that's in it), and whether it's stored as it is.
#[derive(Clone, Debug, PartialEq)]
pub struct Node {
    pub path: String,
    pub name: String,
    pub depth: usize,
    pub dir: bool,
    pub size: u64,
    /// Its size in the archive, when it's known (a folder's: when each file's in it is).
    pub packed: Option<u64>,
    /// As in [`Packed`].
    pub mtime: i64,
    pub stored: bool,
}

/// A ZIP's items as a tree, in the order shown: each folder before what's in it, folders first,
/// then by name. Folders are also made up from the files' names, since a ZIP needn't list them.
pub fn tree(items: &[Packed]) -> Vec<Node> {
    #[derive(Default)]
    struct N {
        dir: bool,
        size: u64,
        packed: Option<u64>,
        mtime: i64,
        stored: bool,
        kids: std::collections::BTreeMap<String, N>,
    }
    let mut top = N {
        dir: true,
        ..Default::default()
    };
    for i in items {
        let parts: Vec<&str> = i.name.split('/').filter(|s| !s.is_empty()).collect();
        let Some((last, dirs)) = parts.split_last() else {
            continue;
        };
        let mut at = &mut top;
        for d in dirs {
            at = at.kids.entry((*d).to_string()).or_default();
            at.dir = true;
        }
        let n = at.kids.entry((*last).to_string()).or_default();
        n.dir |= i.dir || i.name.ends_with('/');
        n.mtime = i.mtime;
        if !n.dir {
            n.size = i.size;
            n.packed = i.packed;
            n.stored = i.stored;
        }
    }
    fn total(n: &mut N) {
        if n.dir {
            n.kids.values_mut().for_each(total);
            n.size = n.kids.values().map(|k| k.size).sum();
            n.packed = n.kids.values().map(|k| k.packed).sum();
        }
    }
    total(&mut top);
    fn walk(n: &N, prefix: &str, depth: usize, out: &mut Vec<Node>) {
        let mut kids: Vec<(&String, &N)> = n.kids.iter().collect();
        // Folders first, then names in the order the file lists use (2 before 10).
        kids.sort_by(|(a, ka), (b, kb)| {
            kb.dir
                .cmp(&ka.dir)
                .then_with(|| crate::device::name_order(a, b))
        });
        for (name, k) in kids {
            let path = format!("{prefix}{name}{}", if k.dir { "/" } else { "" });
            out.push(Node {
                path: path.clone(),
                name: name.clone(),
                depth,
                dir: k.dir,
                size: k.size,
                packed: k.packed,
                mtime: k.mtime,
                stored: k.stored,
            });
            if k.dir {
                walk(k, &path, depth + 1, out);
            }
        }
    }
    let mut out = Vec::new();
    walk(&top, "", 0, &mut out);
    out
}

/// A row of a tree as shown: the node on it, by its place in the tree, after the folders joined
/// with it, the outermost first.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Shown {
    pub at: usize,
    pub over: Vec<usize>,
    pub depth: usize,
}

/// The folder that's the only item of folder `at`.
fn only(nodes: &[Node], at: usize) -> Option<usize> {
    let depth = nodes[at].depth + 1;
    let one = nodes
        .get(at + 1)
        .filter(|n| nodes[at].dir && n.dir && n.depth == depth)?;
    let next = nodes[at + 2..].iter().find(|n| n.depth <= one.depth);
    next.is_none_or(|n| n.depth < one.depth).then_some(at + 1)
}

/// Opens the folder `at`, and while its only item is a folder, that one too.
pub fn open_down(nodes: &[Node], mut at: usize, open: &mut std::collections::HashSet<String>) {
    open.insert(nodes[at].path.clone());
    while let Some(one) = only(nodes, at) {
        at = one;
        open.insert(nodes[at].path.clone());
    }
}

/// The rows of a tree to show: those whose folders are all open. An open folder with only a
/// folder in it is joined with it on one row; a file keeps its own.
pub fn visible(nodes: &[Node], open: &std::collections::HashSet<String>) -> Vec<Shown> {
    // How deep the closed folder is whose items are being passed over.
    let mut shut = None;
    let mut out = vec![];
    let mut over = vec![];
    // The depths of the folders joined away that the row is under.
    let mut joined: Vec<usize> = vec![];
    for (i, n) in nodes.iter().enumerate() {
        if shut.is_some_and(|d| n.depth > d) {
            continue;
        }
        shut = (n.dir && !open.contains(&n.path)).then_some(n.depth);
        joined.retain(|d| *d < n.depth);
        if shut.is_none() && only(nodes, i).is_some() {
            over.push(i);
            joined.push(n.depth);
            continue;
        }
        out.push(Shown {
            at: i,
            depth: n.depth - joined.len(),
            over: std::mem::take(&mut over),
        });
    }
    out
}

/// The folder a ZIP is all in, when its only top-level item is one (it then opens with it open).
pub fn sole_folder(nodes: &[Node]) -> Option<&str> {
    let mut tops = nodes.iter().filter(|n| n.depth == 0);
    match (tops.next(), tops.next()) {
        (Some(one), None) if one.dir => Some(&one.path),
        _ => None,
    }
}

/// "12 items · 3 MB packed, 9 MB unpacked", given the human-readable sizes.
pub fn summary(total: u64, packed: &str, unpacked: &str) -> String {
    format!(
        "{total} {} · {packed} packed, {unpacked} unpacked",
        if total == 1 { "item" } else { "items" }
    )
}

#[cfg(test)]
mod tree_tests {
    use super::*;
    use std::collections::HashSet;

    /// `zip` writing to a pipe adds ZIP64's records to a small ZIP too; as it is, and with
    /// something before it.
    #[test]
    fn a_small_zip_with_zip64_records_is_listed() {
        let zip = include_bytes!("../../../ferry-zip/tests/data/zipcrypto-stream.zip");
        for before in [0, 100] {
            let file = [&vec![b'x'; before][..], zip].concat();
            let l = list(file.len() as u64, &mut |at, len| {
                Ok(file[at as usize..(at + len) as usize].to_vec())
            })
            .unwrap();
            let names: Vec<_> = l.items.iter().map(|i| (&i.name[..], i.size)).collect();
            assert_eq!(names, [("-", 8690)], "{before}");
        }
    }

    fn p(name: &str, size: u64, dir: bool) -> Packed {
        Packed {
            name: name.into(),
            size,
            packed: (size != 3).then_some(size / 2),
            dir,
            mtime: size as i64,
            stored: size == 7,
            crc: None,
        }
    }

    #[test]
    fn folders_come_first_and_add_up() {
        let t = tree(&[
            p("b.txt", 3, false),
            p("res/x.png", 10, false),
            p("res/deep/y", 7, false),
            p("res/deep/w", 0, false),
            p("META-INF/", 0, true),
        ]);
        let got: Vec<(&str, usize, u64)> = t
            .iter()
            .map(|n| (n.path.as_str(), n.depth, n.size))
            .collect();
        assert_eq!(
            got,
            vec![
                ("META-INF/", 0, 0),
                ("res/", 0, 17),
                ("res/deep/", 1, 7),
                ("res/deep/w", 2, 0),
                ("res/deep/y", 2, 7),
                ("res/x.png", 1, 10),
                ("b.txt", 0, 3),
            ]
        );
        assert!(t[4].stored && !t[5].stored);
        // What a folder takes in the archive is known when each file's is.
        let packed: Vec<_> = t.iter().map(|n| n.packed).collect();
        assert_eq!(
            packed,
            [Some(0), Some(8), Some(3), Some(0), Some(3), Some(5), None]
        );
        let t = tree(&[p("a/x", 3, false), p("a/y", 10, false)]);
        assert_eq!(t[0].packed, None);
        let t = tree(&[
            p("b.txt", 3, false),
            p("res/x.png", 10, false),
            p("res/deep/y", 7, false),
            p("res/deep/w", 0, false),
            p("META-INF/", 0, true),
        ]);
        // A folder's time is its own, when the archive lists it.
        let time = |path: &str| t.iter().find(|n| n.path == path).unwrap().mtime;
        assert_eq!((time("res/"), time("res/x.png")), (0, 10));
    }

    #[test]
    fn folders_collapse() {
        let t = tree(&[
            p("a/b/c", 1, false),
            p("a/b/f", 1, false),
            p("a/d", 1, false),
            p("e", 1, false),
        ]);
        let mut open = HashSet::new();
        let names = |v: Vec<Shown>| v.iter().map(|r| t[r.at].path.clone()).collect::<Vec<_>>();
        assert_eq!(names(visible(&t, &open)), vec!["a/", "e"]);
        open.insert("a/".to_string());
        assert_eq!(names(visible(&t, &open)), vec!["a/", "a/b/", "a/d", "e"]);
        open.insert("a/b/".to_string());
        assert_eq!(names(visible(&t, &open)).len(), 6);
        // Closed with one in it open: that one stays so for when it's opened again.
        open.remove("a/");
        assert_eq!(names(visible(&t, &open)), vec!["a/", "e"]);
    }

    #[test]
    fn an_open_folder_with_only_a_folder_is_joined_with_it() {
        let t = tree(&[
            p("src/main/java/A.java", 1, false),
            p("src/main/java/b/B.java", 2, false),
            p("one/two/file.txt", 4, false),
            p("empty/in/", 0, true),
            p("z", 1, false),
        ]);
        let mut open = HashSet::new();
        let rows = |open: &HashSet<String>| {
            let row = |r: &Shown| {
                let names = r.over.iter().chain([&r.at]).map(|i| t[*i].name.clone());
                (names.collect::<Vec<_>>().join("/"), r.depth)
            };
            visible(&t, open).iter().map(row).collect::<Vec<_>>()
        };
        let row = |name: &str, depth| (name.to_string(), depth);
        // Closed, each is only itself.
        let shut = ["empty", "one", "src", "z"].map(|n| row(n, 0));
        assert_eq!(rows(&open), shut);
        let at = |path: &str| t.iter().position(|n| n.path == path).unwrap();
        for path in ["src/", "one/", "empty/"] {
            open_down(&t, at(path), &mut open);
        }
        assert_eq!(
            rows(&open),
            [
                row("empty/in", 0),
                row("one/two", 0),
                row("file.txt", 1),
                row("src/main/java", 0),
                row("b", 1),
                row("A.java", 1),
                row("z", 0),
            ]
        );
        open.insert("src/main/java/b/".into());
        assert_eq!(rows(&open)[5], row("B.java", 2));
        open.remove("src/");
        assert_eq!(rows(&open)[3..], [row("src", 0), row("z", 0)]);
    }

    #[test]
    fn a_sole_top_folder_opens() {
        let t = tree(&[p("app/x", 1, false), p("app/y", 1, false)]);
        assert_eq!(sole_folder(&t), Some("app/"));
        let t = tree(&[p("app/x", 1, false), p("z", 1, false)]);
        assert_eq!(sole_folder(&t), None);
        assert_eq!(sole_folder(&tree(&[p("z", 1, false)])), None);
    }

    #[test]
    fn the_summary_reads_plainly() {
        assert_eq!(
            summary(1, "1 KB", "2 KB"),
            "1 item · 1 KB packed, 2 KB unpacked"
        );
        assert_eq!(
            summary(5, "1 KB", "2 KB"),
            "5 items · 1 KB packed, 2 KB unpacked"
        );
    }

    #[test]
    fn a_tree_lists_numbers_by_value() {
        let p = |name: &str| Packed {
            name: name.into(),
            size: 1,
            packed: None,
            dir: false,
            mtime: 0,
            stored: false,
            crc: None,
        };
        let nodes = tree(&[
            p("img10.jpg"),
            p("img2.jpg"),
            p("Img1.jpg"),
            p("b/x"),
            p("b/y"),
        ]);
        let names: Vec<&str> = nodes.iter().map(|n| n.name.as_str()).collect();
        assert_eq!(names, ["b", "x", "y", "Img1.jpg", "img2.jpg", "img10.jpg"]);
    }
}
