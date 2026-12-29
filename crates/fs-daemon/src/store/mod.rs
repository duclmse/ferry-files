use std::path::Path;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

pub mod memory_store;
pub mod tantivy_store;

// ---------------------------------------------------------------------------
// Attrib bitmask constants (Windows FILE_ATTRIBUTE_* mapped to bits)
// ---------------------------------------------------------------------------

// Defined in fs-protocol, which the client shares to write `.efu` lists.
pub use fs_protocol::attrib::{
    ARCHIVE as ATTRIB_ARCHIVE, COMPRESSED as ATTRIB_COMPRESSED, DIRECTORY as ATTRIB_DIRECTORY,
    ENCRYPTED as ATTRIB_ENCRYPTED, HIDDEN as ATTRIB_HIDDEN, NORMAL as ATTRIB_NORMAL,
    OFFLINE as ATTRIB_OFFLINE, READONLY as ATTRIB_READONLY, REPARSE_POINT as ATTRIB_REPARSE_POINT,
    SPARSE as ATTRIB_SPARSE, SYSTEM as ATTRIB_SYSTEM, TEMPORARY as ATTRIB_TEMPORARY,
};

// ---------------------------------------------------------------------------
// Core types
// ---------------------------------------------------------------------------

/// An entry of the file index.
/// `archive_path = None` → real filesystem file.
/// `archive_path = Some(outer_zip)` → virtual inner-archive entry.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileRecord {
    pub id: Option<i64>,
    pub path: String,
    pub name: String,
    pub extension: Option<String>,
    pub size_bytes: u64,
    pub mtime: i64,
    pub ctime: i64,
    pub is_dir: bool,
    pub is_hidden: bool,
    pub is_symlink: bool,
    pub attrib_bitmask: u32,
    pub content_indexed: bool,
    pub tantivy_id: Option<String>,
    pub indexed_at: i64,
    pub archive_path: Option<String>,
}

/// Fuzzy ranker handed to the stores: takes candidate names, returns the
/// indices of the winners, best first.
pub type FuzzyRank<'a> = dyn Fn(&[&str]) -> Vec<usize> + Sync + 'a;

/// Fuzzy prefilter handed to the stores: false only for a name the ranker
/// would reject, and cheap enough to run on every name in the index.
pub type FuzzyKeep<'a> = dyn Fn(&str) -> bool + Sync + 'a;

/// A check of a whole row that the conditions can't express (`regex:` and the
/// like), for a store that can run it while it reads its rows.
pub type RowKeep<'a> = dyn Fn(&FileRecord) -> bool + Sync + 'a;

/// The fields predicates read, so they can run on borrowed storage (the
/// memory store's packed entries) without building a `FileRecord` per row.
/// The memory store keeps no whole paths, so path access goes through a
/// callback that may rebuild the path into a scratch buffer.
pub trait RecordView {
    fn with_path<T>(&self, f: impl FnOnce(&str) -> T) -> T;
    fn path_is_under(&self, dir: &str) -> bool {
        self.with_path(|p| is_under(p, dir))
    }
    /// Number of '/' in the path, which is what `depth:` compares.
    fn path_depth(&self) -> usize {
        self.with_path(|p| p.bytes().filter(|&b| b == b'/').count())
    }
    fn name(&self) -> &str;
    fn extension(&self) -> Option<&str>;
    fn size_bytes(&self) -> u64;
    fn mtime(&self) -> i64;
    fn ctime(&self) -> i64;
    fn is_dir(&self) -> bool;
    fn attrib_bitmask(&self) -> u32;
    fn is_archive_entry(&self) -> bool;
    fn with_archive_path<T>(&self, f: impl FnOnce(Option<&str>) -> T) -> T;
}

impl RecordView for FileRecord {
    fn with_path<T>(&self, f: impl FnOnce(&str) -> T) -> T {
        f(&self.path)
    }
    fn name(&self) -> &str {
        &self.name
    }
    fn extension(&self) -> Option<&str> {
        self.extension.as_deref()
    }
    fn size_bytes(&self) -> u64 {
        self.size_bytes
    }
    fn mtime(&self) -> i64 {
        self.mtime
    }
    fn ctime(&self) -> i64 {
        self.ctime
    }
    fn is_dir(&self) -> bool {
        self.is_dir
    }
    fn attrib_bitmask(&self) -> u32 {
        self.attrib_bitmask
    }
    fn is_archive_entry(&self) -> bool {
        self.archive_path.is_some()
    }
    fn with_archive_path<T>(&self, f: impl FnOnce(Option<&str>) -> T) -> T {
        f(self.archive_path.as_deref())
    }
}

