use std::cell::Cell;
use std::collections::HashMap;
use std::hash::BuildHasher;

use hashbrown::{DefaultHashBuilder, HashTable};
use serde::{Deserialize, Serialize};

use super::name_filter::{self, Bloom, NameFilters, Need, FILTER_BLOCK};
use super::snapshot::{Snapshot, SnapshotRef};
use super::sort::SortIndexes;
use super::{FileRecord, RecordView, SortKey};

// ---------------------------------------------------------------------------
// Packed entries
//
// As in Everything, an entry stores only the part of its path below its
// parent entry (`/name`; `!/inner` for an archive's top-level members; the
// whole path when the parent is not indexed) and the parent's entry number.
// Full paths are rebuilt by walking parents; names are slices of the tail.
// The path index holds entry numbers only. A removed entry that live entries
// still extend stays as a dead "ghost" so their paths keep resolving, until
// compaction drops it.
// ---------------------------------------------------------------------------

const F_DIR: u8 = 1;
const F_HIDDEN: u8 = 2;
const F_SYMLINK: u8 = 4;
const F_CONTENT: u8 = 8;
/// Entry has a row in `extra` (fields that are not slices of the path).
const F_EXTRA: u8 = 16;
/// Removed; kept only while live entries name it as an ancestor.
const F_DEAD: u8 = 32;

/// In a narrow field of [`Entry`]: the value is in the entry's `Extra`.
const WIDE16: u16 = u16::MAX;
const WIDE32: u32 = u32::MAX;

pub(super) const NO_PARENT: u32 = u32::MAX;

/// Dead entries tolerated before compaction, as a fraction of all entries.
const COMPACT_MIN_DEAD: usize = 4096;
const COMPACT_DEAD_DIVISOR: usize = 4;

/// One entry in memory: 48 bytes. The fields `index.fsid` keeps at full
/// width ([`WireEntry`]) are narrowed to what nearly every file needs, and a
/// value that does not fit (`WIDE16`/`WIDE32`) is kept in the entry's
/// [`Extra`] instead. At 72 bytes, entries were 280 of the 406 MB an index of
/// 4.07M entries held.
#[derive(Debug, Clone, Copy)]
pub(super) struct Entry {
    size: u64,
    tail_off: u32,
    /// Bits 32-39 of the tail's offset.
    tail_hi: u8,
    flags: u8,
    /// Byte offset of the name within the tail.
    name_off: u16,
    tail_len: u32,
    /// Entry whose path this one extends; `NO_PARENT` means the tail is the
    /// whole path. Always lower than the entry's own number, so walks end.
    parent: u32,
    /// 1-based index into `exts`; 0 = no extension.
    ext: u32,
    /// Unix seconds, 1970 to 2106.
    mtime: u32,
    ctime: u32,
    indexed_at: u32,
    /// Crawl generation that last saw this entry; 0 = never tagged by a crawl.
    pub(super) generation: u32,
    /// Length of the archive-path prefix of the full path; 0 = not an
    /// archive entry.
    archive_len: u16,
    attrib: u16,
}

const _: () = assert!(std::mem::size_of::<Entry>() == 48);

/// An entry as `index.fsid` (v4 and v5) stores it.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub(super) struct WireEntry {
    tail_off: u64,
    tail_len: u32,
    parent: u32,
    name_off: u32,
    archive_len: u32,
    ext: u32,
    size: u64,
    mtime: i64,
    ctime: i64,
    indexed_at: i64,
    attrib: u32,
    flags: u8,
    generation: u32,
}

/// The values of an entry too wide for its narrow fields.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(super) struct Wide {
    name_off: Option<u32>,
    archive_len: Option<u32>,
    mtime: Option<i64>,
    ctime: Option<i64>,
    indexed_at: Option<i64>,
    attrib: Option<u32>,
}

impl Wide {
    pub(super) fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

fn narrow16(v: u32, wide: &mut Option<u32>) -> u16 {
    match u16::try_from(v) {
        Ok(n) if n != WIDE16 => n,
        _ => {
            *wide = Some(v);
            WIDE16
        }
    }
}

fn narrow_time(t: i64, wide: &mut Option<i64>) -> u32 {
    match u32::try_from(t) {
        Ok(n) if n != WIDE32 => n,
        _ => {
            *wide = Some(t);
            WIDE32
        }
    }
}

fn widen16(v: u16, wide: Option<u32>) -> u32 {
    match v {
        WIDE16 => wide.unwrap_or_default(),
        n => u32::from(n),
    }
}

fn widen_time(v: u32, wide: Option<i64>) -> i64 {
    match v {
        WIDE32 => wide.unwrap_or_default(),
        n => i64::from(n),
    }
}

/// An entry's fields that are not about where its tail is, at full width.
#[derive(Clone, Copy)]
struct Fields {
    name_off: u32,
    archive_len: u32,
    ext: u32,
    size: u64,
    mtime: i64,
    ctime: i64,
    indexed_at: i64,
    attrib: u32,
    flags: u8,
    generation: u32,
}

impl Entry {
    /// Packs `f`; the values too wide for the entry come back, to be kept in
    /// its `Extra`.
    fn new(tail_off: u64, tail_len: u32, parent: u32, f: Fields) -> (Self, Wide) {
        let mut w = Wide::default();
        let e = Self {
            size: f.size,
            tail_off: tail_off as u32,
            tail_hi: (tail_off >> 32) as u8,
            flags: f.flags,
            name_off: narrow16(f.name_off, &mut w.name_off),
            tail_len,
            parent,
            ext: f.ext,
            mtime: narrow_time(f.mtime, &mut w.mtime),
            ctime: narrow_time(f.ctime, &mut w.ctime),
            indexed_at: narrow_time(f.indexed_at, &mut w.indexed_at),
            generation: f.generation,
            archive_len: narrow16(f.archive_len, &mut w.archive_len),
            attrib: narrow16(f.attrib, &mut w.attrib),
        };
        (e, w)
    }

