//! ISO 9660's folders, with the names of Rock Ridge (Linux discs) or Joliet (Windows ones).
//! Read here rather than with `libmkiso`, which refuses a whole disc for one odd record, as
//! libarchive's for an empty file or a link and macOS's own ones are.
//!
//! A disc starts at its 16th sector with its descriptors. The primary one's names are short
//! capitals; Rock Ridge adds to each of its records the file's Unix name, mode and times, and
//! Joliet is a second tree of folders over the same files, its names in UTF-16.

use std::collections::{HashSet, VecDeque};
use std::io::SeekFrom;

use super::{CUT_OFF, DEPTH, ENTRIES, NAMES, OnDisc, PACKED, Piece, long_time, short_time};
use crate::{ReadSeek, When, clean};

const SECTOR: u64 = 2048;
/// Descriptors looked through for the last one.
const DESCRIPTORS: u64 = 64;
/// Continuations of one record's Rock Ridge part followed.
const CONTINUED: usize = 64;

#[derive(Clone, Copy, PartialEq)]
enum Names {
    /// With how many bytes to skip before each record's part.
    RockRidge(usize),
    Joliet,
    Plain,
}

struct Disc<'a> {
    r: &'a mut dyn ReadSeek,
    len: u64,
    block: u64,
    /// Bytes of folders read so far.
    read: u64,
}

/// A folder's record, as it is in the folder holding it.
struct Record<'a> {
    at: u64,
    size: u64,
    time: &'a [u8],
    flags: u8,
    name: &'a [u8],
    /// What follows the name: Rock Ridge's part.
    more: &'a [u8],
}

const DIR: u8 = 2;
/// A Mac file's other half, under the same name.
const ASSOCIATED: u8 = 4;
/// The file goes on in the next record.
const GOES_ON: u8 = 0x80;

fn u32_at(b: &[u8], i: usize) -> u64 {
    b.get(i..i + 4)
        .map_or(0, |b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as u64)
}

/// The record at the start of `b`; None when it isn't one.
fn record(b: &[u8], block: u64) -> Option<Record<'_>> {
    let b = b.get(..*b.first()? as usize)?;
    let named = 33 + *b.get(32)? as usize;
    let name = b.get(33..named)?;
    // The name is padded to an even length.
    let more = b.get(named + (named & 1)..).unwrap_or_default();
    Some(Record {
        // Its attributes, when it has some, come before its bytes.
        at: (u32_at(b, 2) + b[1] as u64) * block,
        size: u32_at(b, 10),
        time: &b[18..25],
        flags: b[25],
        name,
        more,
    })
}

/// What Rock Ridge says of a file.
#[derive(Default)]
struct Rock {
    name: Vec<u8>,
    mode: Option<u32>,
    changed: Option<When>,
    link: bool,
    /// A folder moved up, as ISO 9660 allows 8 levels: here is where it belongs (its block)…
    moved_to: Option<u64>,
    /// …and there, where it was put.
    moved: bool,
    /// Packed with zisofs.
    packed: bool,
}