/// `path` is strictly inside directory `dir`, without allocating `"{dir}/"`.
/// The text a path's `parent` column holds: everything before the last
/// separator, or "" for a top-level path. Archive members keep the `!`.
pub(crate) fn parent_text(path: &str) -> &str {
    match path.rfind(['/', '\\']) {
        None | Some(0) => "",
        Some(i) => &path[..i],
    }
}

pub(crate) fn is_under(path: &str, dir: &str) -> bool {
    let dir = without_slash(dir);
    path.len() > dir.len() + 1 && path.starts_with(dir) && path.as_bytes()[dir.len()] == b'/'
}

/// `dir` without the separator only a disk's own folder ends in (`/`, `C:\`):
/// the paths in it continue with one separator, not two.
pub(crate) fn without_slash(dir: &str) -> &str {
    dir.strip_suffix(['/', '\\']).unwrap_or(dir)
}

/// A search hit returned by the Tantivy full-text store.
#[derive(Debug, Clone)]
pub struct SearchHit {
    pub path: String,
    pub score: f32,
    pub snippet: Option<String>,
}

// ---------------------------------------------------------------------------
// MetaFilters - dynamic WHERE clause builder
// ---------------------------------------------------------------------------

/// Optional filters applied on top of a name or extension search; each
/// `Some` field must also match.
#[derive(Debug, Clone, Default)]
pub struct MetaFilters {
    pub min_size: Option<u64>,
    pub max_size: Option<u64>,
    pub after: Option<i64>,
    pub before: Option<i64>,
    pub is_dir: Option<bool>,
    pub extensions: Option<Vec<String>>,
    pub path_prefix: Option<String>,
}

// ---------------------------------------------------------------------------
// DupeKind
// ---------------------------------------------------------------------------

/// Which property to group by when searching for duplicate files.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DupeKind {
    Name,
    NamePart,
    Size,
    DateModified,
    DateCreated,
    DateAccessed,
    Attrib,
}

// ---------------------------------------------------------------------------
// CmpOp - comparison operators for numeric Conditions
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CmpOp {
    Lt,
    Lte,
    Gt,
    Gte,
    Eq,
}

/// What a `sort:` query orders by.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortKey {
    Name,
    Size,
    DateModified,
    DateCreated,
}

