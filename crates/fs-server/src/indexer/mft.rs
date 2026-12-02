//! First-index crawl from the NTFS master file table, for Windows.
//!
//! Walking directories costs at least one system call per directory and
//! visits the disk in directory order. The MFT holds one record per file with
//! its name, parent, timestamps and size, so one sequential read of it can
//! replace the walk. The USN journal's enumeration call was not enough: it
//! gives names and parents, but no sizes or dates.
//!
//! Everything here reads through [`Volume`], so the parser runs against
//! synthetic images in tests on any platform. Only [`open_volume`] is
//! Windows-specific; it needs administrator rights. Every failure is reported
//! so the crawl can fall back to walking directories.

use std::collections::HashMap;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use super::priority::Background;

const ROOT_RECORD: u32 = 5;
/// Records below this are NTFS's own metafiles (`$MFT`, `$Bitmap`, ...),
/// which directory listings never show.
const FIRST_USER_RECORD: u32 = 24;

const ATTR_STANDARD_INFORMATION: u32 = 0x10;
const ATTR_ATTRIBUTE_LIST: u32 = 0x20;
const ATTR_FILE_NAME: u32 = 0x30;
const ATTR_DATA: u32 = 0x80;
const ATTR_REPARSE_POINT: u32 = 0xC0;
const ATTR_BITMAP: u32 = 0xB0;
const ATTR_END: u32 = 0xFFFF_FFFF;

const RECORD_IN_USE: u16 = 1;
const RECORD_IS_DIRECTORY: u16 = 2;
const NAMESPACE_DOS: u8 = 2;
const REFERENCE_MASK: u64 = 0x0000_FFFF_FFFF_FFFF;
const REPARSE_SYMLINK: u32 = 0xA000_000C;
const REPARSE_MOUNT_POINT: u32 = 0xA000_0003;
/// Update sequence protection covers units of 512 bytes whatever the
/// volume's sector size is.
const FIXUP_STRIDE: usize = 512;
const FILETIME_TICKS_PER_SEC: u64 = 10_000_000;
const FILETIME_TO_UNIX_SECS: i64 = 11_644_473_600;
/// Bytes per read; aligned to whole clusters when used. Three are held per
/// volume (one being read, one being parsed, one waiting), and the volumes of
/// several disks are read at once.
const READ_CHUNK: u64 = 1 << 22;
/// Bytes per read on a drive with a seek penalty (a hard disk): another
/// program's read that arrives meanwhile waits behind one of these, about
/// 6 ms at a hard disk's speed rather than 25 ms.
const SEEK_READ_CHUNK: u64 = 1 << 20;
/// Records not in use are skipped only in runs at least this long: on a hard
/// disk a seek costs about as much as reading a few MB, so reading through a
/// shorter gap is quicker than going round it.
const SKIP_GAP: u64 = 4 << 20;
/// Raw volume reads must be sector aligned; this suits 512 and 4096 sectors.
const BOOT_READ: usize = 4096;

/// `Sync`, since one thread reads the table while another parses it.
pub trait Volume: Sync {
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<()>;

    /// Whether the drive pays for seeks, as a hard disk does; `None` when it
    /// doesn't say.
    fn seek_penalty(&self) -> Option<bool> {
        None
    }
}

/// Bytes per read for a drive that reports `seek_penalty`.
fn read_chunk(seek_penalty: Option<bool>) -> u64 {
    match seek_penalty {
        Some(true) => SEEK_READ_CHUNK,
        _ => READ_CHUNK,
    }
}

fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?))
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

fn u64_at(b: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(b.get(at..at + 8)?.try_into().ok()?))
}

fn filetime_to_unix(ticks: u64) -> i64 {
    ((ticks / FILETIME_TICKS_PER_SEC) as i64 - FILETIME_TO_UNIX_SECS).max(0)
}

struct Geometry {
    cluster: u64,
    mft_offset: u64,
    record: usize,
}

fn parse_boot(b: &[u8]) -> Option<Geometry> {
    if b.get(3..11)? != b"NTFS    " {
        return None;
    }
    let sector = u64::from(u16_at(b, 11)?);
    let cluster = sector * u64::from(*b.get(13)?);
    let per_record = *b.get(64)? as i8;
    let record = if per_record < 0 {
        1usize.checked_shl(u32::from(per_record.unsigned_abs()))?
    } else {
        usize::try_from(i64::from(per_record) * cluster as i64).ok()?
    };
    let valid = cluster > 0 && (FIXUP_STRIDE..=1 << 16).contains(&record);
    valid.then_some(Geometry {
        cluster,
        mft_offset: u64_at(b, 48)?.checked_mul(cluster)?,
        record,
    })
}