impl Disc<'_> {
    fn bytes(&mut self, at: u64, len: u64) -> Result<Vec<u8>, String> {
        self.read += len;
        if at.checked_add(len).is_none_or(|end| end > self.len) {
            return Err("a folder lies past its end".into());
        }
        if self.read > NAMES {
            return Err("its folders are too big".into());
        }
        let mut b = vec![0; len as usize];
        self.r
            .seek(SeekFrom::Start(at))
            .and_then(|_| self.r.read_exact(&mut b))
            .map_err(|e| e.to_string())?;
        Ok(b)
    }

    /// Rock Ridge's part of a record, with where it goes on elsewhere.
    fn rock(&mut self, more: &[u8]) -> Result<Rock, String> {
        let mut out = Rock::default();
        let mut part = more.to_vec();
        for _ in 0..CONTINUED {
            let mut next = None;
            let mut b = part.as_slice();
            // Each: two letters, its length, a version, then its own bytes.
            while b.len() >= 4 {
                let len = b[2] as usize;
                if len < 4 || len > b.len() {
                    break;
                }
                let (e, rest) = b.split_at(len);
                b = rest;
                let v = &e[4..];
                match &e[..2] {
                    b"NM" if !v.is_empty() && v[0] & 6 == 0 => out.name.extend(&v[1..]),
                    b"PX" => out.mode = Some(u32_at(v, 0) as u32),
                    b"SL" => out.link = true,
                    b"CL" => out.moved_to = Some(u32_at(v, 0)),
                    b"RE" => out.moved = true,
                    b"ZF" => out.packed = true,
                    b"TF" if !v.is_empty() => out.changed = times(v[0], &v[1..]).or(out.changed),
                    b"CE" if v.len() >= 20 => {
                        next = Some((u32_at(v, 0) * self.block + u32_at(v, 8), u32_at(v, 16)));
                    }
                    b"ST" => break,
                    _ => {}
                }
            }
            let Some((at, len)) = next else {
                break;
            };
            part = self.bytes(at, len)?;
        }
        Ok(out)
    }

    /// How many bytes to skip before each record's Rock Ridge part, when the disc has it: the
    /// top folder's own record says so (`SP`), and has a mode as every other has.
    fn rock_ridge(&mut self, root: &(u64, u64)) -> Result<Option<usize>, String> {
        let first = self.bytes(root.0, root.1.min(SECTOR))?;
        let Some(dot) = record(&first, self.block) else {
            return Ok(None);
        };
        let m = dot.more;
        if m.len() < 7 || &m[..2] != b"SP" || m[4..6] != [0xbe, 0xef] {
            return Ok(None);
        }
        let skip = m[6] as usize;
        Ok(self.rock(m)?.mode.map(|_| skip))
    }

    /// Every file and folder from the folder `root` down.
    fn walk(&mut self, root: (u64, u64), names: Names) -> Result<Vec<OnDisc>, String> {
        let mut all: Vec<OnDisc> = Vec::new();
        let mut left = VecDeque::from([(root, String::new(), 0)]);
        let mut seen = HashSet::from([root.0]);
        while let Some(((at, size), under, depth)) = left.pop_front() {
            let folder = self.bytes(at, size)?;
            // The file of the last record, when it goes on in the next.
            let mut going_on = None;
            let mut i = 0;
            while i < folder.len() {
                if folder[i] == 0 {
                    // Records don't cross sectors: the rest of this one is empty.
                    i = (i / SECTOR as usize + 1) * SECTOR as usize;
                    continue;
                }
                let rec = record(&folder[i..], self.block).ok_or("a folder in it isn't right")?;
                i += folder[i] as usize;
                if matches!(rec.name, [0] | [1]) || rec.flags & ASSOCIATED != 0 {
                    continue;
                }
                let goes_on = rec.flags & GOES_ON != 0;
                if let Some(n) = going_on {
                    let f: &mut OnDisc = &mut all[n];
                    f.add(rec.at, rec.size, self.len);
                    going_on = goes_on.then_some(n);
                    continue;
                }
                let rock = match names {
                    Names::RockRidge(skip) => {
                        self.rock(rec.more.get(skip..).unwrap_or_default())?
                    }
                    _ => Rock::default(),
                };
                let name = match names {
                    _ if !rock.name.is_empty() => String::from_utf8_lossy(&rock.name).into_owned(),
                    Names::Joliet => without_version(&utf16(rec.name)),
                    _ => without_version(&String::from_utf8_lossy(rec.name)),
                };
                // The file's kind in a Unix mode: 4 a folder, 0o10 a plain file.
                let special = rock
                    .mode
                    .is_some_and(|m| !matches!(m >> 12, 0 | 0o4 | 0o10));
                let odd = matches!(name.as_str(), "" | "." | "..") || name.contains('/');
                if rock.moved || rock.link || special || odd {
                    continue;
                }
                let dir = rec.flags & DIR != 0 || rock.moved_to.is_some();
                let full = format!("{under}{name}");
                if all.len() as u64 >= ENTRIES {
                    return Err("it has too many files".into());
                }
                let mut f = OnDisc {
                    name: clean(&full, dir),
                    size: 0,
                    dir,
                    changed: rock.changed.unwrap_or_else(|| short_time(rec.time)),
                    pieces: Vec::new(),
                    trouble: rock.packed.then_some(PACKED),
                };
                if dir {
                    let place = match rock.moved_to {
                        // Its own first record has its size.
                        Some(b) => {
                            let at = b * self.block;
                            let first = self.bytes(at, SECTOR)?;
                            (at, record(&first, self.block).map_or(0, |d| d.size))
                        }
                        None => (rec.at, rec.size),
                    };
                    if depth >= DEPTH {
                        return Err("its folders are too deep".into());
                    }
                    if place.1 > 0 {
                        if !seen.insert(place.0) {
                            return Err("a folder in it holds itself".into());
                        }
                        left.push_back((place, format!("{full}/"), depth + 1));
                    }
                } else {
                    f.add(rec.at, rec.size, self.len);
                    going_on = goes_on.then_some(all.len());
                }
                all.push(f);
            }
        }
        Ok(all)
    }
}