    fn fields(&self, w: &Wide) -> Fields {
        Fields {
            name_off: widen16(self.name_off, w.name_off),
            archive_len: widen16(self.archive_len, w.archive_len),
            ext: self.ext,
            size: self.size,
            mtime: widen_time(self.mtime, w.mtime),
            ctime: widen_time(self.ctime, w.ctime),
            indexed_at: widen_time(self.indexed_at, w.indexed_at),
            attrib: widen16(self.attrib, w.attrib),
            flags: self.flags,
            generation: self.generation,
        }
    }

    /// The entry as `index.fsid` stores it, given its `Extra` if it has one.
    pub(super) fn to_wire(self, extra: Option<&Extra>) -> WireEntry {
        let f = self.fields(&extra.map(|x| x.wide).unwrap_or_default());
        let mut flags = f.flags & !F_EXTRA;
        if extra.is_some_and(Extra::on_wire) {
            flags |= F_EXTRA;
        }
        WireEntry {
            tail_off: self.tail_off(),
            tail_len: self.tail_len,
            parent: self.parent,
            name_off: f.name_off,
            archive_len: f.archive_len,
            ext: f.ext,
            size: f.size,
            mtime: f.mtime,
            ctime: f.ctime,
            indexed_at: f.indexed_at,
            attrib: f.attrib,
            flags,
            generation: f.generation,
        }
    }

    /// Unpacks a stored entry; a `Wide` that is not empty goes in its
    /// `Extra`, and the entry is then flagged `F_EXTRA`.
    pub(super) fn from_wire(w: &WireEntry) -> (Self, Wide) {
        let (mut e, wide) = Self::new(
            w.tail_off,
            w.tail_len,
            w.parent,
            Fields {
                name_off: w.name_off,
                archive_len: w.archive_len,
                ext: w.ext,
                size: w.size,
                mtime: w.mtime,
                ctime: w.ctime,
                indexed_at: w.indexed_at,
                attrib: w.attrib,
                flags: w.flags,
                generation: w.generation,
            },
        );
        if !wide.is_empty() {
            e.flags |= F_EXTRA;
        }
        (e, wide)
    }

    fn tail_off(&self) -> u64 {
        u64::from(self.tail_off) | u64::from(self.tail_hi) << 32
    }

    pub(super) fn tail_range(&self) -> std::ops::Range<usize> {
        let start = self.tail_off() as usize;
        start..start + self.tail_len as usize
    }

    pub(super) fn parent(&self) -> u32 {
        self.parent
    }

    pub(super) fn moved(mut self, tail_off: u64, parent: u32) -> Self {
        self.tail_off = tail_off as u32;
        self.tail_hi = (tail_off >> 32) as u8;
        self.parent = parent;
        self
    }

    fn dead(&self) -> bool {
        self.flags & F_DEAD != 0
    }
}

/// The v3 snapshot entry: a whole path per entry in a shared arena. Only
/// read, to upgrade old snapshots.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub(super) struct EntryV3 {
    pub(super) path_off: u64,
    pub(super) path_len: u32,
    pub(super) name_off: u32,
    pub(super) archive_len: u32,
    pub(super) ext: u32,
    pub(super) size: u64,
    pub(super) mtime: i64,
    pub(super) ctime: i64,
    pub(super) indexed_at: i64,
    pub(super) attrib: u32,
    pub(super) flags: u8,
    pub(super) generation: u32,
}

/// Fields that are rare, or that do not follow the crawler's path layout.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub(super) struct Extra {
    id: Option<i64>,
    tantivy_id: Option<String>,
    name: Option<String>,
    archive_path: Option<String>,
    /// The snapshot keeps these in the entry, at full width.
    #[serde(skip)]
    wide: Wide,
}

impl Extra {
    fn is_empty(&self) -> bool {
        self.wide.is_empty() && !self.on_wire()
    }

    /// Has fields the snapshot keeps in its side table.
    pub(super) fn on_wire(&self) -> bool {
        self.id.is_some()
            || self.tantivy_id.is_some()
            || self.name.is_some()
            || self.archive_path.is_some()
    }
}

pub(super) struct IndexState {
    tails: String,
    entries: Vec<Entry>,
    /// Entries flagged `F_DEAD`.
    dead: usize,
    /// Dead entries that survived the last compaction (ancestors of live
    /// ones); compaction cannot drop them, so they do not count towards the
    /// next one.
    pinned: usize,
    index: HashTable<u32>,
    hasher: DefaultHashBuilder,
    exts: Vec<String>,
    ext_ids: HashMap<String, u32>,
    extra: HashMap<u32, Extra>,
    pub(super) meta: HashMap<String, String>,
    pub(super) crawl_gen: i64,
    /// USN/inotify journal position recorded at last clean shutdown.
    /// Used for dirty-shutdown recovery: replay events from this position.
    pub(super) usn_checkpoint: u64,
    sorted: SortIndexes,
    names: NameFilters,
    /// Bumped whenever an entry changes.
    revision: u64,
}

// ---------------------------------------------------------------------------
// Path reconstruction
//
// Free functions over the two arrays, so the hash table's rehash callback can
// borrow them while the table itself is borrowed mutably.
// ---------------------------------------------------------------------------