/// Restores the two bytes NTFS swaps out at the end of each 512-byte unit. A
/// mismatch is a torn record, which a live volume can legitimately have.
fn apply_fixups(record: &mut [u8]) -> Option<()> {
    let offset = usize::from(u16_at(record, 4)?);
    let count = usize::from(u16_at(record, 6)?);
    if count == 0 || (count - 1) * FIXUP_STRIDE > record.len() {
        return None;
    }
    let check = *record.get(offset..offset + 2)?.first_chunk::<2>()?;
    for unit in 1..count {
        let end = unit * FIXUP_STRIDE;
        let fix = *record
            .get(offset + 2 * unit..offset + 2 * unit + 2)?
            .first_chunk::<2>()?;
        let tail = record.get_mut(end - 2..end)?;
        if tail != check {
            return None;
        }
        tail.copy_from_slice(&fix);
    }
    Some(())
}

struct Attribute<'a> {
    kind: u32,
    non_resident: bool,
    named: bool,
    raw: &'a [u8],
}

impl<'a> Attribute<'a> {
    fn content(&self) -> Option<&'a [u8]> {
        if self.non_resident {
            return None;
        }
        let len = u32_at(self.raw, 16)? as usize;
        let off = usize::from(u16_at(self.raw, 20)?);
        self.raw.get(off..off + len)
    }

    /// The real size, which only the extent starting at VCN 0 carries.
    fn data_size(&self) -> Option<u64> {
        if !self.non_resident {
            return Some(u64::from(u32_at(self.raw, 16)?));
        }
        (u64_at(self.raw, 16)? == 0)
            .then(|| u64_at(self.raw, 48))
            .flatten()
    }
}

fn attributes(record: &[u8]) -> impl Iterator<Item = Attribute<'_>> {
    let mut at = u16_at(record, 20).map_or(usize::MAX, usize::from);
    std::iter::from_fn(move || {
        let kind = u32_at(record, at)?;
        if kind == ATTR_END {
            return None;
        }
        let len = u32_at(record, at + 4)? as usize;
        if len < 16 {
            return None;
        }
        let raw = record.get(at..at + len)?;
        at += len;
        Some(Attribute {
            kind,
            non_resident: *raw.get(8)? != 0,
            named: *raw.get(9)? != 0,
            raw,
        })
    })
}

/// Byte ranges of a non-resident attribute's data, in order.
fn data_runs(attr: &Attribute<'_>, cluster: u64) -> Option<Vec<(u64, u64)>> {
    let list = attr.raw.get(usize::from(u16_at(attr.raw, 32)?)..)?;
    let mut runs = Vec::new();
    let mut lcn = 0i64;
    let mut at = 0;
    loop {
        let header = *list.get(at)?;
        if header == 0 {
            return Some(runs);
        }
        let (len_size, off_size) = (usize::from(header & 15), usize::from(header >> 4));
        if len_size == 0 || len_size > 8 || off_size == 0 || off_size > 8 {
            return None;
        }
        at += 1;
        let mut length = 0u64;
        for (i, b) in list.get(at..at + len_size)?.iter().enumerate() {
            length |= u64::from(*b) << (8 * i);
        }
        at += len_size;
        let bytes = list.get(at..at + off_size)?;
        let mut delta = i64::from(bytes[off_size - 1] as i8);
        for b in bytes[..off_size - 1].iter().rev() {
            delta = (delta << 8) | i64::from(*b);
        }
        at += off_size;
        lcn = lcn.checked_add(delta)?;
        runs.push((
            u64::try_from(lcn).ok()?.checked_mul(cluster)?,
            length.checked_mul(cluster)?,
        ));
    }
}

/// Where the file table is and how big: its extents on disk (byte offset,
/// bytes), its size, and the bitmap of records in use, when it can be read.
struct Layout {
    extents: Vec<(u64, u64)>,
    size: u64,
    bitmap: Option<Vec<u8>>,
}