impl SortKey {
    pub const COUNT: usize = 4;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sort {
    pub key: SortKey,
    pub descending: bool,
}

impl Sort {
    /// `a` against `b` by the key alone, in the direction asked; the store
    /// breaks ties.
    pub fn compare(self, a: &FileRecord, b: &FileRecord) -> std::cmp::Ordering {
        let ascending = match self.key {
            SortKey::Name => cmp_name_nocase(&a.name, &b.name),
            SortKey::Size => a.size_bytes.cmp(&b.size_bytes),
            SortKey::DateModified => a.mtime.cmp(&b.mtime),
            SortKey::DateCreated => a.ctime.cmp(&b.ctime),
        };
        if self.descending {
            ascending.reverse()
        } else {
            ascending
        }
    }
}

/// Name order for sorting: ASCII case folded.
pub(crate) fn cmp_name_nocase(a: &str, b: &str) -> std::cmp::Ordering {
    a.bytes()
        .map(|c| c.to_ascii_lowercase())
        .cmp(b.bytes().map(|c| c.to_ascii_lowercase()))
}

// ---------------------------------------------------------------------------
// Condition - what a search asks of an entry
// ---------------------------------------------------------------------------

/// One test a search puts to each entry; a slice of them is an AND.
/// Name and path patterns use `LIKE` syntax: `%` any run, `_` one
/// character, `\` makes the next literal, ASCII case ignored.
#[derive(Debug, Clone)]
pub enum Condition {
    /// The name matches this `LIKE` pattern (the caller adds any `%`).
    NameLike(String),
    /// The name matches this glob (`*`, `?`), case-sensitive.
    NameGlob(String),
    /// The name matches this glob, ASCII case ignored.
    NameGlobNoCase(String),
    /// The whole path matches this `LIKE` pattern.
    PathLike(String),
    /// A folder, or not.
    IsDir(bool),
    /// Modified within `a..=b`.
    MtimeRange(i64, i64),
    /// Created within `a..=b`.
    CtimeRange(i64, i64),
    /// Size within `a..=b`.
    SizeRange(u64, u64),
    /// Size compared with the value.
    SizeOp(CmpOp, u64),
    /// The extension is one of these.
    ExtIn(Vec<String>),
    /// This extension or none: exactly the entries a `*.ext` name glob can
    /// match, since every writer stores the lowercased `Path::extension`
    /// and folders and names like `.ext` have none.
    ExtOrNone(String),
    /// Anywhere under this folder.
    ParentPath(String),
    /// A direct child of this folder, ASCII case ignored.
    ParentIs(String),
    /// The name's length in characters compared with the value.
    NameLenOp(CmpOp, usize),
    /// The number of separators in the path compared with the value.
    DepthOp(CmpOp, usize),
    /// An entry inside an archive.
    IsArchiveEntry,
    /// An entry inside this archive.
    ArchiveOf(String),
    /// Every one of these attribute bits set.
    AttribAll(u32),
    /// Any of these attribute bits set.
    AttribAny(u32),
    /// True when any branch matches; each branch is an AND of its conditions.
    Or(Vec<Vec<Condition>>),
    /// True when the AND of the conditions does not match.
    Not(Vec<Condition>),
}

// ---------------------------------------------------------------------------
// FileStore - the index the daemon shares
// ---------------------------------------------------------------------------

use crate::error::Result;
use memory_store::MemoryStore;

/// The file index the daemon shares: the memory store, with the
/// `Result`-returning calls the rest of the daemon makes.
pub struct FileStore(pub Arc<MemoryStore>);

impl FileStore {
    pub fn new(store: MemoryStore) -> Self {
        Self(Arc::new(store))
    }

    #[cfg(test)]
    pub fn empty() -> Self {
        Self::new(MemoryStore::empty())
    }

    pub fn from_config(cfg: &crate::config::Config) -> Result<Self> {
        Ok(Self::new(MemoryStore::new(&cfg.data_dir)?))
    }

    /// Makes room for a crawl that will add about this many new entries.
    pub fn reserve(&self, entries: usize, tail_bytes: usize) {
        self.0.reserve(entries, tail_bytes);
    }

    /// Gives back the room a crawl did not use.
    pub fn trim(&self) {
        self.0.trim();
    }

    /// Prepares what the first searches would otherwise build themselves.
    pub fn warm_search(&self) {
        self.0.warm_name_filters();
    }

    /// Heap use by part, for the log.
    pub fn heap_summary(&self) -> String {
        self.0.heap_summary()
    }

    // ---- upsert / delete ---------------------------------------------------

    pub fn upsert_file(&self, record: &FileRecord) -> Result<()> {
        self.0.upsert_file(record);
        Ok(())
    }

    pub fn apply_changes(&self, upserts: &[FileRecord], removes: &[String]) -> Result<()> {
        for record in upserts {
            self.0.upsert_file(record);
        }
        for path in removes {
            self.0.remove_file(path);
        }
        Ok(())
    }

    pub fn remove_file(&self, path: &str) -> Result<()> {
        self.0.remove_file(path);
        Ok(())
    }

    /// Removes `path` and, for a folder, everything under it; returns how
    /// many entries went and whether `path` was a folder, or `None` if it was
    /// not indexed.
    pub fn remove_tree(&self, path: &str) -> Result<Option<(usize, bool)>> {
        Ok(self.0.remove_tree(path))
    }

    /// The topmost real files and folders `take` takes (given each path,
    /// whether it's hidden and whether it's a folder), none under another.
    pub fn topmost_where(
        &self,
        take: &(dyn Fn(&str, bool, bool) -> bool + Sync),
    ) -> Result<Vec<String>> {
        Ok(self.0.topmost_where(take))
    }