thread_local! {
    static PATH_BUF: Cell<String> = const { Cell::new(String::new()) };
}

/// Runs `f` with an empty per-thread buffer, so scans that need full paths
/// do not allocate one per entry.
fn with_path_buf<T>(f: impl FnOnce(&mut String) -> T) -> T {
    PATH_BUF.with(|c| {
        let mut buf = c.take();
        buf.clear();
        let out = f(&mut buf);
        c.set(buf);
        out
    })
}

/// How much to reserve before adding `more` to a buffer that is full: an
/// eighth of it, at least 4096. Doubling left up to half of the two largest
/// buffers allocated and never used, which Windows counts as private bytes:
/// 203 MB held for 143 MB after a crawl of 1.4M entries, and after a restart
/// the first new file doubled the exactly sized records from the snapshot.
fn growth(len: usize, capacity: usize, more: usize) -> Option<usize> {
    (len + more > capacity).then(|| more.max(len / 8).max(4096))
}

fn tail_in<'a>(tails: &'a str, e: &Entry) -> &'a str {
    &tails[e.tail_range()]
}

/// Calls `f` with the entry numbers from `i` up to its root, leaf first.
fn with_chain<T>(entries: &[Entry], i: u32, f: impl FnOnce(&[u32]) -> T) -> T {
    let mut arr = [0u32; 64];
    let mut n = 0;
    let mut j = i;
    loop {
        if n == arr.len() {
            let mut v = arr.to_vec();
            loop {
                v.push(j);
                match entries[j as usize].parent {
                    NO_PARENT => return f(&v),
                    p => j = p,
                }
            }
        }
        arr[n] = j;
        n += 1;
        match entries[j as usize].parent {
            NO_PARENT => return f(&arr[..n]),
            p => j = p,
        }
    }
}

fn write_path(entries: &[Entry], tails: &str, i: u32, buf: &mut String) {
    with_chain(entries, i, |chain| {
        for &j in chain.iter().rev() {
            buf.push_str(tail_in(tails, &entries[j as usize]));
        }
    });
}

/// Compares without rebuilding: strips each tail off the end of `path`.
fn path_eq(entries: &[Entry], tails: &str, i: u32, path: &str) -> bool {
    let mut rest = path;
    let mut j = i;
    loop {
        let e = &entries[j as usize];
        let Some(head) = rest.strip_suffix(tail_in(tails, e)) else {
            return false;
        };
        rest = head;
        match e.parent {
            NO_PARENT => return rest.is_empty(),
            p => j = p,
        }
    }
}

/// [`path_eq`] with ASCII case ignored, as SQLite's `NOCASE` does. Bytes
/// outside ASCII compare exactly, so a match never ends inside a character.
fn path_eq_ignore_case(entries: &[Entry], tails: &str, i: u32, path: &str) -> bool {
    let mut rest = path.as_bytes();
    let mut j = i;
    loop {
        let e = &entries[j as usize];
        let tail = tail_in(tails, e).as_bytes();
        let Some(cut) = rest.len().checked_sub(tail.len()) else {
            return false;
        };
        if !rest[cut..].eq_ignore_ascii_case(tail) {
            return false;
        }
        rest = &rest[..cut];
        match e.parent {
            NO_PARENT => return rest.is_empty(),
            p => j = p,
        }
    }
}

fn hash_entry(entries: &[Entry], tails: &str, hasher: &DefaultHashBuilder, i: u32) -> u64 {
    with_path_buf(|buf| {
        write_path(entries, tails, i, buf);
        hasher.hash_one(buf.as_str())
    })
}

/// `crate::store::is_under(path, dir)`, plus whether the path is a direct
/// child, streamed root-first over the tails so most entries are rejected
/// within their first segment.
fn under(entries: &[Entry], tails: &str, i: u32, dir: &str) -> Option<bool> {
    let d = dir.as_bytes();
    // The prefix to match is `dir` followed by '/', or '\' as Windows
    // paths continue.
    let want = d.len() + 1;
    with_chain(entries, i, |chain| {
        let mut k = 0;
        let mut direct = true;
        for &j in chain.iter().rev() {
            let t = tail_in(tails, &entries[j as usize]).as_bytes();
            let mut s = 0;
            if k < want {
                let n = (want - k).min(t.len());
                for &b in &t[..n] {
                    let fits = match d.get(k) {
                        Some(&e) => b == e,
                        None => b == b'/' || b == b'\\',
                    };
                    if !fits {
                        return None;
                    }
                    k += 1;
                }
                s = n;
            }
            if k == want && t[s..].iter().any(|&b| b == b'/' || b == b'\\') {
                direct = false;
            }
        }
        (k == want).then_some(direct)
    })
}

/// Borrowed view of one entry; implements [`RecordView`] for matching.
#[derive(Clone, Copy)]
pub(super) struct EntryRef<'a> {
    st: &'a IndexState,
    e: &'a Entry,
    i: u32,
}

/// The last parent folder `parent_of` found, and its entry number.
pub(super) struct ParentHint {
    path: String,
    at: u32,
}

impl Default for ParentHint {
    fn default() -> Self {
        Self {
            path: String::new(),
            at: NO_PARENT,
        }
    }
}

impl IndexState {
    pub(super) fn empty() -> Self {
        Self {
            tails: String::new(),
            entries: Vec::new(),
            dead: 0,
            pinned: 0,
            index: HashTable::new(),
            hasher: DefaultHashBuilder::default(),
            exts: Vec::new(),
            ext_ids: HashMap::new(),
            extra: HashMap::new(),
            meta: HashMap::new(),
            crawl_gen: 0,
            usn_checkpoint: 0,
            sorted: SortIndexes::default(),
            names: NameFilters::default(),
            revision: 0,
        }
    }

