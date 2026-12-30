use std::path::Path;
use std::sync::{Mutex, RwLock, RwLockReadGuard};

use tantivy::collector::TopDocs;
use tantivy::query::QueryParser;
use tantivy::schema::{FAST, Field, INDEXED, STORED, STRING, Schema, TEXT, Value};
use tantivy::{Index, IndexReader, IndexWriter, ReloadPolicy, TantivyDocument};

use super::FileRecord;
use crate::error::{AppError, Result};

// ---------------------------------------------------------------------------

const PATH_LOCKS: usize = 64;

/// Paths added to the index that its reader does not show yet.
#[derive(Default)]
struct Unseen {
    /// Since the last commit.
    added: std::collections::HashSet<String>,
    /// Committed, before the reader reloads.
    committed: std::collections::HashSet<String>,
}

impl Unseen {
    fn holds(&self, path: &str) -> bool {
        self.added.contains(path) || self.committed.contains(path)
    }

    fn is_empty(&self) -> bool {
        self.added.is_empty() && self.committed.is_empty()
    }
}

type Allow = Box<dyn Fn(&str) -> bool + Send + Sync>;

pub struct TantivyStore {
    /// Held shared by a batch of changes while it is applied, so that changed
    /// content settings can wait out the batches that read the old ones.
    pub applying: tokio::sync::RwLock<()>,
    /// Which paths' text is kept now. A crawl goes by the settings it started
    /// with, so what they no longer want is turned away here.
    allow: RwLock<Option<Allow>>,
    index: Index,
    reader: IndexReader,
    /// Adds and deletes share the writer, which takes them from any thread;
    /// only a commit needs it to itself. Made on the first add: its indexing
    /// threads and memory are wasted on a daemon that indexes no content,
    /// the usual case.
    writer: RwLock<Option<IndexWriter>>,
    /// Makes an upsert's delete and add one step for its path, so two
    /// upserts of the same path cannot leave both documents.
    path_locks: [Mutex<()>; PATH_LOCKS],
    /// Set by every add or delete since the last commit.
    dirty: std::sync::atomic::AtomicBool,
    /// Paths added that the reader cannot see yet. A delete is queued only
    /// for a path the index may hold: tantivy keeps every queued delete
    /// until an indexing thread or a segment reads past it, and an index
    /// with no segments and no new documents never does. Deletes for every
    /// file removed under a watch path then piled up for the daemon's life
    /// (9 GB in a day for `/`).
    unseen: Mutex<Unseen>,
    f_path: Field,
    f_name: Field,
    f_content: Field,
    f_ext: Field,
    f_mtime: Field,
    f_size: Field,
}

impl TantivyStore {
    pub fn new(index_dir: &Path) -> Result<Self> {
        let mut builder = Schema::builder();
        let f_path = builder.add_text_field("path", STRING | STORED);
        let f_name = builder.add_text_field("name", TEXT | STORED);
        let f_content = builder.add_text_field("content", TEXT);
        let f_ext = builder.add_text_field("extension", STRING | STORED);
        let f_mtime = builder.add_u64_field("mtime", INDEXED | FAST | STORED);
        let f_size = builder.add_u64_field("size_bytes", INDEXED | FAST | STORED);
        let schema = builder.build();

        let index = if index_dir == Path::new(":memory:") {
            Index::create_in_ram(schema)
        } else {
            std::fs::create_dir_all(index_dir).map_err(AppError::Io)?;
            Index::open_or_create(
                tantivy::directory::MmapDirectory::open(index_dir)
                    .map_err(|e| AppError::Tantivy(e.into()))?,
                schema,
            )
            .map_err(AppError::Tantivy)?
        };

        let reader = index
            .reader_builder()
            .reload_policy(ReloadPolicy::Manual)
            .try_into()
            .map_err(AppError::Tantivy)?;

        Ok(Self {
            applying: Default::default(),
            allow: RwLock::new(None),
            index,
            reader,
            writer: RwLock::new(None),
            path_locks: std::array::from_fn(|_| Mutex::new(())),
            dirty: std::sync::atomic::AtomicBool::new(false),
            unseen: Mutex::new(Unseen::default()),
            f_path,
            f_name,
            f_content,
            f_ext,
            f_mtime,
            f_size,
        })
    }