/// The `$MFT`'s `$BITMAP`: one bit per record, set if it's in use. Without
/// it every record is read, as before.
fn read_bitmap(vol: &impl Volume, geo: &Geometry, attr: &Attribute<'_>) -> Option<Vec<u8>> {
    if !attr.non_resident {
        return attr.content().map(<[u8]>::to_vec);
    }
    let size = usize::try_from(attr.data_size()?).ok()?;
    let mut out = Vec::with_capacity(size);
    for (start, length) in data_runs(attr, geo.cluster)? {
        if out.len() >= size {
            break;
        }
        let mut part = vec![0u8; usize::try_from(length).ok()?];
        vol.read_at(start, &mut part).ok()?;
        out.extend_from_slice(&part);
    }
    out.truncate(size);
    (out.len() == size).then_some(out)
}

fn mft_layout(vol: &impl Volume, geo: &Geometry) -> Result<Layout, String> {
    let mut first = vec![0u8; (geo.record as u64).max(geo.cluster) as usize];
    vol.read_at(geo.mft_offset, &mut first)
        .map_err(|e| format!("read $MFT record: {e}"))?;
    let record = &mut first[..geo.record];
    if !record.starts_with(b"FILE") || apply_fixups(record).is_none() {
        return Err("$MFT record is damaged".into());
    }
    if attributes(record).any(|a| a.kind == ATTR_ATTRIBUTE_LIST) {
        return Err("$MFT is split across records, which is not supported".into());
    }
    let data = attributes(record)
        .find(|a| a.kind == ATTR_DATA && !a.named && a.non_resident)
        .ok_or("$MFT has no data attribute")?;
    let size = data.data_size().ok_or("$MFT has no size")?;
    let extents = data_runs(&data, geo.cluster).ok_or("$MFT data runs are damaged")?;
    let bitmap = attributes(record)
        .find(|a| a.kind == ATTR_BITMAP && !a.named)
        .and_then(|a| read_bitmap(vol, geo, &a));
    Ok(Layout {
        extents,
        size,
        bitmap,
    })
}

/// One read of the table: `bytes` at `offset` on the disk, holding the
/// records from `first` on.
#[derive(Debug, PartialEq)]
struct Piece {
    offset: u64,
    bytes: u64,
    first: u32,
}

/// The reads that cover every record in use, in order, each at most `chunk`
/// bytes. They go by blocks of whole clusters (or records, if larger), so each
/// read stays aligned to the disk's sectors. A gap of unused blocks shorter
/// than `SKIP_GAP` is read through.
fn plan(layout: &Layout, record: u64, block: u64, chunk: u64) -> Vec<Piece> {
    let per_block = (block / record).max(1);
    let blocks = layout.size.div_ceil(block);
    let used = |b: u64| -> bool {
        let Some(bits) = &layout.bitmap else {
            return true;
        };
        (b * per_block..(b + 1) * per_block).any(|n| {
            // A record past the bitmap's end is read, to be safe.
            bits.get((n / 8) as usize)
                .is_none_or(|byte| byte >> (n % 8) & 1 != 0)
        })
    };
    // Runs of blocks to read, [from, to).
    let gap = (SKIP_GAP / block).max(1);
    let mut runs: Vec<(u64, u64)> = Vec::new();
    let mut b = 0;
    while b < blocks {
        if !used(b) {
            b += 1;
            continue;
        }
        match runs.last_mut() {
            Some(last) if b - last.1 < gap => last.1 = b + 1,
            _ => runs.push((b, b + 1)),
        }
        b += 1;
    }

    let mut pieces = Vec::new();
    let mut vcn = 0u64; // byte offset in the table where the extent starts
    for &(start, length) in &layout.extents {
        let (lo, hi) = (vcn, vcn + length);
        for &(from, to) in &runs {
            let (from, to) = ((from * block).max(lo), (to * block).min(hi));
            let mut at = from;
            while at < to {
                let bytes = chunk.min(to - at);
                pieces.push(Piece {
                    offset: start + (at - lo),
                    bytes,
                    first: (at / record) as u32,
                });
                at += bytes;
            }
        }
        vcn = hi;
    }
    pieces
}

const NO_LINK: u32 = u32::MAX;