impl OnDisc {
    /// `size` more bytes of it, at `at` in the image of `len` bytes. An empty file's place means
    /// nothing, and may be anywhere.
    fn add(&mut self, at: u64, size: u64, len: u64) {
        if size == 0 {
            return;
        }
        self.size += size;
        self.pieces.push(Piece {
            at: Some(at),
            len: size,
        });
        if at + size > len {
            self.trouble = self.trouble.or(Some(CUT_OFF));
        }
    }
}

/// The time a file was changed, else made, of those Rock Ridge keeps: `flags` says which are
/// there, in the order of its bits.
fn times(flags: u8, mut b: &[u8]) -> Option<When> {
    let long = flags & 0x80 != 0;
    let mut made = None;
    for bit in 0..7 {
        if flags & (1 << bit) == 0 {
            continue;
        }
        let (t, rest) = b.split_at_checked(if long { 17 } else { 7 })?;
        b = rest;
        let t = if long { long_time(t) } else { short_time(t) };
        match bit {
            0 => made = Some(t),
            1 => return Some(t),
            _ => break,
        }
    }
    made
}

fn utf16(b: &[u8]) -> String {
    let units: Vec<u16> = b
        .as_chunks()
        .0
        .iter()
        .map(|c| u16::from_be_bytes(*c))
        .collect();
    String::from_utf16_lossy(&units)
}

/// "HELLO.TXT;1" without its version, and "LINK.;1" without the dot either.
fn without_version(name: &str) -> String {
    let n = match name.rsplit_once(';') {
        Some((n, v)) if v.bytes().all(|b| b.is_ascii_digit()) => n,
        _ => name,
    };
    n.strip_suffix('.').unwrap_or(n).to_string()
}