    pub fn remove_directory(&self, path: &str) -> Result<usize> {
        Ok(self.0.remove_directory(path))
    }

    pub fn upsert_files(&self, records: &[FileRecord]) -> Result<()> {
        self.upsert_archive_batch(records, None)
    }

    pub fn upsert_archive_batch(
        &self,
        records: &[FileRecord],
        tag: Option<(&str, i64)>,
    ) -> Result<()> {
        self.0.upsert_archive_batch(records, tag);
        Ok(())
    }

    pub fn paths_in_archive(&self, archive_path: &str) -> Result<Vec<String>> {
        Ok(self.0.paths_in_archive(archive_path))
    }

    pub fn remove_archive_entries(&self, archive_path: &str) -> Result<usize> {
        Ok(self.0.remove_archive_entries(archive_path))
    }

    // ---- crawl generation --------------------------------------------------

    pub fn begin_crawl_generation(&self) -> Result<i64> {
        Ok(self.0.begin_crawl_generation())
    }

    pub fn batch_upsert_crawl(
        &self,
        batch: &[(FileRecord, String)],
        generation: i64,
    ) -> Result<()> {
        self.0.batch_upsert_crawl(batch, generation);
        Ok(())
    }

    /// Marks `dir` and everything under it as seen by the crawl at
    /// `generation`, without reading the disk: for a folder whose entries
    /// are known current, so the crawl's sweep keeps them.
    pub fn retag_under(&self, dir: &str, generation: i64) -> Result<usize> {
        Ok(self.0.retag_under(dir, generation))
    }

    pub fn remove_stale_for_root(&self, watch_root: &str, generation: i64) -> Result<usize> {
        Ok(self.0.remove_stale_for_root(watch_root, generation))
    }

    // ---- queries -----------------------------------------------------------

    pub fn get_by_path(&self, path: &str) -> Result<Option<FileRecord>> {
        self.0.get_by_path(path)
    }

    pub fn has_child(&self, parent_path: &str, name_pattern: &str) -> Result<bool> {
        self.0.has_child(parent_path, name_pattern)
    }

    pub fn children_of(&self, parent_path: &str) -> Result<Vec<String>> {
        self.0.children_of(parent_path)
    }

    /// `children_of` for each of `dirs`, in one pass over the index.
    pub fn children_of_many(
        &self,
        dirs: &[String],
    ) -> Result<std::collections::HashMap<String, Vec<String>>> {
        Ok(self.0.children_of_many(dirs))
    }

    pub fn total_files(&self) -> Result<i64> {
        Ok(self.0.total_files())
    }

    /// Real (not archive) `(files, folders)`. A full pass: not per request.
    pub fn entry_counts(&self) -> Result<(u64, u64)> {
        Ok(self.0.entry_counts())
    }

    pub fn total_archive_entries(&self) -> Result<i64> {
        Ok(self.0.total_archive_entries())
    }

    pub fn search_meta(&self, filters: &MetaFilters, limit: usize) -> Result<Vec<FileRecord>> {
        self.0.search_meta(filters, limit)
    }

    pub fn search_name(
        &self,
        name: &str,
        filters: &MetaFilters,
        limit: usize,
    ) -> Result<Vec<FileRecord>> {
        self.0.search_name(name, filters, limit)
    }

    pub fn search_extension(
        &self,
        ext: &str,
        filters: &MetaFilters,
        limit: usize,
    ) -> Result<Vec<FileRecord>> {
        self.0.search_extension(ext, filters, limit)
    }

    pub fn paths_under(&self, dir: &str) -> Result<Vec<String>> {
        self.0.paths_under(dir)
    }

    /// Paths of real files and folders (archive entries left out) that
    /// `take` takes, given each path, whether it's hidden and whether it's a
    /// folder.
    pub fn paths_where(
        &self,
        take: &(dyn Fn(&str, bool, bool) -> bool + Sync),
    ) -> Result<Vec<String>> {
        Ok(self.0.paths_where(take))
    }

    pub fn search_conditions(&self, conds: &[Condition], limit: usize) -> Result<Vec<FileRecord>> {
        self.0.search_conditions(conds, limit)
    }