// One per record. Names live in `Table::names` and links in `Table::links`:
// a `Vec` and a `Box<str>` per record cost two allocations each, about 130
// MB over the 1.4M records of a whole volume. 32 bytes, against 40 with
// separate flags and the whole reparse tag: the table of a volume is held
// while it is crawled, next to the index it fills.
struct Node {
    size: u64,
    mtime: i64,
    ctime: i64,
    /// Head of this record's list in `Table::links`.
    first_link: u32,
    /// The low half of the `FILE_ATTRIBUTE_*` bits, which holds every bit
    /// `fs_protocol::attrib::from_windows` maps.
    attributes: u16,
    flags: u8,
}

const _: () = assert!(std::mem::size_of::<Node>() == 32);

const NODE_IN_USE: u8 = 1;
const NODE_DIR: u8 = 2;
/// A symbolic link or mount point, which a walk does not enter.
const NODE_LINK: u8 = 4;

impl Node {
    fn in_use(&self) -> bool {
        self.flags & NODE_IN_USE != 0
    }

    fn is_dir(&self) -> bool {
        self.flags & NODE_DIR != 0
    }

    fn set(&mut self, flag: u8, on: bool) {
        if on {
            self.flags |= flag;
        } else {
            self.flags &= !flag;
        }
    }
}

impl Default for Node {
    fn default() -> Self {
        Self {
            size: 0,
            mtime: 0,
            ctime: 0,
            first_link: NO_LINK,
            attributes: 0,
            flags: 0,
        }
    }
}

/// One name of a record in its parent directory; hard links have several.
struct Link {
    parent: u32,
    next: u32,
    name_off: u32,
    name_len: u32,
}

#[derive(Default)]
struct Table {
    nodes: Vec<Node>,
    links: Vec<Link>,
    names: String,
}

impl Table {
    fn name(&self, link: u32) -> &str {
        let l = &self.links[link as usize];
        &self.names[l.name_off as usize..(l.name_off + l.name_len) as usize]
    }

    fn links_of(&self, node: u32) -> impl Iterator<Item = u32> + '_ {
        let mut at = self.nodes[node as usize].first_link;
        std::iter::from_fn(move || {
            let cur = at;
            (cur != NO_LINK).then(|| {
                at = self.links[cur as usize].next;
                cur
            })
        })
    }

    /// Adds a name unless the record already has it under that parent.
    fn add_link(&mut self, node: u32, parent: u32, units: impl Iterator<Item = u16>) -> Option<()> {
        let start = self.names.len();
        self.names
            .extend(char::decode_utf16(units).map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER)));
        let name_off = u32::try_from(start).ok()?;
        let name_len = u32::try_from(self.names.len() - start).ok()?;
        let duplicate = self.links_of(node).any(|l| {
            self.links[l as usize].parent == parent && self.name(l) == &self.names[start..]
        });
        if duplicate {
            self.names.truncate(start);
            return Some(());
        }
        let link = u32::try_from(self.links.len()).ok()?;
        let head = &mut self.nodes[node as usize].first_link;
        self.links.push(Link {
            parent,
            next: *head,
            name_off,
            name_len,
        });
        *head = link;
        Some(())
    }
}

/// One file as the crawl sees it.
pub struct MftFile {
    pub is_dir: bool,
    pub is_symlink: bool,
    pub size: u64,
    pub mtime: i64,
    pub ctime: i64,
    pub attributes: u32,
}

fn merge_record(table: &mut Table, number: u32, record: &[u8]) -> Option<()> {
    let flags = u16_at(record, 22)?;
    let base = (u64_at(record, 32)? & REFERENCE_MASK) as u32;
    let index = if base == 0 { number } else { base };
    if index as usize >= table.nodes.len() {
        table.nodes.resize_with(index as usize + 1, Node::default);
    }
    let node = &mut table.nodes[index as usize];
    if base == 0 {
        node.set(NODE_IN_USE, flags & RECORD_IN_USE != 0);
        node.set(NODE_DIR, flags & RECORD_IS_DIRECTORY != 0);
    }
    for attr in attributes(record) {
        let node = &mut table.nodes[index as usize];
        match attr.kind {
            ATTR_STANDARD_INFORMATION => {
                let c = attr.content()?;
                node.ctime = filetime_to_unix(u64_at(c, 0)?);
                node.mtime = filetime_to_unix(u64_at(c, 8)?);
                node.attributes = u32_at(c, 32)? as u16;
            }
            ATTR_FILE_NAME => {
                let c = attr.content()?;
                if *c.get(65)? == NAMESPACE_DOS {
                    continue;
                }
                let parent = (u64_at(c, 0)? & REFERENCE_MASK) as u32;
                let units = c
                    .get(66..66 + 2 * usize::from(*c.get(64)?))?
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|u| u16::from_le_bytes(*u));
                table.add_link(index, parent, units)?;
            }
            ATTR_DATA if !attr.named => {
                if let Some(size) = attr.data_size() {
                    node.size = size;
                }
            }
            ATTR_REPARSE_POINT => {
                if let Some(c) = attr.content() {
                    let tag = u32_at(c, 0)?;
                    node.set(
                        NODE_LINK,
                        matches!(tag, REPARSE_SYMLINK | REPARSE_MOUNT_POINT),
                    );
                }
            }
            _ => {}
        }
    }
    Some(())
}