    pub(super) fn from_records(records: Vec<FileRecord>) -> Self {
        let mut st = Self::empty();
        st.entries.reserve(records.len());
        for r in records {
            st.upsert(&r);
        }
        st
    }

    /// What the index holds on the heap, by part, for the log: the process
    /// total on Windows (private bytes) was about twice the expected size,
    /// and this says how much of it is the index.
    pub(super) fn heap_summary(&self) -> String {
        const MB: f64 = 1024.0 * 1024.0;
        let entries = self.entries.capacity() * std::mem::size_of::<Entry>();
        let names = self.tails.capacity();
        // hashbrown: a power-of-two bucket count at most 7/8 full, with one
        // control byte per bucket.
        let buckets = (self.index.capacity() * 8 / 7).next_power_of_two();
        let index = buckets * (std::mem::size_of::<u32>() + 1);
        let sorted = self.sorted.heap_bytes();
        let extra = self.extra.capacity() * (std::mem::size_of::<(u32, Extra)>() + 1);
        let filters = self.names.heap_bytes();
        let total = entries + names + index + sorted + extra + filters;
        format!(
            "{:.0} MB for {} entries (records {:.0}, names {:.0}, path index {:.0}, \
             sort orders {:.0}, extras {:.0}, name filters {:.0})",
            total as f64 / MB,
            self.len(),
            entries as f64 / MB,
            names as f64 / MB,
            index as f64 / MB,
            sorted as f64 / MB,
            extra as f64 / MB,
            filters as f64 / MB,
        )
    }

    /// Room for `entries` more entries with `tail_bytes` of tails, in one
    /// allocation per buffer: growing in steps while a crawl adds a whole
    /// volume briefly held each buffer's old and new copy, about 100 MB above
    /// the end state at 1.4M entries.
    ///
    /// On top of room already reserved and not yet used: crawls of roots on
    /// different disks run at once, and each reserves for its own volume
    /// while another is still filling its room.
    ///
    /// The index takes the entry list's room still unused, not its own: a
    /// hash table rounds its room up to a power of two, so adding its own
    /// spare room each time compounded the rounding (the path index took
    /// 160 MB for 4M entries crawled one disk after another, against 80 MB).
    pub(super) fn reserve(&mut self, entries: usize, tail_bytes: usize) {
        let spare = |cap: usize, len: usize| cap.saturating_sub(len);
        let unused = spare(self.entries.capacity(), self.entries.len());
        self.entries.reserve_exact(unused + entries);
        let more_tails = spare(self.tails.capacity(), self.tails.len()) + tail_bytes;
        self.tails.reserve_exact(more_tails);
        let more_index = unused + entries;
        let (list, tails, hasher) = (&self.entries, &self.tails, &self.hasher);
        self.index
            .reserve(more_index, |&j| hash_entry(list, tails, hasher, j));
    }

    #[cfg(test)]
    pub(super) fn extras(&self) -> usize {
        self.extra.len()
    }

    #[cfg(test)]
    pub(super) fn capacities(&self) -> (usize, usize, usize) {
        (
            self.entries.capacity(),
            self.tails.capacity(),
            self.index.capacity(),
        )
    }

    /// Live entries.
    pub(super) fn len(&self) -> usize {
        self.entries.len() - self.dead
    }

    fn hash(&self, path: &str) -> u64 {
        self.hasher.hash_one(path)
    }

    /// Includes dead entries.
    pub(super) fn find_any(&self, path: &str) -> Option<u32> {
        self.find_hashed(self.hash(path), path)
    }

    /// `find_any` with the path's hash already worked out.
    fn find_hashed(&self, h: u64, path: &str) -> Option<u32> {
        self.index
            .find(h, |&i| path_eq(&self.entries, &self.tails, i, path))
            .copied()
    }

    pub(super) fn find(&self, path: &str) -> Option<u32> {
        self.find_any(path)
            .filter(|&i| !self.entries[i as usize].dead())
    }

