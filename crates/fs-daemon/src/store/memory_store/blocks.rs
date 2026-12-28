//! `index.fsid` version 6: the index in blocks compressed on their own, so a
//! reader can use the file where it is (docs/fs/reference/index-fsid-format.md).
//!
//! Version 5 was one zstd frame of `snapshot`'s encoding: nothing in it could
//! be read without all before it, so Ferry unpacked a whole index into a
//! temporary file before its first query. Here every part is cut into blocks
//! with a table of where each starts. Entries are records of one width, in the
//! layout of Ferry's unpacked copy, with the links between a folder and its
//! children, so a reader finds entry `i` and lists a folder by reading the
//! blocks they are in. fsd reads every block when it loads, in parallel.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom, Write};

use rayon::prelude::*;

use super::snapshot::{Packed, Snapshot, SnapshotRef, Tail, TailRef};
use super::state::{Entry, NO_PARENT, Wide, WireEntry};

pub(super) const VERSION: u16 = 6;
pub(super) const HEADER: usize = 64;
/// Each part's blocks hold this much before compression. A query decompresses a
/// whole block for each value it reads that isn't cached: 16 KB blocks found
/// 10,000 random paths in half the time 64 KB ones took, for a file 13% larger,
/// still smaller than version 5's.
const BLOCK: usize = 16 << 10;
/// Shuffled records compress as well at 3 as one frame at 1.
const LEVEL: i32 = 3;
/// Blocks compressed or decompressed together.
const BATCH: usize = 64;
pub(super) const RECORD: usize = 72;
const NONE: u32 = u32::MAX;
/// Blocks are never larger: a damaged table can't ask for more.
const MOST_BLOCK: u64 = 16 << 20;

/// The parts, in the order they are written.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Part {
    /// The entries' path tails, one after another.
    Tails = 0,
    /// A `RECORD` for each entry.
    Records = 1,
    /// Each entry's first child, then the first entry with no parent: a u32
    /// each, `NONE` for none.
    Firsts = 2,
    /// `exts`, `extra`, `meta` and `crawl_gen`, as version 5 ends.
    Rest = 3,
}

const PARTS: [Part; 4] = [Part::Tails, Part::Records, Part::Firsts, Part::Rest];

impl Part {
    /// Bytes stored together when shuffled: a block's byte k of every value,
    /// then byte k + 1, compress like columns.
    fn width(self) -> usize {
        match self {
            Part::Records => RECORD,
            Part::Firsts => 4,
            Part::Tails | Part::Rest => 1,
        }
    }

    fn block(self, raw_len: u64) -> usize {
        match self {
            Part::Records => BLOCK / RECORD * RECORD,
            // Read whole, once.
            Part::Rest => (raw_len as usize).max(1),
            Part::Tails | Part::Firsts => BLOCK,
        }
    }
}

fn invalid(msg: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg.into())
}