/// The whole file table of one volume, ready to walk.
pub struct MftIndex {
    table: Table,
    /// `(parent, child, link)`, sorted so a directory's children are
    /// one binary search away.
    children: Vec<(u32, u32, u32)>,
    /// Bytes of the table read, and its size: the records not in use are
    /// mostly not read.
    bytes: (u64, u64),
}

impl MftIndex {
    pub fn read(vol: &impl Volume) -> Result<Self, String> {
        Self::read_with(vol, false)
    }

    /// Reads the table; `background` runs the thread reading the disk at
    /// background priority ([`Background`]), for a rescan. The calling
    /// thread, which parses, keeps the priority it has.
    pub fn read_with(vol: &impl Volume, background: bool) -> Result<Self, String> {
        let mut boot = vec![0u8; BOOT_READ];
        vol.read_at(0, &mut boot)
            .map_err(|e| format!("read boot sector: {e}"))?;
        let geo = parse_boot(&boot).ok_or("not an NTFS volume")?;
        let layout = mft_layout(vol, &geo)?;

        let record = geo.record as u64;
        let block = geo.cluster.max(record);
        let chunk = read_chunk(vol.seek_penalty());
        let chunk = (chunk - chunk % block).max(block);
        let total = layout.size / record;
        let pieces = plan(&layout, record, block, chunk);
        let bytes = (pieces.iter().map(|p| p.bytes).sum(), layout.size);
        let mut table = Table::default();
        table.nodes.reserve(total as usize);

        // One thread reads while this one parses what it read before, so the
        // disk isn't left idle while records are parsed. Buffers go round
        // between them.
        std::thread::scope(|s| -> Result<(), String> {
            let (full_tx, full_rx) =
                std::sync::mpsc::sync_channel::<io::Result<(Vec<u8>, &Piece)>>(1);
            let (empty_tx, empty_rx) = std::sync::mpsc::channel::<Vec<u8>>();
            for _ in 0..3 {
                let _ = empty_tx.send(vec![0u8; chunk as usize]);
            }
            let pieces = &pieces;
            s.spawn(move || {
                let _priority = background.then(Background::begin);
                for piece in pieces {
                    let Ok(mut buf) = empty_rx.recv() else { return };
                    let read = vol.read_at(piece.offset, &mut buf[..piece.bytes as usize]);
                    let failed = read.is_err();
                    if full_tx.send(read.map(|()| (buf, piece))).is_err() || failed {
                        return;
                    }
                }
            });
            for got in full_rx {
                let (mut buf, piece) = got.map_err(|e| format!("read $MFT: {e}"))?;
                let records = buf[..piece.bytes as usize].chunks_exact_mut(geo.record);
                for (number, rec) in (piece.first..).zip(records) {
                    if u64::from(number) >= total {
                        break;
                    }
                    if rec.starts_with(b"FILE") && apply_fixups(rec).is_some() {
                        // A record that does not parse is skipped like a torn
                        // one; later changes come from the change log.
                        let _ = merge_record(&mut table, number, rec);
                    }
                }
                let _ = empty_tx.send(buf);
            }
            Ok(())
        })?;
        if table.nodes.len() <= ROOT_RECORD as usize || !table.nodes[ROOT_RECORD as usize].in_use()
        {
            return Err("$MFT has no root directory".into());
        }
        table.names.shrink_to_fit();

        let mut children = Vec::with_capacity(table.links.len());
        for (child, node) in table.nodes.iter().enumerate() {
            if !node.in_use() || (child as u32) < FIRST_USER_RECORD {
                continue;
            }
            for link in table.links_of(child as u32) {
                children.push((table.links[link as usize].parent, child as u32, link));
            }
        }
        children.sort_unstable();
        Ok(Self {
            table,
            children,
            bytes,
        })
    }