    /// Delete-then-add upsert. Does NOT commit - call `commit()` separately.
    pub fn upsert(&self, record: &FileRecord, content: Option<&str>) -> Result<()> {
        // Held to the end, so that setting another waits for this to be in.
        let allow = self
            .allow
            .read()
            .map_err(|e| AppError::Index(e.to_string()))?;
        if allow.as_ref().is_some_and(|allow| !allow(&record.path)) {
            return self.remove(&record.path);
        }
        let term = tantivy::Term::from_field_text(self.f_path, &record.path);
        let _path = self.lock_path(&record.path)?;
        let guard = self.writer_made()?;
        let w = guard
            .as_ref()
            .ok_or_else(|| AppError::Index("no index writer".into()))?;

        if self.may_hold(&record.path, &term)? {
            w.delete_term(term);
        }
        self.unseen
            .lock()
            .map_err(|e| AppError::Index(e.to_string()))?
            .added
            .insert(record.path.clone());

        let mut doc = TantivyDocument::new();
        doc.add_text(self.f_path, &record.path);
        doc.add_text(self.f_name, &record.name);
        if let Some(ext) = &record.extension {
            doc.add_text(self.f_ext, ext);
        }
        doc.add_u64(self.f_mtime, record.mtime as u64);
        doc.add_u64(self.f_size, record.size_bytes);
        if let Some(c) = content {
            doc.add_text(self.f_content, c);
        }

        w.add_document(doc).map_err(AppError::Tantivy)?;
        self.dirty.store(true, std::sync::atomic::Ordering::Release);
        Ok(())
    }

    /// Keeps the text of the paths `allow` takes, from now on.
    pub fn set_allow(&self, allow: impl Fn(&str) -> bool + Send + Sync + 'static) -> Result<()> {
        *self
            .allow
            .write()
            .map_err(|e| AppError::Index(e.to_string()))? = Some(Box::new(allow));
        Ok(())
    }

    /// Removes the documents whose path `unwanted` takes, looking at every one
    /// until `stop`. Commits first, so that all there is gets looked at; the
    /// removals are left to the next commit.
    pub fn remove_where(
        &self,
        unwanted: impl Fn(&str) -> bool,
        stop: impl Fn() -> bool,
    ) -> Result<()> {
        self.commit()?;
        self.reload_reader()?;
        let searcher = self.reader.searcher();
        for (segment, reader) in searcher.segment_readers().iter().enumerate() {
            for id in reader.doc_ids_alive() {
                if stop() {
                    return Ok(());
                }
                let address = tantivy::DocAddress::new(segment as u32, id);
                let doc: TantivyDocument = searcher.doc(address).map_err(AppError::Tantivy)?;
                if let Some(path) = doc.get_first(self.f_path).and_then(|v| v.as_str())
                    && unwanted(path)
                {
                    self.remove(path)?;
                }
            }
        }
        Ok(())
    }

    /// Whether `path` has a document: one added, or one not deleted as of the
    /// last commit.
    pub fn holds(&self, path: &str) -> Result<bool> {
        if self
            .unseen
            .lock()
            .map_err(|e| AppError::Index(e.to_string()))?
            .holds(path)
        {
            return Ok(true);
        }
        let term = tantivy::Term::from_field_text(self.f_path, path);
        let query = tantivy::query::TermQuery::new(term, Default::default());
        let found = self
            .reader
            .searcher()
            .search(&query, &tantivy::collector::Count)
            .map_err(AppError::Tantivy)?;
        Ok(found > 0)
    }

    /// Delete document(s) matching this path. Does NOT commit.
    pub fn remove(&self, path: &str) -> Result<()> {
        let term = tantivy::Term::from_field_text(self.f_path, path);
        let _path = self.lock_path(path)?;
        if !self.may_hold(path, &term)? {
            return Ok(());
        }
        let guard = self.writer_made()?;
        let w = guard
            .as_ref()
            .ok_or_else(|| AppError::Index("no index writer".into()))?;
        w.delete_term(term);
        self.dirty.store(true, std::sync::atomic::Ordering::Release);
        Ok(())
    }

    /// Whether a document for `path` may be in the index: added since the
    /// reader last reloaded, or found by it. A deleted document still
    /// counts, which only costs a delete.
    fn may_hold(&self, path: &str, term: &tantivy::Term) -> Result<bool> {
        if self
            .unseen
            .lock()
            .map_err(|e| AppError::Index(e.to_string()))?
            .holds(path)
        {
            return Ok(true);
        }
        let found = self
            .reader
            .searcher()
            .doc_freq(term)
            .map_err(AppError::Tantivy)?;
        Ok(found > 0)
    }