    pub(super) fn view(&self, i: u32) -> EntryRef<'_> {
        EntryRef {
            st: self,
            e: &self.entries[i as usize],
            i,
        }
    }

    pub(super) fn iter(&self) -> impl Iterator<Item = EntryRef<'_>> + '_ {
        self.iter_range(0..self.entries.len())
    }

    /// Live entries among entry numbers `range`, in order.
    pub(super) fn iter_range(
        &self,
        range: std::ops::Range<usize>,
    ) -> impl Iterator<Item = EntryRef<'_>> + '_ {
        let start = range.start;
        self.entries[range]
            .iter()
            .enumerate()
            .filter(|(_, e)| !e.dead())
            .map(move |(i, e)| EntryRef {
                st: self,
                e,
                i: (start + i) as u32,
            })
    }

    fn touched(&mut self, i: u32) {
        self.revision += 1;
        self.sorted.touch(i);
    }

    pub(super) fn revision(&self) -> u64 {
        self.revision
    }

    pub(super) fn is_live(&self, i: u32) -> bool {
        !self.entries[i as usize].dead()
    }

    pub(super) fn sorted_order(&self, key: SortKey) -> std::sync::Arc<Vec<u32>> {
        self.sorted.order(self, key)
    }

    pub(super) fn slots(&self) -> usize {
        self.entries.len()
    }

    pub(super) fn filter_blocks(&self) -> usize {
        self.entries.len().div_ceil(FILTER_BLOCK)
    }

    /// Filter block `b`'s filter, built now if it has none.
    pub(super) fn name_filter(&self, b: usize) -> Option<&Bloom> {
        let start = b * FILTER_BLOCK;
        let end = (start + FILTER_BLOCK).min(self.entries.len());
        self.names.get(b, || {
            name_filter::build(self.iter_range(start..end).map(|e| e.name_str()))
        })
    }

    /// Whether filter block `b` may hold a live name meeting `need`.
    pub(super) fn block_may_match(&self, b: usize, need: &Need) -> bool {
        self.name_filter(b).is_none_or(|f| need.allows(f))
    }

    /// The number entries with extension `ext` have, if any has it.
    pub(super) fn ext_id(&self, ext: &str) -> Option<u32> {
        self.ext_ids.get(ext).copied()
    }

    fn intern_ext(&mut self, ext: Option<&str>) -> u32 {
        let Some(ext) = ext else { return 0 };
        if let Some(&id) = self.ext_ids.get(ext) {
            return id;
        }
        self.exts.push(ext.to_owned());
        let id = self.exts.len() as u32;
        self.ext_ids.insert(ext.to_owned(), id);
        id
    }

    /// The entry a new `path` should extend, and where its tail starts. The
    /// parent directory if it is indexed; for `outer.zip!/top`, the archive.
    fn parent_of(&self, path: &str, hint: &mut ParentHint) -> (u32, usize) {
        let cut = match path.rfind(['/', '\\']) {
            None | Some(0) => return (NO_PARENT, 0),
            Some(c) => c,
        };
        let head = &path[..cut];
        if hint.at != NO_PARENT && hint.path == head {
            return (hint.at, cut);
        }
        if let Some(p) = self.find_any(head) {
            hint.path.clear();
            hint.path.push_str(head);
            hint.at = p;
            return (p, cut);
        }
        if let Some(archive) = head.strip_suffix('!') {
            if let Some(p) = self.find_any(archive) {
                return (p, archive.len());
            }
        }
        (NO_PARENT, 0)
    }

    /// Packs `r` around a tail that is `r.path[cut..]`, already stored at
    /// `tail_off`; anything that is not a slice of the path goes to the
    /// returned `Extra`.
    fn pack(&mut self, r: &FileRecord, tail_off: u64, cut: usize, parent: u32) -> (Entry, Extra) {
        let path = r.path.as_str();
        let tail_len = path.len() - cut;
        let mut extra = Extra {
            id: r.id,
            tantivy_id: r.tantivy_id.clone(),
            ..Extra::default()
        };

        let name_off = match path.strip_suffix(r.name.as_str()) {
            _ if r.name.is_empty() => tail_len as u32,
            Some(head) if head.len() >= cut => (head.len() - cut) as u32,
            _ => {
                extra.name = Some(r.name.clone());
                0
            }
        };
        let archive_len = match r.archive_path.as_deref() {
            None => 0,
            Some(ap)
                if !ap.is_empty()
                    && path.len() > ap.len() + 1
                    && path.starts_with(ap)
                    && path[ap.len()..].starts_with("!/") =>
            {
                ap.len() as u32
            }
            Some(ap) => {
                extra.archive_path = Some(ap.to_owned());
                0
            }
        };

        let mut flags = 0;
        if r.is_dir {
            flags |= F_DIR;
        }
        if r.is_hidden {
            flags |= F_HIDDEN;
        }
        if r.is_symlink {
            flags |= F_SYMLINK;
        }
        if r.content_indexed {
            flags |= F_CONTENT;
        }

        let fields = Fields {
            name_off,
            archive_len,
            ext: self.intern_ext(r.extension.as_deref()),
            size: r.size_bytes,
            mtime: r.mtime,
            ctime: r.ctime,
            indexed_at: r.indexed_at,
            attrib: r.attrib_bitmask,
            flags,
            generation: 0,
        };
        let (mut entry, wide) = Entry::new(tail_off, tail_len as u32, parent, fields);
        extra.wide = wide;
        if !extra.is_empty() {
            entry.flags |= F_EXTRA;
        }
        (entry, extra)
    }

    fn set_extra(&mut self, i: u32, extra: Extra) {
        if extra.is_empty() {
            self.extra.remove(&i);
        } else {
            self.extra.insert(i, extra);
        }
    }

    /// Inserts or replaces `r`, keeping the entry's crawl generation on
    /// replace (watcher updates do not un-tag a crawled entry). Returns the
    /// entry number.
    pub(super) fn upsert(&mut self, r: &FileRecord) -> u32 {
        self.upsert_with(r, &mut ParentHint::default())
    }

    /// `upsert`, for one of many records in a row: `hint` remembers the last
    /// parent found, which the files of one folder share, as a crawl sends
    /// them. Only good while no entry is renumbered (`compact`).
    pub(super) fn upsert_with(&mut self, r: &FileRecord, hint: &mut ParentHint) -> u32 {
        let h = self.hash(&r.path);
        if let Some(i) = self.find_hashed(h, &r.path) {
            let old = self.entries[i as usize];
            let cut = r.path.len() - old.tail_len as usize;
            // A filter built while the entry was dead left its name out.
            if old.dead() || self.view(i).name_str() != r.name {
                self.names.changed(i);
            }
            let (mut entry, extra) = self.pack(r, old.tail_range().start as u64, cut, old.parent);
            if old.dead() {
                self.dead -= 1;
                self.pinned = self.pinned.min(self.dead);
            } else {
                entry.generation = old.generation;
            }
            self.entries[i as usize] = entry;
            self.set_extra(i, extra);
            self.touched(i);
            return i;
        }
        let (parent, cut) = self.parent_of(&r.path, hint);
        let tail_off = self.tails.len() as u64;
        let tail = &r.path[cut..];
        if let Some(n) = growth(self.tails.len(), self.tails.capacity(), tail.len()) {
            self.tails.reserve_exact(n);
        }
        self.tails.push_str(tail);
        let (entry, extra) = self.pack(r, tail_off, cut, parent);
        let i = self.entries.len() as u32;
        if let Some(n) = growth(self.entries.len(), self.entries.capacity(), 1) {
            self.entries.reserve_exact(n);
        }
        self.entries.push(entry);
        self.set_extra(i, extra);
        self.names.changed(i);
        self.touched(i);
        let (entries, tails, hasher) = (&self.entries, &self.tails, &self.hasher);
        self.index
            .insert_unique(h, i, |&j| hash_entry(entries, tails, hasher, j));
        i
    }

    pub(super) fn set_generation(&mut self, i: u32, generation: u32) {
        self.entries[i as usize].generation = generation;
    }

    pub(super) fn remove(&mut self, path: &str) -> bool {
        let Some(i) = self.find(path) else {
            return false;
        };
        self.remove_at(i);
        self.maybe_compact();
        true
    }

    /// Marks entry `i` dead. Entry numbers stay valid until `maybe_compact`.
    pub(super) fn remove_at(&mut self, i: u32) {
        let e = &mut self.entries[i as usize];
        if e.dead() {
            return;
        }
        e.flags = F_DEAD;
        e.generation = 0;
        self.extra.remove(&i);
        self.dead += 1;
        self.touched(i);
    }

    pub(super) fn maybe_compact(&mut self) {
        let unpinned = self.dead.saturating_sub(self.pinned);
        if unpinned > COMPACT_MIN_DEAD && unpinned * COMPACT_DEAD_DIVISOR > self.entries.len() {
            self.compact();
        }
    }

    /// For each entry, its number after dropping dead entries that no live
    /// entry extends, or `NO_PARENT` if it is dropped. Parents stay below
    /// children because the order is kept.
    fn renumbering(&self) -> Vec<u32> {
        let n = self.entries.len();
        let mut keep = vec![false; n];
        for i in (0..n).rev() {
            let e = &self.entries[i];
            if !e.dead() {
                keep[i] = true;
            }
            if keep[i] && e.parent != NO_PARENT {
                keep[e.parent as usize] = true;
            }
        }
        let mut next = 0u32;
        keep.iter()
            .map(|&k| {
                if k {
                    next += 1;
                    next - 1
                } else {
                    NO_PARENT
                }
            })
            .collect()
    }

    fn remapped_parent(map: &[u32], parent: u32) -> u32 {
        match parent {
            NO_PARENT => NO_PARENT,
            p => map[p as usize],
        }
    }

    /// Drops dead entries that nothing extends, and their tails.
    pub(super) fn compact(&mut self) {
        let map = self.renumbering();
        let kept = map.iter().filter(|&&m| m != NO_PARENT).count();
        let mut tails = String::with_capacity(
            self.entries
                .iter()
                .zip(&map)
                .filter(|(_, &m)| m != NO_PARENT)
                .map(|(e, _)| e.tail_len as usize)
                .sum(),
        );
        let mut entries = Vec::with_capacity(kept);
        for (e, &m) in self.entries.iter().zip(&map) {
            if m == NO_PARENT {
                continue;
            }
            let off = tails.len() as u64;
            tails.push_str(tail_in(&self.tails, e));
            entries.push(e.moved(off, Self::remapped_parent(&map, e.parent)));
        }
        self.index.retain(|i| match map[*i as usize] {
            NO_PARENT => false,
            m => {
                *i = m;
                true
            }
        });
        self.extra = std::mem::take(&mut self.extra)
            .into_iter()
            .filter_map(|(k, x)| match map[k as usize] {
                NO_PARENT => None,
                m => Some((m, x)),
            })
            .collect();
        self.tails = tails;
        self.entries = entries;
        self.dead = self.entries.iter().filter(|e| e.dead()).count();
        self.pinned = self.dead;
        self.sorted.clear();
        self.names = NameFilters::new(self.entries.len());
    }

    pub(super) fn to_snapshot(&self) -> SnapshotRef<'_> {
        let map = (self.dead > 0).then(|| self.renumbering());
        let renumber = |k: u32| match &map {
            None => Some(k),
            Some(m) => Some(m[k as usize]).filter(|&m| m != NO_PARENT),
        };
        let mut extra: Vec<(u32, &Extra)> = self
            .extra
            .iter()
            .filter(|(_, v)| v.on_wire())
            .filter_map(|(&k, v)| Some((renumber(k)?, v)))
            .collect();
        extra.sort_unstable_by_key(|(k, _)| *k);
        let mut meta: Vec<(&String, &String)> = self.meta.iter().collect();
        meta.sort_unstable();
        SnapshotRef {
            arena: &self.tails,
            entries: &self.entries,
            extras: &self.extra,
            renumber: map,
            exts: &self.exts,
            extra,
            meta,
            crawl_gen: self.crawl_gen,
        }
    }

    /// `wides` are the values [`Entry::from_wire`] could not fit, by entry.
    pub(super) fn from_snapshot(
        s: Snapshot<Entry>,
        wides: Vec<(u32, Wide)>,
        usn_checkpoint: u64,
    ) -> Result<Self, String> {
        if s.extra.iter().any(|(k, _)| *k as usize >= s.entries.len()) {
            return Err("side-table key out of bounds".into());
        }
        let mut extra: HashMap<u32, Extra> = s.extra.into_iter().collect();
        for (i, w) in wides {
            extra.entry(i).or_default().wide = w;
        }
        let none = Wide::default();
        for (i, e) in s.entries.iter().enumerate() {
            let f = e.fields(extra.get(&(i as u32)).map_or(&none, |x| &x.wide));
            let r = e.tail_range();
            let ok = r.end <= s.arena.len()
                && s.arena.is_char_boundary(r.start)
                && s.arena.is_char_boundary(r.end)
                && f.name_off <= e.tail_len
                && s.arena.is_char_boundary(r.start + f.name_off as usize)
                && (e.parent == NO_PARENT || (e.parent as usize) < i)
                && e.ext as usize <= s.exts.len();
            if !ok {
                return Err("entry out of bounds".into());
            }
        }
        let mut st = Self::empty();
        st.tails = s.arena;
        st.entries = s.entries;
        st.dead = st.entries.iter().filter(|e| e.dead()).count();
        st.pinned = st.dead;
        st.ext_ids = s
            .exts
            .iter()
            .enumerate()
            .map(|(i, x)| (x.clone(), i as u32 + 1))
            .collect();
        st.exts = s.exts;
        st.extra = extra;
        st.meta = s.meta.into_iter().collect();
        st.crawl_gen = s.crawl_gen;
        st.usn_checkpoint = usn_checkpoint;
        st.index = Self::build_index(&st.entries, &st.tails, &st.hasher)?;
        st.names = NameFilters::new(st.entries.len());
        Ok(st)
    }

    /// The path index over loaded entries. Building and hashing every path
    /// is a third of a load (~100 ms of 270 at 2M entries), and independent
    /// per entry, so the hashes are computed in parallel and only the
    /// inserts, which share the table, run in order.
    fn build_index(
        entries: &[Entry],
        tails: &str,
        hasher: &DefaultHashBuilder,
    ) -> Result<HashTable<u32>, String> {
        use rayon::prelude::*;
        let hashes: Vec<u64> = (0..entries.len() as u32)
            .into_par_iter()
            .map(|i| hash_entry(entries, tails, hasher, i))
            .collect();
        let mut index = HashTable::with_capacity(entries.len());
        for (i, &h) in hashes.iter().enumerate() {
            let i = i as u32;
            let same = |&j: &u32| {
                hashes[j as usize] == h
                    && with_path_buf(|buf| {
                        write_path(entries, tails, i, buf);
                        path_eq(entries, tails, j, buf)
                    })
            };
            if index.find(h, same).is_some() {
                return Err("duplicate path".into());
            }
            index.insert_unique(h, i, |&j| hashes[j as usize]);
        }
        Ok(index)
    }

    /// Upgrades a v3 snapshot (one whole path per entry). Shorter paths go
    /// first so parents exist before the entries that extend them.
    pub(super) fn from_v3(s: Snapshot<EntryV3>, usn_checkpoint: u64) -> Result<Self, String> {
        for e in &s.entries {
            let start = e.path_off as usize;
            let end = start + e.path_len as usize;
            let ok = end <= s.arena.len()
                && s.arena.is_char_boundary(start)
                && s.arena.is_char_boundary(end)
                && e.name_off <= e.path_len
                && s.arena.is_char_boundary(start + e.name_off as usize)
                && e.archive_len <= e.path_len
                && s.arena.is_char_boundary(start + e.archive_len as usize)
                && e.ext as usize <= s.exts.len();
            if !ok {
                return Err("entry out of bounds".into());
            }
        }
        let mut extra: HashMap<u32, Extra> = s.extra.into_iter().collect();
        let mut order: Vec<u32> = (0..s.entries.len() as u32).collect();
        order.sort_by_key(|&i| s.entries[i as usize].path_len);
        let mut st = Self::empty();
        st.entries.reserve(s.entries.len());
        for i in order {
            let e = &s.entries[i as usize];
            let x = if e.flags & F_EXTRA != 0 {
                extra.remove(&i)
            } else {
                None
            };
            let x = x.unwrap_or_default();
            let start = e.path_off as usize;
            let path = &s.arena[start..start + e.path_len as usize];
            let r = FileRecord {
                id: x.id,
                path: path.to_owned(),
                name: x
                    .name
                    .unwrap_or_else(|| path[e.name_off as usize..].to_owned()),
                extension: match e.ext {
                    0 => None,
                    id => Some(s.exts[id as usize - 1].clone()),
                },
                size_bytes: e.size,
                mtime: e.mtime,
                ctime: e.ctime,
                is_dir: e.flags & F_DIR != 0,
                is_hidden: e.flags & F_HIDDEN != 0,
                is_symlink: e.flags & F_SYMLINK != 0,
                attrib_bitmask: e.attrib,
                content_indexed: e.flags & F_CONTENT != 0,
                tantivy_id: x.tantivy_id,
                indexed_at: e.indexed_at,
                archive_path: match e.archive_len {
                    0 => x.archive_path,
                    n => Some(path[..n as usize].to_owned()),
                },
            };
            if st.find(&r.path).is_some() {
                return Err("duplicate path".into());
            }
            let j = st.upsert(&r);
            st.set_generation(j, e.generation);
        }
        st.meta = s.meta.into_iter().collect();
        st.crawl_gen = s.crawl_gen;
        st.usn_checkpoint = usn_checkpoint;
        Ok(st)
    }
}