    fn children_of(&self, dir: u32) -> &[(u32, u32, u32)] {
        let start = self.children.partition_point(|c| c.0 < dir);
        let len = self.children[start..].partition_point(|c| c.0 == dir);
        &self.children[start..start + len]
    }

    fn file(&self, number: u32) -> MftFile {
        let n = &self.table.nodes[number as usize];
        MftFile {
            is_dir: n.is_dir(),
            is_symlink: n.flags & NODE_LINK != 0,
            size: if n.is_dir() { 0 } else { n.size },
            mtime: n.mtime,
            ctime: n.ctime,
            attributes: u32::from(n.attributes),
        }
    }

    fn find(&self, root: &Path) -> Result<u32, String> {
        let mut at = ROOT_RECORD;
        for part in root.components() {
            let Component::Normal(part) = part else {
                continue;
            };
            let want = part.to_string_lossy().to_lowercase();
            at = self
                .children_of(at)
                .iter()
                .find(|(_, _, link)| self.table.name(*link).to_lowercase() == want)
                .map(|c| c.1)
                .ok_or_else(|| format!("{} is not in the file table", root.display()))?;
        }
        Ok(at)
    }

    /// Entries `walk` would visit under `root`, with no exclusions, and the
    /// bytes of their names; reads numbers only, so it costs a fraction of
    /// the walk.
    pub fn count_under(&self, root: &Path) -> Result<(usize, usize), String> {
        let mut stack = vec![self.find(root)?];
        let (mut entries, mut name_bytes) = (0, 0);
        while let Some(number) = stack.pop() {
            entries += 1;
            let file = self.file(number);
            if !file.is_dir || file.is_symlink {
                continue;
            }
            for (_, child, link) in self.children_of(number) {
                name_bytes += self.table.name(*link).len();
                stack.push(*child);
            }
        }
        Ok((entries, name_bytes))
    }

    /// Visits `root` and everything below it, each directory before its
    /// contents; `visit` returns false to leave a path out, and its subtree.
    /// Fails only before the first visit, so a caller that streams what it
    /// visits has sent nothing when this returns an error.
    pub fn walk(
        &self,
        root: &Path,
        mut visit: impl FnMut(&Path, &MftFile) -> bool,
    ) -> Result<(), String> {
        let top = self.find(root)?;
        let mut stack = vec![(top, root.to_path_buf())];
        while let Some((number, path)) = stack.pop() {
            let file = self.file(number);
            if !visit(&path, &file) || !file.is_dir || file.is_symlink {
                continue;
            }
            for (_, child, link) in self.children_of(number) {
                stack.push((*child, path.join(self.table.name(*link))));
            }
        }
        Ok(())
    }
}

/// `C:` for a path on a lettered drive. A volume mounted on a folder has no
/// letter here, and the walk handles it.
fn drive_of(path: &Path) -> Result<String, String> {
    match path.components().next() {
        Some(Component::Prefix(p)) => match p.kind() {
            std::path::Prefix::Disk(d) | std::path::Prefix::VerbatimDisk(d) => {
                Ok(format!("{}:", char::from(d).to_ascii_uppercase()))
            }
            _ => Err(format!("{} is not on a drive letter", path.display())),
        },
        _ => Err(format!("{} is not on a drive letter", path.display())),
    }
}