    /// Like [`Self::search_conditions`], returning the first `limit` in `sort` order.
    pub fn search_sorted(
        &self,
        conds: &[Condition],
        sort: Sort,
        limit: usize,
    ) -> Result<Vec<FileRecord>> {
        self.0.search_sorted(conds, sort, limit)
    }

    /// The first `limit` entries matching `conds` that `keep` passes, in
    /// `sort` order if given, `keep` checked as the entries are read, so no
    /// entry is skipped for being past a fetch. `keep` must not call the
    /// store.
    pub fn search_where(
        &self,
        conds: &[Condition],
        sort: Option<Sort>,
        limit: usize,
        keep: &RowKeep<'_>,
    ) -> Result<Vec<FileRecord>> {
        self.0.search_where(conds, sort, limit, keep)
    }

    /// Up to `limit` entries matching `conds` that `keep` passes, in entry
    /// order from entry number `from` on, and the entry number to ask for
    /// next when there may be more (IPC's `Rows`). `keep` must not call the
    /// store.
    pub fn rows_from(
        &self,
        conds: &[Condition],
        from: u32,
        limit: usize,
        keep: &RowKeep<'_>,
    ) -> Result<(Vec<FileRecord>, Option<u32>)> {
        self.0.rows_from(conds, from, limit, keep)
    }

    /// Fuzzy search: `rank` scores the names of up to `cap` entries matching
    /// `conds` that `keep` passes; only the winners are materialized as
    /// `FileRecord`s.
    pub fn fuzzy_search(
        &self,
        conds: &[Condition],
        cap: usize,
        keep: &FuzzyKeep<'_>,
        rank: &FuzzyRank<'_>,
    ) -> Result<Vec<FileRecord>> {
        self.0.fuzzy_search(conds, cap, keep, rank)
    }

    pub fn search_by_paths(
        &self,
        paths: &[String],
        conds: &[Condition],
        limit: usize,
    ) -> Result<Vec<FileRecord>> {
        self.0.search_by_paths(paths, conds, limit)
    }

    pub fn find_dupes(
        &self,
        kind: DupeKind,
        conds: &[Condition],
        limit: usize,
    ) -> Result<Vec<FileRecord>> {
        self.0.find_dupes(kind, conds, limit)
    }

    /// The archives that inner entries name, whether the archive itself is
    /// in the index or not.
    pub fn archives_with_entries(&self) -> Result<Vec<String>> {
        Ok(self.0.archives_with_entries())
    }

    /// Drops every removed entry it can, not only past the usual threshold,
    /// and gives back the room; returns how many went.
    pub fn compact_now(&self) -> usize {
        self.0.compact_now()
    }

    /// Drops removed entries once they are worth it
    /// (`MemoryStore::compact_if_worth`); returns how many went.
    pub fn compact_if_worth(&self) -> usize {
        self.0.compact_if_worth()
    }

    pub fn list_archive_paths(&self) -> Result<Vec<String>> {
        self.0.list_archive_paths()
    }

    // ---- metadata (key-value) ----------------------------------------------

    pub fn get_meta(&self, key: &str) -> Result<Option<String>> {
        Ok(self.0.get_meta(key))
    }

    pub fn set_meta(&self, key: &str, value: &str) -> Result<()> {
        self.0.set_meta(key, value);
        Ok(())
    }

    // ---- persistence -------------------------------------------------------

    pub fn flush_to_disk(&self, data_dir: &Path) -> Result<()> {
        self.0.flush_to_disk(data_dir)
    }

    /// Entry changes since the index was last saved.
    pub fn changes_since_save(&self) -> u64 {
        self.0.changes_since_save()
    }

    /// Saves the index if an entry changed since its last save; returns
    /// whether it saved.
    pub fn flush_if_changed(&self, data_dir: &Path) -> Result<bool> {
        self.0.flush_if_changed(data_dir)
    }

    // ---- USN/inotify checkpoint --------------------------------------------

    /// The last recorded journal position, 0 if never set.
    pub fn get_usn_checkpoint(&self) -> u64 {
        self.0.get_usn_checkpoint()
    }

    /// Keeps the journal position so dirty-shutdown recovery can replay deltas.
    pub fn set_usn_checkpoint(&self, checkpoint: u64) {
        self.0.set_usn_checkpoint(checkpoint);
    }
}