// ---------------------------------------------------------------------------
// Borrowed view
// ---------------------------------------------------------------------------

impl<'a> EntryRef<'a> {
    fn extra(&self) -> Option<&'a Extra> {
        if self.e.flags & F_EXTRA == 0 {
            return None;
        }
        self.st.extra.get(&self.i)
    }

    pub(super) fn index(&self) -> u32 {
        self.i
    }

    pub(super) fn tail(&self) -> &'a str {
        tail_in(&self.st.tails, self.e)
    }

    pub(super) fn parent_index(&self) -> u32 {
        self.e.parent
    }

    /// The entry this one extends has the path `dir`, ignoring ASCII case;
    /// there must be one.
    pub(super) fn parent_path_eq_ignore_case(&self, dir: &str) -> bool {
        path_eq_ignore_case(&self.st.entries, &self.st.tails, self.e.parent, dir)
    }

    /// Writes the path of the entry this one extends; there must be one.
    pub(super) fn write_parent_path(&self, buf: &mut String) {
        write_path(&self.st.entries, &self.st.tails, self.e.parent, buf);
    }

    pub(super) fn write_path(&self, buf: &mut String) {
        write_path(&self.st.entries, &self.st.tails, self.i, buf);
    }

    pub(super) fn path_string(&self) -> String {
        let mut s = String::new();
        self.write_path(&mut s);
        s
    }

    pub(super) fn path_is(&self, path: &str) -> bool {
        path_eq(&self.st.entries, &self.st.tails, self.i, path)
    }

    /// `None` if the path is not under `dir`; otherwise whether it is a
    /// direct child.
    pub(super) fn under(&self, dir: &str) -> Option<bool> {
        under(&self.st.entries, &self.st.tails, self.i, dir)
    }

    pub(super) fn name_str(&self) -> &'a str {
        if let Some(n) = self.extra().and_then(|x| x.name.as_deref()) {
            return n;
        }
        let off = match self.e.name_off {
            WIDE16 => self.fields().name_off,
            n => u32::from(n),
        };
        self.tail().get(off as usize..).unwrap_or_default()
    }

    /// The entry's fields at full width.
    fn fields(&self) -> Fields {
        match self.extra() {
            Some(x) => self.e.fields(&x.wide),
            None => self.e.fields(&Wide::default()),
        }
    }

    pub(super) fn ext_id(&self) -> Option<u32> {
        (self.e.ext != 0).then_some(self.e.ext)
    }

    pub(super) fn ext_str(&self) -> Option<&'a str> {
        match self.e.ext {
            0 => None,
            id => Some(self.st.exts[id as usize - 1].as_str()),
        }
    }

    pub(super) fn is_hidden(&self) -> bool {
        self.e.flags & F_HIDDEN != 0
    }

    pub(super) fn is_archive(&self) -> bool {
        self.e.archive_len > 0 || self.extra().is_some_and(|x| x.archive_path.is_some())
    }

    pub(super) fn generation(&self) -> u32 {
        self.e.generation
    }

    pub(super) fn to_record(self) -> FileRecord {
        let extra = self.extra();
        let f = self.fields();
        let path = self.path_string();
        let archive_path = match f.archive_len {
            0 => extra.and_then(|x| x.archive_path.clone()),
            n => path.get(..n as usize).map(str::to_owned),
        };
        FileRecord {
            id: extra.and_then(|x| x.id),
            name: self.name_str().to_owned(),
            path,
            extension: self.ext_str().map(str::to_owned),
            size_bytes: f.size,
            mtime: f.mtime,
            ctime: f.ctime,
            is_dir: f.flags & F_DIR != 0,
            is_hidden: f.flags & F_HIDDEN != 0,
            is_symlink: f.flags & F_SYMLINK != 0,
            attrib_bitmask: f.attrib,
            content_indexed: f.flags & F_CONTENT != 0,
            tantivy_id: extra.and_then(|x| x.tantivy_id.clone()),
            indexed_at: f.indexed_at,
            archive_path,
        }
    }
}