fn put(out: &mut Vec<u8>, mut v: u64) {
    while v >= 0x80 {
        out.push(v as u8 | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

fn shuffle(b: &[u8], width: usize) -> Vec<u8> {
    if width == 1 {
        return b.to_vec();
    }
    let k = b.len() / width;
    let mut out = vec![0; b.len()];
    for (r, v) in b.chunks_exact(width).enumerate() {
        for (j, &x) in v.iter().enumerate() {
            out[j * k + r] = x;
        }
    }
    out
}

fn unshuffle(b: Vec<u8>, width: usize) -> Vec<u8> {
    if width == 1 {
        return b;
    }
    let k = b.len() / width;
    let mut out = vec![0; b.len()];
    for (r, v) in out.chunks_exact_mut(width).enumerate() {
        for (j, x) in v.iter_mut().enumerate() {
            *x = b[j * k + r];
        }
    }
    out
}

/// One part's blocks as they go out: compressed `BATCH` at a time, in
/// parallel, so a save holds only a batch beside the index's copy.
struct Blocks<'a, W> {
    w: &'a mut W,
    at: &'a mut u64,
    part: Part,
    block: usize,
    pending: Vec<u8>,
    raw_len: u64,
    lens: Vec<u64>,
}

impl<'a, W: Write> Blocks<'a, W> {
    fn new(w: &'a mut W, at: &'a mut u64, part: Part, raw_len: u64) -> Self {
        let block = part.block(raw_len);
        Blocks {
            w,
            at,
            part,
            block,
            pending: Vec::with_capacity(block * BATCH),
            raw_len: 0,
            lens: vec![],
        }
    }

    fn push(&mut self, b: &[u8]) -> io::Result<()> {
        self.pending.extend_from_slice(b);
        self.raw_len += b.len() as u64;
        if self.pending.len() >= self.block * BATCH {
            self.flush(false)?;
        }
        Ok(())
    }

    fn flush(&mut self, all: bool) -> io::Result<()> {
        let take = if all {
            self.pending.len()
        } else {
            self.pending.len() / self.block * self.block
        };
        let width = self.part.width();
        let packed: Vec<io::Result<Vec<u8>>> = self.pending[..take]
            .par_chunks(self.block)
            .map(|b| zstd::bulk::compress(&shuffle(b, width), LEVEL))
            .collect();
        for p in packed {
            let p = p?;
            self.w.write_all(&p)?;
            *self.at += p.len() as u64;
            self.lens.push(p.len() as u64);
        }
        self.pending.drain(..take);
        Ok(())
    }

    /// Blocks `0..count` of a part made whole, each by `make`, on rayon's threads: a record
    /// costs more to pack than to compress.
    fn push_made(
        &mut self,
        count: usize,
        make: impl Fn(usize) -> io::Result<Vec<u8>> + Sync,
    ) -> io::Result<()> {
        debug_assert!(self.pending.is_empty());
        let width = self.part.width();
        for from in (0..count).step_by(BATCH) {
            let packed: Vec<io::Result<(usize, Vec<u8>)>> = (from..(from + BATCH).min(count))
                .into_par_iter()
                .map(|k| {
                    let raw = make(k)?;
                    Ok((
                        raw.len(),
                        zstd::bulk::compress(&shuffle(&raw, width), LEVEL)?,
                    ))
                })
                .collect();
            for p in packed {
                let (raw, p) = p?;
                self.raw_len += raw as u64;
                self.w.write_all(&p)?;
                *self.at += p.len() as u64;
                self.lens.push(p.len() as u64);
            }
        }
        Ok(())
    }

    /// Ends the part; its entry in the table.
    fn finish(mut self) -> io::Result<Vec<u8>> {
        self.flush(true)?;
        let mut t = vec![];
        put(&mut t, self.part as u64);
        put(&mut t, self.raw_len);
        put(&mut t, self.block as u64);
        put(&mut t, self.part.width() as u64);
        put(&mut t, self.lens.len() as u64);
        for n in &self.lens {
            put(&mut t, *n);
        }
        Ok(t)
    }
}

/// An entry as version 6 stores it, `next` the entry after it in its folder.
pub(super) fn pack(w: &WireEntry, next: u32) -> [u8; RECORD] {
    let mut b = [0; RECORD];
    let wide = [w.tail_off, w.size, w.mtime as u64, w.ctime as u64];
    for (to, v) in b[..32].as_chunks_mut::<8>().0.iter_mut().zip(wide) {
        to.copy_from_slice(&v.to_le_bytes());
    }
    let narrow = [
        w.tail_len,
        w.parent,
        w.name_off,
        w.archive_len,
        w.ext,
        w.attrib,
        w.generation,
        u32::from(w.flags),
        next,
    ];
    for (to, v) in b[32..68].as_chunks_mut::<4>().0.iter_mut().zip(narrow) {
        to.copy_from_slice(&v.to_le_bytes());
    }
    b
}

/// A block's entries, and the values of theirs that didn't fit (by entry number).
type Unpacked = (Vec<Entry>, Vec<(u32, Wide)>);

fn unpack(b: &[u8]) -> WireEntry {
    let mut v = [0u64; 4];
    for (to, from) in v.iter_mut().zip(b[..32].as_chunks::<8>().0) {
        *to = u64::from_le_bytes(*from);
    }
    let mut n = [0u32; 8];
    for (to, from) in n.iter_mut().zip(b[32..64].as_chunks::<4>().0) {
        *to = u32::from_le_bytes(*from);
    }
    WireEntry {
        tail_off: v[0],
        size: v[1],
        mtime: v[2] as i64,
        ctime: v[3] as i64,
        tail_len: n[0],
        parent: n[1],
        name_off: n[2],
        archive_len: n[3],
        ext: n[4],
        attrib: n[5],
        generation: n[6],
        flags: n[7] as u8,
        indexed_at: 0,
    }
}

/// Writes the index after its header, which the caller wrote as `HEADER`
/// zero bytes and patches with what this returns: the entries, those not
/// removed, and where the table is and how long. Removed entries no other
/// entry's path goes through are left out, as `snapshot::write` does.
pub(super) fn write<W: Write>(w: &mut W, s: &SnapshotRef<'_>) -> io::Result<[u64; 4]> {
    let renumber = |i: u32| s.renumber[i as usize];
    let kept = || {
        s.order
            .iter()
            .map(|&i| (i as usize, &s.entries[i as usize]))
    };
    let tail = |e: &Entry| {
        s.arena
            .get(e.tail_range())
            .ok_or_else(|| invalid("entry outside arena"))
    };
    let parents: Vec<u32> = kept()
        .map(|(_, e)| match e.parent() {
            NO_PARENT => NO_PARENT,
            p => renumber(p),
        })
        .collect();
    let n = parents.len();
    // Backwards, so each folder's children are listed in order.
    let (mut first, mut next) = (vec![NONE; n + 1], vec![NONE; n]);
    for (i, &p) in parents.iter().enumerate().rev() {
        let up = if p == NO_PARENT { n } else { p as usize };
        next[i] = std::mem::replace(&mut first[up], i as u32);
    }

    let mut at = HEADER as u64;
    let mut table = vec![];
    put(&mut table, PARTS.len() as u64);

    let mut b = Blocks::new(w, &mut at, Part::Tails, 0);
    for (_, e) in kept() {
        b.push(tail(e)?.as_bytes())?;
    }
    table.extend(b.finish()?);

    let mut b = Blocks::new(w, &mut at, Part::Records, 0);
    let (mut offs, mut off, mut live) = (Vec::with_capacity(n), 0u64, 0u64);
    for (_, e) in kept() {
        offs.push(off);
        off += e.tail_range().len() as u64;
        live += u64::from(!e.dead());
    }
    let per = b.block / RECORD;
    b.push_made(n.div_ceil(per), |k| {
        let mut raw = Vec::with_capacity(per * RECORD);
        for j in k * per..((k + 1) * per).min(n) {
            let i = s.order[j];
            let e = &s.entries[i as usize];
            let wire = e
                .moved(offs[j], parents[j])
                .to_wire(s.extras.get(&i), tail(e)?);
            raw.extend_from_slice(&pack(&wire, next[j]));
        }
        Ok(raw)
    })?;
    table.extend(b.finish()?);
    drop((parents, next, offs));

    let mut b = Blocks::new(w, &mut at, Part::Firsts, 0);
    for f in &first {
        b.push(&f.to_le_bytes())?;
    }
    table.extend(b.finish()?);

    let rest = postcard::to_allocvec(&TailRef {
        exts: s.exts,
        extra: &s.extra,
        meta: &s.meta,
        crawl_gen: s.crawl_gen,
    })
    .map_err(|e| invalid(e.to_string()))?;
    let mut b = Blocks::new(w, &mut at, Part::Rest, rest.len() as u64);
    b.push(&rest)?;
    table.extend(b.finish()?);

    w.write_all(&table)?;
    Ok([n as u64, live, at, table.len() as u64])
}

/// A part's place in the file.
struct Section {
    raw_len: u64,
    block: u64,
    width: usize,
    /// Where each block starts, and one past the last.
    offsets: Vec<u64>,
}

struct Cur<'a> {
    b: &'a [u8],
    at: usize,
}

impl Cur<'_> {
    fn u(&mut self) -> io::Result<u64> {
        let mut v = 0u64;
        for i in 0..10 {
            let b = *self
                .b
                .get(self.at)
                .ok_or_else(|| invalid("table ends too soon"))?;
            self.at += 1;
            v |= u64::from(b & 0x7f) << (7 * i);
            if b & 0x80 == 0 {
                return Ok(v);
            }
        }
        Err(invalid("bad varint in table"))
    }
}