#[cfg(windows)]
fn open_volume(drive: &str) -> Result<impl Volume, String> {
    use std::os::windows::fs::{FileExt, OpenOptionsExt};

    struct Disk(std::fs::File);

    impl Volume for Disk {
        fn seek_penalty(&self) -> Option<bool> {
            use std::os::windows::io::AsRawHandle;
            use windows::Win32::Foundation::HANDLE;
            use windows::Win32::System::Ioctl::{
                PropertyStandardQuery, StorageDeviceSeekPenaltyProperty,
                DEVICE_SEEK_PENALTY_DESCRIPTOR, IOCTL_STORAGE_QUERY_PROPERTY,
                STORAGE_PROPERTY_QUERY,
            };
            use windows::Win32::System::IO::DeviceIoControl;

            let query = STORAGE_PROPERTY_QUERY {
                PropertyId: StorageDeviceSeekPenaltyProperty,
                QueryType: PropertyStandardQuery,
                ..Default::default()
            };
            let mut out = DEVICE_SEEK_PENALTY_DESCRIPTOR::default();
            let mut got = 0u32;
            // SAFETY: `query` and `out` are valid for the sizes passed and
            // outlive the synchronous call; the handle is the open volume's.
            unsafe {
                DeviceIoControl(
                    HANDLE(self.0.as_raw_handle()),
                    IOCTL_STORAGE_QUERY_PROPERTY,
                    Some((&raw const query).cast()),
                    size_of::<STORAGE_PROPERTY_QUERY>() as u32,
                    Some((&raw mut out).cast()),
                    size_of::<DEVICE_SEEK_PENALTY_DESCRIPTOR>() as u32,
                    Some(&mut got),
                    None,
                )
            }
            .ok()?;
            (got as usize >= size_of::<DEVICE_SEEK_PENALTY_DESCRIPTOR>())
                .then_some(out.IncursSeekPenalty)
        }

        fn read_at(&self, mut offset: u64, mut buf: &mut [u8]) -> io::Result<()> {
            while !buf.is_empty() {
                match self.0.seek_read(buf, offset)? {
                    0 => return Err(io::ErrorKind::UnexpectedEof.into()),
                    n => {
                        offset += n as u64;
                        buf = &mut buf[n..];
                    }
                }
            }
            Ok(())
        }
    }

    const FILE_SHARE_READ_WRITE_DELETE: u32 = 7;
    std::fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ_WRITE_DELETE)
        .open(format!(r"\\.\{drive}"))
        .map(Disk)
        .map_err(|e| format!(r"open \\.\{drive}: {e}"))
}

#[cfg(not(windows))]
fn open_volume(drive: &str) -> Result<NoVolume, String> {
    Err(format!("reading {drive} directly needs Windows"))
}

#[cfg(not(windows))]
struct NoVolume;

#[cfg(not(windows))]
impl Volume for NoVolume {
    fn read_at(&self, _: u64, _: &mut [u8]) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }
}

/// Volumes already read by this crawl, since several roots often share one.
#[derive(Default)]
pub struct MftCache(HashMap<String, Arc<MftIndex>>);

/// Whether `path` is a whole volume, such as `C:\`.
pub fn is_volume_root(path: &Path) -> bool {
    let mut parts = path.components();
    matches!(
        (parts.next(), parts.next(), parts.next()),
        (Some(Component::Prefix(p)), Some(Component::RootDir), None)
            if matches!(p.kind(), std::path::Prefix::Disk(_) | std::path::Prefix::VerbatimDisk(_))
    )
}

impl MftCache {
    /// Whether this drive's table has been read already.
    pub fn has_drive_of(&self, root: &Path) -> bool {
        drive_of(root).is_ok_and(|d| self.0.contains_key(&d))
    }

    /// Frees this drive's table unless a root in `later` is on that drive.
    pub fn release_unless_needed(&mut self, root: &Path, later: &[PathBuf]) {
        let Ok(drive) = drive_of(root) else { return };
        if !later.iter().any(|p| drive_of(p).is_ok_and(|d| d == drive)) {
            self.0.remove(&drive);
        }
    }

    /// The table of `root`'s drive, read now unless it was already;
    /// `background` reads it at background priority, for a rescan.
    pub fn for_root(&mut self, root: &Path, background: bool) -> Result<Arc<MftIndex>, String> {
        let drive = drive_of(root)?;
        if let Some(index) = self.0.get(&drive) {
            return Ok(Arc::clone(index));
        }
        let started = std::time::Instant::now();
        let vol = open_volume(&drive)?;
        if vol.seek_penalty() == Some(true) {
            tracing::info!("{drive} is on a hard disk: reading its file table 1 MB at a time");
        }
        let index = Arc::new(MftIndex::read_with(&vol, background)?);
        let mb = |b: u64| b as f64 / 1e6;
        tracing::info!(
            "file table of {drive}: read {:.0} of {:.0} MB in {:.1} s",
            mb(index.bytes.0),
            mb(index.bytes.1),
            started.elapsed().as_secs_f64()
        );
        self.0.insert(drive, Arc::clone(&index));
        Ok(index)
    }
}

#[cfg(test)]
#[path = "mft_tests.rs"]
mod tests;