impl RecordView for EntryRef<'_> {
    fn with_path<T>(&self, f: impl FnOnce(&str) -> T) -> T {
        with_path_buf(|buf| {
            self.write_path(buf);
            f(buf)
        })
    }
    fn path_is_under(&self, dir: &str) -> bool {
        self.under(dir).is_some()
    }
    fn path_depth(&self) -> usize {
        let mut n = 0;
        let mut j = self.i;
        loop {
            let e = &self.st.entries[j as usize];
            n += tail_in(&self.st.tails, e)
                .bytes()
                .filter(|&b| b == b'/' || b == b'\\')
                .count();
            match e.parent {
                NO_PARENT => return n,
                p => j = p,
            }
        }
    }
    fn name(&self) -> &str {
        self.name_str()
    }
    fn extension(&self) -> Option<&str> {
        self.ext_str()
    }
    fn size_bytes(&self) -> u64 {
        self.e.size
    }
    fn mtime(&self) -> i64 {
        match self.e.mtime {
            WIDE32 => self.fields().mtime,
            t => i64::from(t),
        }
    }
    fn ctime(&self) -> i64 {
        match self.e.ctime {
            WIDE32 => self.fields().ctime,
            t => i64::from(t),
        }
    }
    fn is_dir(&self) -> bool {
        self.e.flags & F_DIR != 0
    }
    fn attrib_bitmask(&self) -> u32 {
        match self.e.attrib {
            WIDE16 => self.fields().attrib,
            a => u32::from(a),
        }
    }
    fn is_archive_entry(&self) -> bool {
        self.is_archive()
    }
    fn with_archive_path<T>(&self, f: impl FnOnce(Option<&str>) -> T) -> T {
        match self.fields().archive_len {
            0 => f(self.extra().and_then(|x| x.archive_path.as_deref())),
            n => self.with_path(|p| f(p.get(..n as usize))),
        }
    }
}