fn sections(table: &[u8], end: u64) -> io::Result<Vec<Section>> {
    let mut c = Cur { b: table, at: 0 };
    if c.u()? != PARTS.len() as u64 {
        return Err(invalid("unexpected parts"));
    }
    let mut at = HEADER as u64;
    let mut out = vec![];
    for part in PARTS {
        if c.u()? != part as u64 {
            return Err(invalid("parts out of order"));
        }
        let raw_len = c.u()?;
        let block = c.u()?;
        let width = c.u()?;
        let count = c.u()?;
        if block == 0 || block > MOST_BLOCK.max(raw_len) || width != part.width() as u64 {
            return Err(invalid("bad block size"));
        }
        if raw_len.div_ceil(block) != count || count > table.len() as u64 {
            return Err(invalid("block count does not match length"));
        }
        let mut offsets = Vec::with_capacity(count as usize + 1);
        offsets.push(at);
        for _ in 0..count {
            at = at
                .checked_add(c.u()?)
                .filter(|&a| a <= end)
                .ok_or_else(|| invalid("block past the table"))?;
            offsets.push(at);
        }
        out.push(Section {
            raw_len,
            block,
            width: width as usize,
            offsets,
        });
    }
    if at != end || c.at != table.len() {
        return Err(invalid("parts do not end at the table"));
    }
    Ok(out)
}

