use std::cell::Cell;
use std::collections::HashMap;
use std::hash::BuildHasher;

use hashbrown::{DefaultHashBuilder, HashTable};
use serde::{Deserialize, Serialize};

use super::name_filter::{self, Bloom, FILTER_BLOCK, NameFilters, Need};
use super::snapshot::{Snapshot, SnapshotRef};
use super::sort::SortIndexes;
use super::sparse::Sparse;
use super::tails::{self, Tails};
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

/// One entry in memory: 28 bytes. The fields `index.fsid` keeps at full
/// width ([`WireEntry`]) are narrowed to what nearly every file needs, and a
/// value that does not fit (`WIDE16`/`WIDE32`) is kept in the entry's
/// [`Extra`] instead. At 72 bytes, entries were 280 of the 406 MB an index of
/// 4.07M entries held; at 48, 316 of the 588 MB of 6.58M.
///
/// Kept beside the entries, for those that need it: a creation date that is
/// not the modification date (`IndexState::created`), and the length of a
/// tail too long for `tail_len` (`Tails`).
///
/// Not kept: where the name starts in the tail, which is nearly always right
/// after its last separator (`name_start`), else in the `Extra`; and when the
/// entry was indexed, which nothing reads.
#[derive(Debug, Clone, Copy)]
pub(super) struct Entry {
    tail_off: u32,
    /// Entry whose path this one extends; `NO_PARENT` means the tail is the
    /// whole path. Always lower than the entry's own number, so walks end.
    parent: u32,
    /// Bytes, up to 4 GiB.
    size: u32,
    /// Unix seconds, 1970 to 2106.
    mtime: u32,
    tail_len: u16,
    /// The crawl that last saw this entry, counted from
    /// `IndexState::first_gen`; 0 = never tagged by a crawl, or by one so
    /// long ago that any crawl still running is later.
    generation: u16,
    /// Bits 32-39 of the tail's offset.
    tail_hi: u8,
    flags: u8,
    /// Length of the archive-path prefix of the full path; 0 = not an
    /// archive entry.
    archive_len: u16,
    attrib: u16,
    /// 1-based index into `exts`; 0 = no extension.
    ext: u16,
}

const _: () = assert!(std::mem::size_of::<Entry>() == 28);

/// Where the name starts in a tail extending `parent`, unless the entry's
/// `Extra` says otherwise: after the separator a child's tail starts with
/// (`/name`, `!/name` for an archive's top-level member), or after the last
/// one of a whole path.
fn name_start(tail: &str, parent: u32) -> u32 {
    if parent != NO_PARENT {
        return if tail.starts_with('!') { 2 } else { 1 };
    }
    tail.rfind(['/', '\\']).map_or(0, |i| i as u32 + 1)
}

/// An entry as `index.fsid` (v4 and v5) stores it.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub(super) struct WireEntry {
    pub(super) tail_off: u64,
    pub(super) tail_len: u32,
    pub(super) parent: u32,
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

/// The values of an entry too wide for its narrow fields, and a name that
/// does not start where `name_start` says.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(super) struct Wide {
    name_off: Option<u32>,
    archive_len: Option<u32>,
    mtime: Option<i64>,
    ctime: Option<i64>,
    attrib: Option<u32>,
    size: Option<u64>,
    ext: Option<u32>,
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

fn narrow_size(v: u64, wide: &mut Option<u64>) -> u32 {
    match u32::try_from(v) {
        Ok(n) if n != WIDE32 => n,
        _ => {
            *wide = Some(v);
            WIDE32
        }
    }
}