    /// Delete the documents of `dir` and everything under it. Does NOT
    /// commit. One query over the term dictionary, not a delete per path.
    pub fn remove_under(&self, dir: &str) -> Result<()> {
        let pattern = format!("{}([/\\\\].*)?", regex::escape(dir));
        let query = tantivy::query::RegexQuery::from_pattern(&pattern, self.f_path)
            .map_err(AppError::Tantivy)?;
        let empty = self
            .unseen
            .lock()
            .map_err(|e| AppError::Index(e.to_string()))?
            .is_empty()
            && self.reader.searcher().num_docs() == 0;
        if empty {
            return Ok(());
        }
        let guard = self.writer_made()?;
        let w = guard
            .as_ref()
            .ok_or_else(|| AppError::Index("no index writer".into()))?;
        w.delete_query(Box::new(query)).map_err(AppError::Tantivy)?;
        self.dirty.store(true, std::sync::atomic::Ordering::Release);
        Ok(())
    }

    /// The writer, made if this is the first change. Two threads keep up
    /// with content extraction, which is far slower than indexing its text.
    fn writer_made(&self) -> Result<RwLockReadGuard<'_, Option<IndexWriter>>> {
        let poisoned = |e: String| AppError::Index(e);
        {
            let w = self.writer.read().map_err(|e| poisoned(e.to_string()))?;
            if w.is_some() {
                return Ok(w);
            }
        }
        {
            let mut w = self.writer.write().map_err(|e| poisoned(e.to_string()))?;
            if w.is_none() {
                *w = Some(
                    self.index
                        .writer_with_num_threads(2, 128 * 1024 * 1024)
                        .map_err(AppError::Tantivy)?,
                );
            }
        }
        self.writer.read().map_err(|e| poisoned(e.to_string()))
    }

    fn lock_path(&self, path: &str) -> Result<std::sync::MutexGuard<'_, ()>> {
        use std::hash::{BuildHasher, BuildHasherDefault, DefaultHasher};
        let slot = BuildHasherDefault::<DefaultHasher>::default().hash_one(path) as usize;
        self.path_locks[slot % PATH_LOCKS]
            .lock()
            .map_err(|e| AppError::Index(e.to_string()))
    }

    /// Commits and reloads the reader if anything changed since the last
    /// commit; returns whether it did. An idle commit still rewrote the
    /// index metadata and synced it, 12 ms every interval for nothing.
    pub fn commit_if_changed(&self) -> Result<bool> {
        if !self.dirty.swap(false, std::sync::atomic::Ordering::AcqRel) {
            return Ok(false);
        }
        if let Err(e) = self.commit().and_then(|()| self.reload_reader()) {
            self.dirty.store(true, std::sync::atomic::Ordering::Release);
            return Err(e);
        }
        Ok(true)
    }

    /// Flush pending operations to disk.
    pub fn commit(&self) -> Result<()> {
        let mut w = self
            .writer
            .write()
            .map_err(|e| AppError::Index(e.to_string()))?;
        let Some(w) = w.as_mut() else {
            return Ok(());
        };
        w.commit().map_err(AppError::Tantivy)?;
        // Upserts wait for the writer, so nothing was added meanwhile.
        let mut unseen = self
            .unseen
            .lock()
            .map_err(|e| AppError::Index(e.to_string()))?;
        let added = std::mem::take(&mut unseen.added);
        unseen.committed.extend(added);
        Ok(())
    }

    /// Documents searches see, paths added that they do not see yet, and
    /// whether anything changed since the last commit.
    pub fn memory_report(&self) -> Result<(u64, usize, bool)> {
        let unseen = self
            .unseen
            .lock()
            .map_err(|e| AppError::Index(e.to_string()))?;
        Ok((
            self.reader.searcher().num_docs(),
            unseen.added.len() + unseen.committed.len(),
            self.dirty.load(std::sync::atomic::Ordering::Acquire),
        ))
    }

    /// Reload the reader so searches see the latest committed data.
    pub fn reload_reader(&self) -> Result<()> {
        // Holding the writer keeps a commit from landing between the reload
        // and forgetting what it made visible.
        let _w = self
            .writer
            .read()
            .map_err(|e| AppError::Index(e.to_string()))?;
        self.reader.reload().map_err(AppError::Tantivy)?;
        self.unseen
            .lock()
            .map_err(|e| AppError::Index(e.to_string()))?
            .committed
            .clear();
        Ok(())
    }

    /// Hands `take` the paths of the documents that match `query`, best first, a
    /// batch at a time (`first`, then four times as many), until it says it has
    /// enough or there are no more. No more than `cap` are handed over (0: no
    /// limit); returns whether that limit ended it.
    pub fn matching_paths(
        &self,
        query: &str,
        first: usize,
        cap: usize,
        take: &mut dyn FnMut(&[String]) -> bool,
    ) -> Result<bool> {
        // One searcher throughout, so that a later batch carries on from the last.
        let searcher = self.reader.searcher();
        let parser = QueryParser::for_index(&self.index, vec![self.f_name, self.f_content]);
        let parsed = parser
            .parse_query(query)
            .map_err(|e| AppError::Query(e.to_string()))?;

        let docs = usize::try_from(searcher.num_docs()).unwrap_or(usize::MAX);
        let end = if cap == 0 { docs } else { cap.min(docs) };
        let (mut done, mut upto) = (0, first.max(1).min(end));
        while done < end {
            let page = TopDocs::with_limit(upto - done)
                .and_offset(done)
                .order_by_score();
            let top = searcher.search(&parsed, &page).map_err(AppError::Tantivy)?;
            let mut paths = Vec::with_capacity(top.len());
            for (_, addr) in &top {
                let doc: TantivyDocument = searcher.doc(*addr).map_err(AppError::Tantivy)?;
                if let Some(path) = doc.get_first(self.f_path).and_then(|v| v.as_str()) {
                    paths.push(path.to_owned());
                }
            }
            if take(&paths) || top.len() < upto - done {
                return Ok(false);
            }
            done = upto;
            upto = upto.saturating_mul(4).min(end);
        }
        // Whether a match lies past the limit.
        if end == docs {
            return Ok(false);
        }
        let past = TopDocs::with_limit(1).and_offset(end).order_by_score();
        let past = searcher.search(&parsed, &past).map_err(AppError::Tantivy)?;
        Ok(!past.is_empty())
    }

    /// The first `limit` paths that match `query`, best first.
    #[cfg(test)]
    pub(crate) fn paths_matching(&self, query: &str, limit: usize) -> Vec<String> {
        let mut found = Vec::new();
        self.matching_paths(query, limit, limit, &mut |paths| {
            found.extend_from_slice(paths);
            true
        })
        .unwrap();
        found
    }
}

// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn make_store() -> TantivyStore {
        TantivyStore::new(Path::new(":memory:")).unwrap()
    }

    fn sample_record(path: &str) -> FileRecord {
        FileRecord {
            id: None,
            path: path.to_owned(),
            name: path.split('/').next_back().unwrap_or(path).to_owned(),
            extension: Some("rs".into()),
            size_bytes: 512,
            mtime: 1_000_000,
            ctime: 1_000_000,
            is_dir: false,
            is_hidden: false,
            is_symlink: false,
            attrib_bitmask: 0,
            content_indexed: true,
            tantivy_id: None,
            indexed_at: 1_000_000,
            archive_path: None,
        }
    }

    #[test]
    fn upsert_commit_search_finds_document() {
        let store = make_store();
        let rec = sample_record("/src/main.rs");
        store
            .upsert(&rec, Some("fn main() { println!(\"hello world\"); }"))
            .unwrap();
        store.commit().unwrap();
        store.reload_reader().unwrap();

        assert_eq!(store.paths_matching("hello", 10), ["/src/main.rs"]);
    }

    #[test]
    fn commit_if_changed_skips_an_idle_index() {
        let store = make_store();
        assert!(!store.commit_if_changed().unwrap());
        store.upsert(&sample_record("/a.rs"), Some("x")).unwrap();
        assert!(store.commit_if_changed().unwrap());
        assert!(!store.commit_if_changed().unwrap());
        store.remove("/a.rs").unwrap();
        assert!(store.commit_if_changed().unwrap());
    }

    #[test]
    fn what_the_settings_no_longer_want_is_removed_and_turned_away() {
        let store = make_store();
        // One committed, one not yet.
        store.upsert(&sample_record("/no/a"), Some("word")).unwrap();
        store.commit_if_changed().unwrap();
        store.upsert(&sample_record("/no/b"), Some("word")).unwrap();
        store
            .upsert(&sample_record("/yes/c"), Some("word"))
            .unwrap();
        store.set_allow(|p| !p.starts_with("/no/")).unwrap();
        store
            .remove_where(|p| p.starts_with("/no/"), || false)
            .unwrap();
        // A crawl that goes by the old settings.
        store.upsert(&sample_record("/no/d"), Some("word")).unwrap();
        store.commit_if_changed().unwrap();
        assert_eq!(store.paths_matching("word", 10), ["/yes/c"]);
        assert!(store.holds("/yes/c").unwrap() && !store.holds("/no/a").unwrap());
    }

    #[test]
    fn a_path_the_index_cannot_hold_queues_no_delete() {
        let store = make_store();
        store.remove("/never/indexed.rs").unwrap();
        store.remove_under("/never").unwrap();
        assert!(!store.commit_if_changed().unwrap());
    }

    #[test]
    fn no_writer_is_made_until_something_is_added() {
        let store = make_store();
        store.remove("/never/indexed.rs").unwrap();
        store.remove_under("/never").unwrap();
        store.commit().unwrap();
        assert!(store.writer.read().unwrap().is_none());
        store
            .upsert(&sample_record("/a/b.txt"), Some("hello"))
            .unwrap();
        assert!(store.writer.read().unwrap().is_some());
        assert!(store.commit_if_changed().unwrap());
    }

    #[test]
    fn a_path_added_and_not_yet_visible_is_still_removed() {
        let store = make_store();
        // Not committed.
        store
            .upsert(&sample_record("/a.rs"), Some("plumquartz"))
            .unwrap();
        store.remove("/a.rs").unwrap();
        // Committed, the reader not reloaded.
        store
            .upsert(&sample_record("/b.rs"), Some("plumquartz"))
            .unwrap();
        store.commit().unwrap();
        store.remove("/b.rs").unwrap();
        // Visible.
        store
            .upsert(&sample_record("/c.rs"), Some("plumquartz"))
            .unwrap();
        store.commit().unwrap();
        store.reload_reader().unwrap();
        store.remove("/c.rs").unwrap();
        store.commit().unwrap();
        store.reload_reader().unwrap();
        let hits = store.paths_matching("plumquartz", 10);
        assert!(hits.is_empty(), "{hits:?}");
    }

    #[test]
    fn concurrent_upserts_of_one_path_leave_one_document() {
        let store = make_store();
        let rec = sample_record("/src/race.rs");
        std::thread::scope(|scope| {
            for _ in 0..8 {
                scope.spawn(|| {
                    for _ in 0..50 {
                        store.upsert(&rec, Some("zebraquartz")).unwrap();
                    }
                });
            }
        });
        store.commit().unwrap();
        store.reload_reader().unwrap();
        let hits = store.paths_matching("zebraquartz", 100);
        assert_eq!(hits.len(), 1);
    }

    #[test]
    fn remove_under_takes_a_folder_and_nothing_beside_it() {
        let store = make_store();
        let dir = r"C:\w (1) #&-~[x]+";
        let paths = [
            dir.to_owned(),
            format!(r"{dir}\a.txt"),
            format!("{dir}/b.txt"),
            format!(r"{dir}\c.zip!/inner.txt"),
            format!("{dir}x/kept.txt"),
            r"C:\other\kept.txt".to_owned(),
        ];
        for p in &paths {
            store.upsert(&sample_record(p), Some("zebraword")).unwrap();
        }
        store.commit().unwrap();
        store.reload_reader().unwrap();

        store.remove_under(dir).unwrap();
        store.commit().unwrap();
        store.reload_reader().unwrap();

        let mut left = store.paths_matching("zebraword", 10);
        left.sort();
        assert_eq!(
            left,
            [r"C:\other\kept.txt".to_owned(), format!("{dir}x/kept.txt")]
        );
    }

    #[test]
    fn remove_then_search_returns_nothing() {
        let store = make_store();
        let rec = sample_record("/src/lib.rs");
        store
            .upsert(&rec, Some("pub fn add(a: i32, b: i32) -> i32 { a + b }"))
            .unwrap();
        store.commit().unwrap();
        store.reload_reader().unwrap();

        store.remove("/src/lib.rs").unwrap();
        store.commit().unwrap();
        store.reload_reader().unwrap();

        assert!(store.paths_matching("add", 10).is_empty());
    }
}