/// Decompresses a part's blocks `BATCH` at a time, in parallel, giving each
/// batch's bytes to `f` in order.
fn each_batch(
    file: &mut File,
    s: &Section,
    mut f: impl FnMut(Vec<Vec<u8>>) -> io::Result<()>,
) -> io::Result<()> {
    let blocks = s.offsets.len() - 1;
    let mut packed = vec![];
    for from in (0..blocks).step_by(BATCH) {
        let to = (from + BATCH).min(blocks);
        let (start, end) = (s.offsets[from], s.offsets[to]);
        packed.resize((end - start) as usize, 0);
        file.seek(SeekFrom::Start(start))?;
        file.read_exact(&mut packed)?;
        let raw: Vec<io::Result<Vec<u8>>> = (from..to)
            .into_par_iter()
            .map(|k| {
                let a = (s.offsets[k] - start) as usize;
                let b = (s.offsets[k + 1] - start) as usize;
                let want = s.block.min(s.raw_len - k as u64 * s.block) as usize;
                let out = zstd::bulk::decompress(&packed[a..b], want)?;
                if out.len() != want {
                    return Err(invalid("block shorter than its part says"));
                }
                Ok(unshuffle(out, s.width))
            })
            .collect();
        f(raw.into_iter().collect::<io::Result<_>>()?)?;
    }
    Ok(())
}