/// Every file and folder on the disc `r` of `len` bytes, by the best names it has.
pub(super) fn entries(r: &mut dyn ReadSeek, len: u64) -> Result<Vec<OnDisc>, String> {
    let mut d = Disc {
        r,
        len,
        block: SECTOR,
        read: 0,
    };
    let (mut plain, mut joliet) = (None, None);
    for n in 16..16 + DESCRIPTORS {
        let Ok(b) = d.bytes(n * SECTOR, SECTOR) else {
            break;
        };
        if &b[1..6] != b"CD001" || b[0] == 255 {
            break;
        }
        // The size of its blocks, and its top folder's record.
        let block = u16::from_le_bytes([b[128], b[129]]) as u64;
        let root = matches!(block, 512 | 1024 | 2048)
            .then(|| record(&b[156..190], block))
            .flatten()
            .map(|r| (block, (r.at, r.size)));
        match b[0] {
            1 if plain.is_none() => plain = root,
            2 if matches!(&b[88..91], b"%/@" | b"%/C" | b"%/E") => joliet = root,
            _ => {}
        }
    }
    let Some((block, root)) = plain else {
        return Err("it has no folders".into());
    };
    d.block = block;
    let mut trees = Vec::new();
    if let Ok(Some(skip)) = d.rock_ridge(&root) {
        trees.push((block, root, Names::RockRidge(skip)));
    }
    trees.extend(joliet.map(|(block, root)| (block, root, Names::Joliet)));
    trees.push((block, root, Names::Plain));
    let mut first = None;
    for (block, root, names) in trees {
        d.block = block;
        d.read = 0;
        match d.walk(root, names) {
            Ok(all) => return Ok(all),
            Err(e) => first = first.or(Some(e)),
        }
    }
    Err(first.unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A record of `size` bytes at sector `at`.
    fn rec(name: &[u8], at: u32, size: u32, flags: u8) -> Vec<u8> {
        let mut b = vec![0; (33 + name.len()).next_multiple_of(2)];
        b[0] = b.len() as u8;
        b[2..6].copy_from_slice(&at.to_le_bytes());
        b[10..14].copy_from_slice(&size.to_le_bytes());
        b[18..25].copy_from_slice(&[126, 1, 1, 0, 0, 0, 0]);
        b[25] = flags;
        b[32] = name.len() as u8;
        b[33..33 + name.len()].copy_from_slice(name);
        b
    }

    /// A disc of one folder with these records, and `rest` from sector 19 on.
    fn disc(records: &[Vec<u8>], rest: &[u8]) -> std::io::Cursor<Vec<u8>> {
        let mut d = vec![0; 19 * 2048];
        d[16 * 2048] = 1;
        d[17 * 2048] = 255;
        for n in [16, 17] {
            d[n * 2048 + 1..n * 2048 + 6].copy_from_slice(b"CD001");
        }
        d[16 * 2048 + 128..16 * 2048 + 130].copy_from_slice(&2048u16.to_le_bytes());
        let root = rec(&[0], 18, 2048, DIR);
        d[16 * 2048 + 156..16 * 2048 + 190].copy_from_slice(&root);
        let all = records.concat();
        d[18 * 2048..18 * 2048 + all.len()].copy_from_slice(&all);
        d.extend(rest);
        std::io::Cursor::new(d)
    }

    #[test]
    fn a_file_over_4_gb_is_one_from_its_parts() {
        // Its first part is after its second, as a disc may have them.
        let mut rest = vec![b'B'; 2048];
        rest.extend(vec![b'A'; 2048]);
        let mut d = disc(
            &[
                rec(b"BIG.BIN;1", 20, 2048, GOES_ON),
                rec(b"BIG.BIN;1", 19, 3, 0),
                rec(b"NEXT.TXT;1", 19, 1, 0),
            ],
            &rest,
        );
        let len = d.get_ref().len() as u64;
        let all = entries(&mut d, len).unwrap();
        let got: Vec<_> = all
            .iter()
            .map(|f| (f.name.as_str(), f.size, f.at()))
            .collect();
        assert_eq!(
            got,
            [("BIG.BIN", 2051, None), ("NEXT.TXT", 1, Some(19 * 2048))]
        );
        let mut big = Vec::new();
        std::io::Read::read_to_end(&mut all[0].reader(&mut d).unwrap(), &mut big).unwrap();
        assert_eq!(big, [vec![b'A'; 2048], vec![b'B'; 3]].concat());
    }

    #[test]
    fn a_folder_holding_itself_ends() {
        let mut d = disc(&[rec(b"LOOP", 18, 2048, DIR)], &[]);
        let e = entries(&mut d, 19 * 2048).err().unwrap();
        assert!(e.contains("holds itself"), "{e}");
    }

    #[test]
    fn names_lose_their_version() {
        assert_eq!(without_version("HELLO.TXT;1"), "HELLO.TXT");
        assert_eq!(without_version("LINK.;1"), "LINK");
        assert_eq!(without_version("a;b"), "a;b");
        assert_eq!(utf16(&[0x1e, 0xa3, 0, b'n']), "ản");
    }

    #[test]
    fn the_time_changed_is_picked_among_those_kept() {
        let day = |d: u8| [70, 1, d, 0, 0, 0, 0];
        let both = [day(1), day(2), day(3)].concat();
        assert_eq!(times(0b0111, &both), Some(When::Utc(86_400)));
        assert_eq!(times(0b0001, &day(3)), Some(When::Utc(2 * 86_400)));
        assert_eq!(times(0b0100, &day(3)), None);
        assert_eq!(times(0b0010, &[1, 2]), None);
    }
}