fn widen_size(v: u32, wide: Option<u64>) -> u64 {
    match v {
        WIDE32 => wide.unwrap_or_default(),
        n => u64::from(n),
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

/// What [`Entry::from_wire`] could not fit in the entries of a file.
#[derive(Default)]
pub(super) struct Beside {
    wides: Vec<(u32, Wide)>,
    created: Sparse,
    /// Where each tail too long for `Entry::tail_len` starts, and its length.
    long: Vec<(u64, u32)>,
}

impl Beside {
    /// Takes entry `i`, read as `w`, and keeps the rest.
    pub(super) fn keep(&mut self, i: u32, w: &WireEntry, p: Packed) -> Entry {
        if !p.wide.is_empty() {
            self.wides.push((i, p.wide));
        }
        if p.created.is_some() {
            self.created.set(i, p.created);
        }
        if p.entry.tail_len == tails::LONG {
            self.long.push((w.tail_off, w.tail_len));
        }
        p.entry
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
    attrib: u32,
    flags: u8,
}

/// An entry just packed, and what doesn't fit in it.
pub(super) struct Packed {
    pub(super) entry: Entry,
    /// Kept in its `Extra` unless empty.
    pub(super) wide: Wide,
    /// For `IndexState::created`.
    pub(super) created: Option<u32>,
}

impl Entry {
    /// Packs `f` around `tail`, stored at `tail_off`.
    fn pack(tail_off: u64, tail: &str, parent: u32, f: Fields) -> Packed {
        let mut w = Wide::default();
        if f.name_off != name_start(tail, parent) {
            w.name_off = Some(f.name_off);
        }
        let ext = match u16::try_from(f.ext) {
            Ok(n) if n != WIDE16 => n,
            _ => {
                w.ext = Some(f.ext);
                WIDE16
            }
        };
        let entry = Self {
            tail_off: tail_off as u32,
            tail_len: tails::narrow(tail.len()),
            parent,
            size: narrow_size(f.size, &mut w.size),
            mtime: narrow_time(f.mtime, &mut w.mtime),
            generation: 0,
            tail_hi: (tail_off >> 32) as u8,
            flags: f.flags,
            archive_len: narrow16(f.archive_len, &mut w.archive_len),
            attrib: narrow16(f.attrib, &mut w.attrib),
            ext,
        };
        let created = (f.ctime != f.mtime).then(|| narrow_time(f.ctime, &mut w.ctime));
        Packed {
            entry,
            wide: w,
            created,
        }
    }

    /// At full width, given the entry's own `tail` and its creation date if
    /// that is kept apart.
    fn fields(&self, w: &Wide, tail: &str, created: Option<u32>) -> Fields {
        let mtime = widen_time(self.mtime, w.mtime);
        Fields {
            name_off: w.name_off.unwrap_or_else(|| name_start(tail, self.parent)),
            archive_len: widen16(self.archive_len, w.archive_len),
            ext: widen16(self.ext, w.ext),
            size: widen_size(self.size, w.size),
            mtime,
            ctime: created.map_or(mtime, |c| widen_time(c, w.ctime)),
            attrib: widen16(self.attrib, w.attrib),
            flags: self.flags,
        }
    }

    /// The entry as `index.fsid` stores it, but for its generation, given its
    /// own `tail`, its `Extra` if it has one, and its creation date if that is
    /// kept apart.
    fn to_wire(self, extra: Option<&Extra>, tail: &str, created: Option<u32>) -> WireEntry {
        let f = self.fields(&extra.map(|x| x.wide).unwrap_or_default(), tail, created);
        let mut flags = f.flags & !F_EXTRA;
        if extra.is_some_and(Extra::on_wire) {
            flags |= F_EXTRA;
        }
        WireEntry {
            tail_off: self.tail_off(),
            tail_len: tail.len() as u32,
            parent: self.parent,
            name_off: f.name_off,
            archive_len: f.archive_len,
            ext: f.ext,
            size: f.size,
            mtime: f.mtime,
            ctime: f.ctime,
            indexed_at: 0,
            attrib: f.attrib,
            flags,
            generation: 0,
        }
    }

    /// Unpacks a stored entry, its tail in `arena`; a `Wide` that is not
    /// empty goes in its `Extra`, and the entry is then flagged `F_EXTRA`.
    /// None when its tail is not in `arena`.
    pub(super) fn from_wire(w: &WireEntry, arena: &str) -> Option<Packed> {
        let start = usize::try_from(w.tail_off).ok()?;
        let tail = arena.get(start..start.checked_add(w.tail_len as usize)?)?;
        let mut p = Self::pack(
            w.tail_off,
            tail,
            w.parent,
            Fields {
                name_off: w.name_off,
                archive_len: w.archive_len,
                ext: w.ext,
                size: w.size,
                mtime: w.mtime,
                ctime: w.ctime,
                attrib: w.attrib,
                flags: w.flags,
            },
        );
        if !p.wide.is_empty() {
            p.entry.flags |= F_EXTRA;
        }
        p.entry.generation = u16::try_from(w.generation).unwrap_or(u16::MAX);
        Some(p)
    }

    pub(super) fn tail_off(&self) -> u64 {
        u64::from(self.tail_off) | u64::from(self.tail_hi) << 32
    }

    /// `Tails::len_of` knows the whole length.
    pub(super) fn tail_len(&self) -> u16 {
        self.tail_len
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

    pub(super) fn dead(&self) -> bool {
        self.flags & F_DEAD != 0
    }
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

/// A part of the memory store, in bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MemoryPart {
    pub name: &'static str,
    pub used: usize,
    pub held: usize,
}

pub(super) struct IndexState {
    tails: Tails,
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
    /// The creation dates that are not the modification date, as `Entry`
    /// would keep them: a tenth of a Mac's files, more on Windows.
    created: Sparse,
    pub(super) meta: HashMap<String, String>,
    pub(super) crawl_gen: i64,
    /// The crawl that the entries' generations count from.
    first_gen: i64,
    /// USN/inotify journal position recorded at last clean shutdown.
    /// Used for dirty-shutdown recovery: replay events from this position.
    pub(super) usn_checkpoint: u64,
    sorted: SortIndexes,
    names: NameFilters,
    /// Bumped whenever an entry changes.
    revision: u64,
    /// The first child of each entry that has any: an entry whose `parent`
    /// it is. A tenth of the entries have one. With `next_sibling`, a folder's entries are found by
    /// following links instead of reading every entry, which took seconds a
    /// pass with the index paged out under memory pressure.
    first_child: Sparse,
    /// The next entry with the same parent, or `NO_PARENT`.
    next_sibling: Vec<u32>,
    /// Entries with no parent, by the path of the folder they are in: the
    /// top of each tree, and entries added before their folder, which keep
    /// their whole path (72,000 of 3.7 million after crawls of a whole disk,
    /// whose walkers write in parallel). Ordered, so those anywhere under a
    /// folder are one range.
    orphans: std::collections::BTreeMap<String, Vec<u32>>,
}

/// A copy of the parts of an [`IndexState`] that are saved, as they were at
/// one moment.
pub(super) struct Saved {
    tails: Tails,
    entries: Vec<Entry>,
    any_dead: bool,
    exts: Vec<String>,
    extra: HashMap<u32, Extra>,
    created: Sparse,
    meta: HashMap<String, String>,
    crawl_gen: i64,
    first_gen: i64,
}

impl Saved {
    pub(super) fn to_snapshot(&self) -> SnapshotRef<'_> {
        let (map, order) = saving_order(&self.entries, self.any_dead);
        let renumber = |k: u32| Some(map[k as usize]).filter(|&m| m != NO_PARENT);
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
            created: &self.created,
            first_gen: self.first_gen,
            renumber: map,
            order,
            exts: &self.exts,
            extra,
            meta,
            crawl_gen: self.crawl_gen,
        }
    }
}

impl SnapshotRef<'_> {
    /// Entry `i` as the file stores it, its tail at `off` there and its
    /// parent's number `parent`. None if its tail is out of bounds.
    pub(super) fn wire(&self, i: u32, off: u64, parent: u32) -> Option<WireEntry> {
        let e = &self.entries[i as usize];
        let tail = self.arena.get(e)?;
        let mut w = e
            .moved(off, parent)
            .to_wire(self.extras.get(&i), tail, self.created.get(i));
        if e.generation != 0 {
            let whole = self.first_gen + i64::from(e.generation);
            w.generation = u32::try_from(whole).unwrap_or(u32::MAX);
        }
        Some(w)
    }
}

/// Each entry's number in the file (`NO_PARENT` if `renumbering` drops it),
/// and the entries in that order: folder by folder, so a folder's list and
/// its subtree are each one run. A version 6 reader decompresses a block for
/// every run it touches; numbered as they were made, one folder's entries
/// spread over a third of the blocks. Parents still come before children.
fn saving_order(entries: &[Entry], any_dead: bool) -> (Vec<u32>, Vec<u32>) {
    let n = entries.len();
    let kept = match any_dead {
        true => renumbering(entries),
        false => (0..n as u32).collect(),
    };
    // Each folder's kept children, in entry order.
    let (mut first, mut next) = (vec![NO_PARENT; n + 1], vec![NO_PARENT; n]);
    for i in (0..n).rev() {
        if kept[i] == NO_PARENT {
            continue;
        }
        let up = match entries[i].parent {
            NO_PARENT => n,
            p => p as usize,
        };
        next[i] = std::mem::replace(&mut first[up], i as u32);
    }
    let mut map = vec![NO_PARENT; n];
    let mut order = Vec::with_capacity(n);
    let mut todo = vec![n];
    while let Some(up) = todo.pop() {
        let from = order.len();
        let mut i = first[up];
        while i != NO_PARENT {
            map[i as usize] = order.len() as u32;
            order.push(i);
            i = next[i as usize];
        }
        // The first child's subtree next, so each folder's is one run.
        todo.extend(order[from..].iter().rev().map(|&i| i as usize));
    }
    (map, order)
}

/// For each entry, its number after dropping dead entries that no live
/// entry extends, or `NO_PARENT` if it is dropped. The order is kept, so
/// parents that were below their children stay so.
fn renumbering(entries: &[Entry]) -> Vec<u32> {
    let mut keep = vec![false; entries.len()];
    for (i, e) in entries.iter().enumerate() {
        if e.dead() {
            continue;
        }
        // Up from each live entry, as `adopt_orphans` can leave a parent
        // above its child for a moment.
        let mut at = i as u32;
        while at != NO_PARENT && !keep[at as usize] {
            keep[at as usize] = true;
            at = entries[at as usize].parent;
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
///
/// Then a thirty-second: an eighth left 41 of the 347 MB of records unused
/// for good once the crawl was over. A crawl's end trims to `TRIM_SPARE`.
fn growth(len: usize, capacity: usize, more: usize) -> Option<usize> {
    (len + more > capacity).then(|| more.max(len / 32).max(4096))
}

/// How much of a folder [`IndexState::subtree`] takes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Reach<'a> {
    Children,
    Descendants,
    /// The children whose names start so, and everything under them.
    Named(&'a str),
}

fn eq_ignore_case(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}

/// `path` is below `dir`, joined with '/' or '\', regardless of ASCII case.
fn under_ignore_case(path: &str, dir: &str) -> bool {
    let p = path.as_bytes();
    p.len() > dir.len()
        && p[..dir.len()].eq_ignore_ascii_case(dir.as_bytes())
        && matches!(p[dir.len()], b'/' | b'\\')
}

/// `path` is below `dir`, in something whose name starts with `start`.
fn named_ignore_case(path: &str, dir: &str, start: &str) -> bool {
    under_ignore_case(path, dir) && starts_ignore_case(&path.as_bytes()[dir.len() + 1..], start)
}

fn starts_ignore_case(text: &[u8], start: &str) -> bool {
    text.get(..start.len())
        .is_some_and(|t| t.eq_ignore_ascii_case(start.as_bytes()))
}

struct SubtreeWalk<'a> {
    st: &'a IndexState,
    reach: Reach<'a>,
    cap: usize,
    seen: usize,
    out: Vec<u32>,
}

impl SubtreeWalk<'_> {
    fn count(&mut self) -> Option<()> {
        self.seen += 1;
        (self.seen <= self.cap).then_some(())
    }

    fn take(&mut self, i: u32) -> Option<()> {
        self.count()?;
        if self.st.is_live(i) {
            self.out.push(i);
        }
        Some(())
    }

    fn below(&mut self, i: u32) -> Option<()> {
        let mut stack: Vec<u32> = self.st.linked(i).collect();
        while let Some(c) = stack.pop() {
            self.take(c)?;
            stack.extend(self.st.linked(c));
        }
        Some(())
    }

    /// What `reach` takes of folder `d`: its archive members (`d!/name`)
    /// extend it, and are not in it.
    fn contents(&mut self, d: u32) -> Option<()> {
        let st = self.st;
        for c in st.linked(d).filter(|&c| st.tail_starts_folder(c)) {
            if let Reach::Named(start) = self.reach {
                let tail = tail_in(&st.tails, &st.entries[c as usize]);
                if !starts_ignore_case(&tail.as_bytes()[1..], start) {
                    self.count()?;
                    continue;
                }
            }
            self.take(c)?;
            if self.reach != Reach::Children {
                self.below(c)?;
            }
        }
        Some(())
    }

    /// Follows `rest`, the folder's path past entry `i`'s, down from `i`.
    /// Every child is compared, as two may differ only in case.
    fn find(&mut self, i: u32, rest: &str) -> Option<()> {
        let st = self.st;
        for c in st.linked(i) {
            let tail = tail_in(&st.tails, &st.entries[c as usize]);
            if !tail.starts_with(['/', '\\']) {
                continue;
            }
            if eq_ignore_case(tail, rest) {
                self.contents(c)?;
            } else if under_ignore_case(rest, tail) {
                self.find(c, &rest[tail.len()..])?;
            }
        }
        Some(())
    }
}

/// `adopt_orphans`: worth renumbering every entry past one in this many.
const ADOPT_SHARE: usize = 50;

/// Room kept free by `IndexState::trim`: a sixty-fourth, at least 4096.
fn trim_spare(len: usize) -> usize {
    (len / 64).max(4096)
}

fn tail_in<'a>(tails: &'a Tails, e: &Entry) -> &'a str {
    tails.of(e)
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

fn write_path(entries: &[Entry], tails: &Tails, i: u32, buf: &mut String) {
    with_chain(entries, i, |chain| {
        for &j in chain.iter().rev() {
            buf.push_str(tail_in(tails, &entries[j as usize]));
        }
    });
}

/// Compares without rebuilding: strips each tail off the end of `path`.
fn path_eq(entries: &[Entry], tails: &Tails, i: u32, path: &str) -> bool {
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

/// [`path_eq`] with ASCII case ignored. Bytes
/// outside ASCII compare exactly, so a match never ends inside a character.
fn path_eq_ignore_case(entries: &[Entry], tails: &Tails, i: u32, path: &str) -> bool {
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

fn hash_entry(entries: &[Entry], tails: &Tails, hasher: &DefaultHashBuilder, i: u32) -> u64 {
    with_path_buf(|buf| {
        write_path(entries, tails, i, buf);
        hasher.hash_one(buf.as_str())
    })
}

/// `crate::store::is_under(path, dir)`, plus whether the path is a direct
/// child, streamed root-first over the tails so most entries are rejected
/// within their first segment.
fn under(entries: &[Entry], tails: &Tails, i: u32, dir: &str) -> Option<bool> {
    let d = crate::store::without_slash(dir).as_bytes();
    // The prefix to match is `dir` followed by '/', or '\' as Windows
    // paths continue.
    let want = d.len() + 1;
    with_chain(entries, i, |chain| {
        let mut k = 0;
        let mut direct = true;
        let mut len = 0;
        for &j in chain.iter().rev() {
            let t = tail_in(tails, &entries[j as usize]).as_bytes();
            let mut s = 0;
            len += t.len();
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
        // `/` itself is not in `/`.
        (k == want && len > want).then_some(direct)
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
            tails: Tails::default(),
            entries: Vec::new(),
            dead: 0,
            pinned: 0,
            index: HashTable::new(),
            hasher: DefaultHashBuilder::default(),
            exts: Vec::new(),
            ext_ids: HashMap::new(),
            extra: HashMap::new(),
            created: Sparse::default(),
            meta: HashMap::new(),
            crawl_gen: 0,
            first_gen: 0,
            usn_checkpoint: 0,
            sorted: SortIndexes::default(),
            names: NameFilters::default(),
            revision: 0,
            first_child: Sparse::default(),
            next_sibling: Vec::new(),
            orphans: std::collections::BTreeMap::new(),
        }
    }

    /// Notes entry `i`, which has no parent, under its folder's path.
    fn add_orphan(&mut self, i: u32) {
        let mut path = String::new();
        write_path(&self.entries, &self.tails, i, &mut path);
        let folder = match path.rfind(['/', '\\']) {
            Some(cut) => path[..cut].to_owned(),
            None => String::new(),
        };
        self.orphans.entry(folder).or_default().push(i);
    }

    /// The entries with no parent directly in `dir`.
    fn orphans_in(&self, dir: &str) -> impl Iterator<Item = u32> + '_ {
        self.orphans.get(dir).into_iter().flatten().copied()
    }

    /// The entries with no parent anywhere under `dir`.
    fn orphans_under(&self, dir: &str) -> Vec<u32> {
        let mut out: Vec<u32> = self.orphans_in(dir).collect();
        for sep in ['/', '\\'] {
            let from = format!("{dir}{sep}");
            out.extend(
                self.orphans
                    .range::<str, _>((
                        std::ops::Bound::Included(from.as_str()),
                        std::ops::Bound::Unbounded,
                    ))
                    .take_while(|(k, _)| k.starts_with(&from))
                    .flat_map(|(_, v)| v.iter().copied()),
            );
        }
        out
    }

    /// Links entry `i`, just added, into its parent's children.
    fn link(&mut self, i: u32) {
        debug_assert_eq!(self.next_sibling.len(), i as usize);
        match self.entries[i as usize].parent {
            NO_PARENT => {
                self.next_sibling.push(NO_PARENT);
                self.add_orphan(i);
            }
            p => {
                let first = self.first_child.get(p).unwrap_or(NO_PARENT);
                self.next_sibling.push(first);
                self.first_child.set(p, Some(i));
            }
        }
    }

    /// Links every entry anew, after entries were loaded or renumbered.
    fn link_all(&mut self) {
        let n = self.entries.len();
        let mut first = vec![NO_PARENT; n];
        self.next_sibling = vec![NO_PARENT; n];
        self.orphans.clear();
        // Backwards, so each folder's children are listed in order.
        for i in (0..n).rev() {
            match self.entries[i].parent {
                NO_PARENT => {}
                p => {
                    self.next_sibling[i] = first[p as usize];
                    first[p as usize] = i as u32;
                }
            }
        }
        self.first_child = Sparse::default();
        for (i, &c) in first.iter().enumerate().filter(|(_, c)| **c != NO_PARENT) {
            self.first_child.set(i as u32, Some(c));
        }
        for i in 0..n {
            if self.entries[i].parent == NO_PARENT {
                self.add_orphan(i as u32);
            }
        }
    }

    /// The entries whose `parent` is `i`, removed ones included.
    fn linked(&self, i: u32) -> impl Iterator<Item = u32> + '_ {
        let mut next = self.first_child.get(i).unwrap_or(NO_PARENT);
        std::iter::from_fn(move || {
            (next != NO_PARENT).then(|| {
                let at = next;
                next = self.next_sibling[at as usize];
                at
            })
        })
    }

    /// Whether anything live is directly in entry `i`.
    pub(super) fn has_live_child(&self, i: u32) -> bool {
        self.linked(i).any(|c| self.is_live(c))
    }

    /// The live entries directly in folder `dir`: what `e.under(dir) ==
    /// Some(true)` picks, found from `dir`'s links and the few entries with
    /// no parent rather than by reading every entry.
    pub(super) fn children(&self, dir: &str) -> Vec<u32> {
        let mut out: Vec<u32> = match self.find_any(dir) {
            // An archive's members extend it past a '!': not in the folder.
            Some(d) => self
                .linked(d)
                .filter(|&c| self.tail_starts_folder(c))
                .collect(),
            None => Vec::new(),
        };
        let own = self.find_any(dir);
        out.extend(self.orphans_in(crate::store::without_slash(dir)));
        out.retain(|&c| self.is_live(c) && Some(c) != own);
        out
    }

    /// The live entries anywhere under folder `dir`: what `e.under(dir)
    /// .is_some()` picks, by following links down from `dir` and from the
    /// entries with no parent that are under it.
    pub(super) fn descendants(&self, dir: &str) -> Vec<u32> {
        let mut stack: Vec<u32> = match self.find_any(dir) {
            Some(d) => self
                .linked(d)
                .filter(|&c| self.tail_starts_folder(c))
                .collect(),
            None => Vec::new(),
        };
        let own = self.find_any(dir);
        stack.extend(self.orphans_under(crate::store::without_slash(dir)));
        stack.retain(|&i| Some(i) != own);
        let mut out = Vec::new();
        while let Some(i) = stack.pop() {
            stack.extend(self.linked(i));
            if self.is_live(i) {
                out.push(i);
            }
        }
        out
    }

    /// The live entries of the archive at `archive`, those of archives inside
    /// it included, by following links as `descendants` does. They are the
    /// entries whose `archive_path` it is: an indexed member's path always
    /// begins with its archive's, then `!/`.
    pub(super) fn archive_members(&self, archive: &str) -> Vec<u32> {
        let inside = format!("{archive}!");
        let mut stack: Vec<u32> = Vec::new();
        if let Some(a) = self.find_any(archive) {
            stack.extend(self.linked(a).filter(|&c| !self.tail_starts_folder(c)));
        }
        // A file or folder really named `x.zip!` would be their parent instead.
        if let Some(d) = self.find_any(&inside) {
            stack.extend(self.linked(d));
        }
        // Those indexed before the archive itself have no parent.
        stack.extend(
            self.orphans
                .range::<str, _>((
                    std::ops::Bound::Included(inside.as_str()),
                    std::ops::Bound::Unbounded,
                ))
                .take_while(|(k, _)| k.starts_with(&inside))
                .flat_map(|(_, v)| v.iter().copied()),
        );
        let mut out = Vec::new();
        while let Some(i) = stack.pop() {
            stack.extend(self.linked(i));
            let e = self.view(i);
            if self.is_live(i) && e.is_archive() && e.with_archive_path(|a| a == Some(archive)) {
                out.push(i);
            }
        }
        out
    }

    /// The live entries `reach` takes of folder `dir`, in entry order: all a
    /// scan for `parent:` or a `path:` prefix needs to read. `dir` is matched regardless of ASCII
    /// case, as those conditions are, so every folder spelled that way
    /// counts. `None` once more than `cap` entries would be read, where a
    /// scan of every entry in memory order is as quick.
    pub(super) fn subtree(&self, dir: &str, reach: Reach<'_>, cap: usize) -> Option<Vec<u32>> {
        let mut walk = SubtreeWalk {
            st: self,
            reach,
            cap,
            seen: 0,
            out: Vec::new(),
        };
        for (folder, list) in &self.orphans {
            let within = eq_ignore_case(folder, dir)
                || (reach != Reach::Children && under_ignore_case(folder, dir));
            for &o in list {
                let path = tail_in(&self.tails, &self.entries[o as usize]);
                if within {
                    if let Reach::Named(start) = reach
                        && !named_ignore_case(path, dir, start)
                    {
                        walk.count()?;
                        continue;
                    }
                    walk.take(o)?;
                    if reach != Reach::Children {
                        walk.below(o)?;
                    }
                } else if eq_ignore_case(path, dir) {
                    walk.contents(o)?;
                } else if under_ignore_case(dir, path) {
                    walk.find(o, &dir[path.len()..])?;
                }
            }
        }
        let mut out = walk.out;
        out.sort_unstable();
        out.dedup();
        Some(out)
    }

    /// The live entries `take` takes, walking down from the top of every
    /// tree and not below one taken. Archive members are not offered.
    pub(super) fn topmost(&self, take: impl Fn(&EntryRef<'_>) -> bool) -> Vec<u32> {
        let mut stack: Vec<u32> = self.orphans.values().flatten().copied().collect();
        let mut out = Vec::new();
        while let Some(i) = stack.pop() {
            let live = self.is_live(i);
            if live {
                let e = self.view(i);
                if e.is_archive() {
                    continue;
                }
                if take(&e) {
                    out.push(i);
                    continue;
                }
            }
            stack.extend(self.linked(i));
        }
        out
    }

    /// Whether entry `c`'s own part of its path begins a name in a folder
    /// (`/name`), rather than an archive's member (`!/name`).
    fn tail_starts_folder(&self, c: u32) -> bool {
        tail_in(&self.tails, &self.entries[c as usize]).starts_with(['/', '\\'])
    }

    #[cfg(test)]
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
        let parts = self.memory_parts();
        let total: usize = parts.iter().map(|p| p.held).sum();
        let each: Vec<String> = parts
            .iter()
            .map(|p| format!("{} {:.0}", p.name, p.held as f64 / MB))
            .collect();
        format!(
            "{:.0} MB for {} entries ({})",
            total as f64 / MB,
            self.len(),
            each.join(", ")
        )
    }

    /// Where the store's memory goes, part by part: what is in use, and what
    /// is allocated (`held`, at least `used`). The entry slots of dead
    /// entries count as used: compaction gives them back.
    pub(super) fn memory_parts(&self) -> Vec<MemoryPart> {
        let entry = std::mem::size_of::<Entry>();
        // hashbrown: a power-of-two bucket count at most 7/8 full, with one
        // control byte per bucket.
        let slot = std::mem::size_of::<u32>() + 1;
        let buckets = (self.index.capacity() * 8 / 7).next_power_of_two();
        let row = std::mem::size_of::<(u32, Extra)>() + 1;
        let rows = |n: usize| (n * 8 / 7).next_power_of_two() * row;
        let extra_text: usize = self
            .extra
            .values()
            .map(|x| {
                x.name.as_ref().map_or(0, String::capacity)
                    + x.archive_path.as_ref().map_or(0, String::capacity)
                    + x.tantivy_id.as_ref().map_or(0, String::capacity)
            })
            .sum();
        let exts: usize = self.exts.iter().map(String::capacity).sum::<usize>()
            + self.exts.capacity() * std::mem::size_of::<String>();
        let sorted = self.sorted.heap_bytes();
        let filters = self.names.heap_bytes();
        let part = |name, used, held| MemoryPart { name, used, held };
        vec![
            part(
                "records",
                self.entries.len() * entry,
                self.entries.capacity() * entry,
            ),
            part("names", self.tails.len(), self.tails.capacity()),
            {
                // A B-tree node per eleven keys, roughly.
                let orphans: usize = self
                    .orphans
                    .iter()
                    .map(|(k, v)| k.capacity() + v.capacity() * 4 + 48)
                    .sum();
                let (used, held) = self.first_child.bytes();
                part(
                    "child links",
                    used + self.next_sibling.len() * 4 + orphans,
                    held + self.next_sibling.capacity() * 4 + orphans,
                )
            },
            {
                let (used, held) = self.created.bytes();
                part("creation dates", used, held)
            },
            part("path index", self.index.len() * slot, buckets * slot),
            part("sort orders", sorted, sorted),
            part(
                "side rows",
                rows(self.extra.len()) + extra_text,
                rows(self.extra.capacity()) + extra_text,
            ),
            part("name filters", filters, filters),
            part("extensions", exts, exts),
        ]
    }

    /// Entries removed and not yet compacted away, and entries with a side
    /// row.
    pub(super) fn dead_and_wide(&self) -> (usize, usize) {
        (self.dead, self.extra.len())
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
        self.next_sibling.reserve_exact(unused + entries);
        let more_tails = spare(self.tails.capacity(), self.tails.len()) + tail_bytes;
        self.tails.reserve_exact(more_tails);
        let more_index = unused + entries;
        let (list, tails, hasher) = (&self.entries, &self.tails, &self.hasher);
        self.index
            .reserve(more_index, |&j| hash_entry(list, tails, hasher, j));
    }

    /// Gives back the records' and names' room beyond `trim_spare`: what a
    /// crawl reserved for its volume and did not fill, and growth's last
    /// step. Done when a crawl ends, not after each removal, so a burst of
    /// changes does not move the buffers back and forth.
    pub(super) fn trim(&mut self) {
        let keep = |len: usize| len + trim_spare(len);
        if self.entries.capacity() > keep(self.entries.len()) {
            self.entries.shrink_to(keep(self.entries.len()));
            self.next_sibling.shrink_to(keep(self.entries.len()));
        }
        if self.tails.capacity() > keep(self.tails.len()) {
            self.tails.shrink_to(keep(self.tails.len()));
        }
        self.first_child.trim();
        self.created.trim();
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
        if let Some(archive) = head.strip_suffix('!')
            && let Some(p) = self.find_any(archive)
        {
            return (p, archive.len());
        }
        (NO_PARENT, 0)
    }

    /// Packs `r` around a tail that is `r.path[cut..]`, already stored at
    /// `tail_off`; anything that is not a slice of the path goes to the
    /// returned `Extra`.
    fn pack(
        &mut self,
        r: &FileRecord,
        tail_off: u64,
        cut: usize,
        parent: u32,
    ) -> (Entry, Extra, Option<u32>) {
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
            attrib: r.attrib_bitmask,
            flags,
        };
        let Packed {
            mut entry,
            wide,
            created,
        } = Entry::pack(tail_off, &path[cut..], parent, fields);
        extra.wide = wide;
        if !extra.is_empty() {
            entry.flags |= F_EXTRA;
        }
        (entry, extra, created)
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
            let cut = r.path.len() - self.tails.len_of(&old);
            // A filter built while the entry was dead left its name out.
            if old.dead() || self.view(i).name_str() != r.name {
                self.names.changed(i);
            }
            let (mut entry, extra, created) = self.pack(r, old.tail_off(), cut, old.parent);
            if old.dead() {
                self.dead -= 1;
                self.pinned = self.pinned.min(self.dead);
            } else {
                entry.generation = old.generation;
            }
            self.entries[i as usize] = entry;
            self.set_extra(i, extra);
            self.created.set(i, created);
            self.touched(i);
            return i;
        }
        let (parent, cut) = self.parent_of(&r.path, hint);
        let tail = &r.path[cut..];
        if let Some(n) = growth(self.tails.len(), self.tails.capacity(), tail.len()) {
            self.tails.reserve_exact(n);
        }
        let tail_off = self.tails.push(tail);
        let (entry, extra, created) = self.pack(r, tail_off, cut, parent);
        let i = self.entries.len() as u32;
        if let Some(n) = growth(self.entries.len(), self.entries.capacity(), 1) {
            self.entries.reserve_exact(n);
            self.next_sibling.reserve_exact(n);
        }
        self.entries.push(entry);
        self.link(i);
        self.set_extra(i, extra);
        self.created.set(i, created);
        self.names.changed(i);
        self.touched(i);
        let (entries, tails, hasher) = (&self.entries, &self.tails, &self.hasher);
        self.index
            .insert_unique(h, i, |&j| hash_entry(entries, tails, hasher, j));
        i
    }

    /// The next crawl's number.
    pub(super) fn begin_generation(&mut self) -> i64 {
        self.crawl_gen += 1;
        if self.crawl_gen - self.first_gen > i64::from(u16::MAX) {
            // Halfway, so the crawls still running keep their numbers. An
            // entry last seen before that counts as never seen, and either
            // way the next crawl of its root sweeps it unless it finds it.
            const SHIFT: u16 = 1 << 15;
            self.first_gen += i64::from(SHIFT);
            for e in &mut self.entries {
                e.generation = e.generation.saturating_sub(SHIFT);
            }
        }
        self.crawl_gen
    }

    /// Crawl `generation` as entries keep it.
    pub(super) fn short_generation(&self, generation: i64) -> u16 {
        (generation - self.first_gen).clamp(0, i64::from(u16::MAX)) as u16
    }

    pub(super) fn set_generation(&mut self, i: u32, generation: u16) {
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
        self.created.set(i, None);
        self.dead += 1;
        self.touched(i);
    }

    pub(super) fn maybe_compact(&mut self) {
        let unpinned = self.dead.saturating_sub(self.pinned);
        if unpinned > COMPACT_MIN_DEAD && unpinned * COMPACT_DEAD_DIVISOR > self.entries.len() {
            self.compact();
        }
    }

    fn remapped_parent(map: &[u32], parent: u32) -> u32 {
        match parent {
            NO_PARENT => NO_PARENT,
            p => map[p as usize],
        }
    }

    /// Drops dead entries that nothing extends, and their tails.
    pub(super) fn compact(&mut self) {
        let map = renumbering(&self.entries);
        let order = (0..map.len() as u32)
            .filter(|&i| map[i as usize] != NO_PARENT)
            .collect();
        self.renumber(map, order);
    }

    /// Entries added before the folder they are in, as a walk on several
    /// threads adds some, keep their whole path: those whose folder is
    /// indexed by now, with that folder and where their own tail starts.
    fn adoptable(&self) -> Vec<(u32, u32, usize)> {
        let mut hint = ParentHint::default();
        self.orphans
            .values()
            .flatten()
            .filter_map(|&i| {
                let named_apart = self
                    .extra
                    .get(&i)
                    .is_some_and(|x| x.name.is_some() || x.wide.name_off.is_some());
                if named_apart || !self.is_live(i) {
                    return None;
                }
                let path = tail_in(&self.tails, &self.entries[i as usize]);
                let (parent, cut) = self.parent_of(path, &mut hint);
                (parent != NO_PARENT && self.is_live(parent)).then_some((i, parent, cut))
            })
            .collect()
    }

    /// Has entries that keep their whole path extend their folder instead,
    /// once they are more than one in `ADOPT_SHARE`; returns how many did.
    /// On a Mac's whole disk 100,000 of 1.3 million did not, which cost 10 MB
    /// of paths and 4 MB of `orphans`. Renumbers every entry, folder by
    /// folder, as a parent must come before its children.
    pub(super) fn adopt_orphans(&mut self) -> usize {
        let found = self.adoptable();
        if found.is_empty() || found.len() * ADOPT_SHARE < self.entries.len() {
            return 0;
        }
        for &(i, parent, cut) in &found {
            let e = &mut self.entries[i as usize];
            let len = self.tails.len_of(e) - cut;
            let off = e.tail_off() + cut as u64;
            *e = e.moved(off, parent);
            e.tail_len = tails::narrow(len);
            self.tails.note(off, len);
        }
        let (map, order) = saving_order(&self.entries, true);
        self.renumber(map, order);
        found.len()
    }

    /// Puts the entries in `order`, each at its number in `map`, and drops
    /// those `map` has none for, with their tails.
    fn renumber(&mut self, map: Vec<u32>, order: Vec<u32>) {
        let mut tails = Tails::with_capacity(
            order
                .iter()
                .map(|&i| self.tails.len_of(&self.entries[i as usize]))
                .sum(),
        );
        let mut entries = Vec::with_capacity(order.len());
        let mut created = Sparse::default();
        for &i in &order {
            let e = &self.entries[i as usize];
            let off = tails.push(tail_in(&self.tails, e));
            created.set(entries.len() as u32, self.created.get(i));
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
        drop((map, order));
        self.tails = tails;
        self.entries = entries;
        self.created = created;
        self.link_all();
        self.dead = self.entries.iter().filter(|e| e.dead()).count();
        self.pinned = self.dead;
        self.sorted.clear();
        self.names = NameFilters::new(self.entries.len());
    }

    /// What a save writes, copied so the encoding needs no lock: for 1.8
    /// million entries the copy takes 10 ms and the encoding 300 ms.
    pub(super) fn copy_for_save(&self) -> Saved {
        Saved {
            tails: self.tails.clone(),
            entries: self.entries.clone(),
            any_dead: self.dead > 0,
            exts: self.exts.clone(),
            extra: self.extra.clone(),
            created: self.created.clone(),
            meta: self.meta.clone(),
            crawl_gen: self.crawl_gen,
            first_gen: self.first_gen,
        }
    }

    /// `beside` has the values [`Entry::from_wire`] could not fit.
    pub(super) fn from_snapshot(
        s: Snapshot<Entry>,
        beside: Beside,
        usn_checkpoint: u64,
    ) -> Result<Self, String> {
        if s.extra.iter().any(|(k, _)| *k as usize >= s.entries.len()) {
            return Err("side-table key out of bounds".into());
        }
        let mut extra: HashMap<u32, Extra> = s.extra.into_iter().collect();
        for (i, w) in beside.wides {
            extra.entry(i).or_default().wide = w;
        }
        let mut tails = Tails::of_text(s.arena);
        for (at, len) in beside.long {
            tails.note(at, len as usize);
        }
        let none = Wide::default();
        for (i, e) in s.entries.iter().enumerate() {
            let Some(tail) = tails.get(e) else {
                return Err("entry out of bounds".into());
            };
            let f = e.fields(
                extra.get(&(i as u32)).map_or(&none, |x| &x.wide),
                tail,
                None,
            );
            let ok = f.name_off as usize <= tail.len()
                && tail.is_char_boundary(f.name_off as usize)
                && (e.parent == NO_PARENT || (e.parent as usize) < i)
                && f.ext as usize <= s.exts.len();
            if !ok {
                return Err("entry out of bounds".into());
            }
        }
        let mut st = Self::empty();
        st.tails = tails;
        st.created = beside.created;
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
        if st.crawl_gen > i64::from(u16::MAX / 2) {
            // No crawl is running, so all that a generation says is that the
            // next crawl is later.
            st.first_gen = st.crawl_gen;
            st.entries.iter_mut().for_each(|e| e.generation = 0);
        }
        st.usn_checkpoint = usn_checkpoint;
        st.index = Self::build_index(&st.entries, &st.tails, &st.hasher)?;
        st.names = NameFilters::new(st.entries.len());
        st.link_all();
        st.adopt_orphans();
        st.trim();
        Ok(st)
    }

    /// The path index over loaded entries. Building and hashing every path
    /// is a third of a load (~100 ms of 270 at 2M entries), and independent
    /// per entry, so the hashes are computed in parallel and only the
    /// inserts, which share the table, run in order.
    fn build_index(
        entries: &[Entry],
        tails: &Tails,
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

    /// Entry `i` of the same index.
    pub(super) fn view(&self, i: u32) -> EntryRef<'a> {
        self.st.view(i)
    }

    /// The entry this one extends, if any.
    pub(super) fn parent_entry(&self) -> Option<EntryRef<'a>> {
        (self.e.parent != NO_PARENT).then(|| self.st.view(self.e.parent))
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
        let tail = self.tail();
        let off = match self.extra().and_then(|x| x.wide.name_off) {
            Some(off) => off,
            None => name_start(tail, self.e.parent),
        };
        tail.get(off as usize..).unwrap_or_default()
    }

    /// The entry's fields at full width.
    fn fields(&self) -> Fields {
        let created = self.st.created.get(self.i);
        match self.extra() {
            Some(x) => self.e.fields(&x.wide, self.tail(), created),
            None => self.e.fields(&Wide::default(), self.tail(), created),
        }
    }

    pub(super) fn ext_id(&self) -> Option<u32> {
        match self.e.ext {
            0 => None,
            WIDE16 => Some(self.fields().ext),
            id => Some(u32::from(id)),
        }
    }

    pub(super) fn ext_str(&self) -> Option<&'a str> {
        let id = self.ext_id()?;
        self.st.exts.get(id as usize - 1).map(String::as_str)
    }

    pub(super) fn is_hidden(&self) -> bool {
        self.e.flags & F_HIDDEN != 0
    }

    pub(super) fn is_archive(&self) -> bool {
        self.e.archive_len > 0 || self.extra().is_some_and(|x| x.archive_path.is_some())
    }

    pub(super) fn generation(&self) -> u16 {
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
            // Not kept in memory (`Entry`).
            indexed_at: 0,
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
        match self.e.size {
            WIDE32 => self.fields().size,
            n => u64::from(n),
        }
    }
    fn mtime(&self) -> i64 {
        match self.e.mtime {
            WIDE32 => self.fields().mtime,
            t => i64::from(t),
        }
    }
    fn ctime(&self) -> i64 {
        match self.st.created.get(self.i) {
            None => self.mtime(),
            Some(WIDE32) => self.fields().ctime,
            Some(t) => i64::from(t),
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