/// Reads a version 6 file whose header is `head`, as `snapshot::read_packed`
/// reads version 5. The links between entries are left: the index makes its
/// own.
pub(super) fn read(file: &mut File, head: &[u8; HEADER]) -> io::Result<Packed> {
    let le = |r: std::ops::Range<usize>| {
        let mut a = [0; 8];
        a.copy_from_slice(&head[r]);
        u64::from_le_bytes(a)
    };
    let (count, table_at, table_len) = (le(16..24), le(32..40), le(40..48));
    let len = file.metadata()?.len();
    if table_at.checked_add(table_len) != Some(len) || table_at < HEADER as u64 {
        return Err(invalid("table not at the end"));
    }
    let mut table = vec![0; table_len as usize];
    file.seek(SeekFrom::Start(table_at))?;
    file.read_exact(&mut table)?;
    let parts = sections(&table, table_at)?;
    let [tails, records, _, rest] = &parts[..] else {
        return Err(invalid("unexpected parts"));
    };
    if records.raw_len != count.saturating_mul(RECORD as u64) || count >= u64::from(NO_PARENT) {
        return Err(invalid("entry count does not match its records"));
    }

    // Growing by doubling left up to as much room again unused, held until
    // a crawl's end.
    let mut arena = Vec::new();
    arena
        .try_reserve_exact(tails.raw_len as usize)
        .map_err(|_| invalid("tails too long"))?;
    each_batch(file, tails, |raw| {
        raw.iter().for_each(|b| arena.extend_from_slice(b));
        Ok(())
    })?;
    let arena = String::from_utf8(arena).map_err(|_| invalid("arena is not UTF-8"))?;

    let mut entries = Vec::with_capacity(count as usize);
    let mut wides = vec![];
    each_batch(file, records, |raw| {
        let first = entries.len() as u32;
        let per = records.block as usize / RECORD;
        let done: Vec<io::Result<Unpacked>> = raw
            .par_iter()
            .enumerate()
            .map(|(k, b)| {
                let mut es = Vec::with_capacity(b.len() / RECORD);
                let mut ws = vec![];
                for (j, r) in b.as_chunks::<RECORD>().0.iter().enumerate() {
                    let (e, wide) = Entry::from_wire(&unpack(r), &arena)
                        .ok_or_else(|| invalid("entry outside arena"))?;
                    if !wide.is_empty() {
                        ws.push((first + (k * per + j) as u32, wide));
                    }
                    es.push(e);
                }
                Ok((es, ws))
            })
            .collect();
        for d in done {
            let (es, ws) = d?;
            entries.extend(es);
            wides.extend(ws);
        }
        Ok(())
    })?;

    let mut body = vec![];
    each_batch(file, rest, |raw| {
        raw.iter().for_each(|b| body.extend_from_slice(b));
        Ok(())
    })?;
    let t: Tail = postcard::from_bytes(&body).map_err(|e| invalid(format!("tail: {e}")))?;
    Ok((
        Snapshot {
            arena,
            entries,
            exts: t.exts,
            extra: t.extra,
            meta: t.meta,
            crawl_gen: t.crawl_gen,
        },
        wides,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::FileRecord;
    use crate::store::memory_store::state::IndexState;

    fn rec(path: &str, dir: bool, size: u64) -> FileRecord {
        FileRecord {
            id: None,
            path: path.into(),
            name: path.rsplit('/').next().unwrap_or_default().into(),
            extension: None,
            size_bytes: size,
            mtime: 1_700_000_000,
            ctime: 0,
            is_dir: dir,
            is_hidden: false,
            is_symlink: false,
            attrib_bitmask: 0,
            content_indexed: false,
            tantivy_id: None,
            indexed_at: 0,
            archive_path: None,
        }
    }

    fn saved(st: &IndexState) -> (tempfile::NamedTempFile, [u64; 4]) {
        let mut out = tempfile::NamedTempFile::new().unwrap();
        out.write_all(&[0; HEADER]).unwrap();
        let n = write(out.as_file_mut(), &st.copy_for_save().to_snapshot()).unwrap();
        (out, n)
    }

    /// Every part's bytes, decompressed.
    fn parts(f: &tempfile::NamedTempFile, n: [u64; 4]) -> Vec<Vec<u8>> {
        let bytes = std::fs::read(f.path()).unwrap();
        let table = &bytes[n[2] as usize..];
        sections(table, n[2])
            .unwrap()
            .iter()
            .map(|s| {
                let mut all = vec![];
                each_batch(&mut f.reopen().unwrap(), s, |raw| {
                    raw.iter().for_each(|b| all.extend_from_slice(b));
                    Ok(())
                })
                .unwrap();
                all
            })
            .collect()
    }

    #[test]
    fn records_link_each_folder_to_its_children_in_order() {
        let mut recs = vec![rec("/r", true, 0)];
        // Enough to cross blocks and batches of them.
        for i in 0..2000 {
            recs.push(rec(&format!("/r/d{i}"), true, 0));
            for k in 0..60 {
                recs.push(rec(&format!("/r/d{i}/f{k}.txt"), false, k));
            }
        }
        let mut st = IndexState::from_records(recs);
        // A folder removed while what's in it stays is written, as dead.
        assert!(st.remove("/r/d3"));
        let (f, n) = saved(&st);
        let [count, live, ..] = n;
        assert_eq!((count, live), (122_001, 122_000));
        let p = parts(&f, n);
        let records: Vec<(WireEntry, u32)> = p[1]
            .as_chunks::<RECORD>()
            .0
            .iter()
            .map(|r| {
                let next = u32::from_le_bytes(r[64..68].try_into().unwrap());
                (unpack(r), next)
            })
            .collect();
        let firsts: Vec<u32> = p[2]
            .as_chunks::<4>()
            .0
            .iter()
            .map(|b| u32::from_le_bytes(*b))
            .collect();
        assert_eq!((records.len(), firsts.len()), (122_001, 122_002));
        // The only root comes first, then its folders in order.
        assert_eq!(firsts[122_001], 0);
        assert_eq!(records[0].1, NONE);
        let mut kids = vec![];
        let mut i = firsts[0];
        while i != NONE {
            assert_eq!(records[i as usize].0.parent, 0);
            kids.push(i);
            i = records[i as usize].1;
        }
        assert_eq!(kids.len(), 2000);
        assert!(kids.windows(2).all(|w| w[0] < w[1]));
        let d3 = kids[3] as usize;
        assert_eq!(records[d3].0.flags & 32, 32);
        let tail = |w: &WireEntry| &p[0][w.tail_off as usize..][..w.tail_len as usize];
        assert_eq!(tail(&records[d3].0), b"/d3");
        let f7 = records[firsts[d3] as usize + 7].0;
        assert_eq!(tail(&f7), b"/f7.txt");
        assert_eq!(f7.size, 7);
    }

    #[test]
    fn a_damaged_table_is_refused() {
        let st =
            IndexState::from_records((0..500).map(|i| rec(&format!("/a{i}"), false, i)).collect());
        let (f, n) = saved(&st);
        let bytes = std::fs::read(f.path()).unwrap();
        let table = &bytes[n[2] as usize..];
        assert!(sections(table, n[2]).is_ok());
        assert!(sections(&table[..table.len() - 1], n[2]).is_err());
        assert!(sections(table, n[2] + 1).is_err());
        let mut lie = table.to_vec();
        // The tails' part named as the records'.
        lie[1] = 1;
        assert!(sections(&lie, n[2]).is_err());
    }
}
