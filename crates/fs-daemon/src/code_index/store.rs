//! The index on the disk, in `data_dir/code`: a Tantivy index with a document for each file
//! read, holding its path, what told it was unchanged, and its pieces. No text is kept.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use tantivy::collector::DocSetCollector;
use tantivy::indexer::IndexWriterOptions;
use tantivy::merge_policy::LogMergePolicy;
use tantivy::query::{BooleanQuery, Occur, Query, TermQuery};
use tantivy::schema::{
    FAST, Field, IndexRecordOption, STORED, STRING, Schema, TextFieldIndexing, TextOptions, Value,
};
use tantivy::tokenizer::{NgramTokenizer, TextAnalyzer};
use tantivy::{Index, IndexReader, IndexWriter, ReloadPolicy, Searcher, TantivyDocument, Term};

use super::walk::Stamp;
use crate::error::{AppError, Result};

/// The shape of the documents. An index of another shape, or whose text was cut into pieces by
/// other rules, is made anew.
const SHAPE: u32 = 1;
const TOKENIZER: &str = "pieces";
/// Holds what `format` gives.
const FORMAT: &str = "format";
/// What the writer may hold before it writes a segment out.
const WRITER_BYTES: usize = 40 << 20;

fn format() -> String {
    format!("{SHAPE} {}\n", fs_protocol::code::RULES)
}

/// A file as the index has it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Entry {
    /// Names its document among the matches of a search.
    pub id: u64,
    pub stamp: Stamp,
    /// Not text, so it has no pieces; kept so it isn't read again.
    pub binary: bool,
}

#[derive(Clone, Copy)]
struct Fields {
    path: Field,
    id: Field,
    meta: Field,
    pieces: Field,
}

fn schema() -> (Schema, Fields) {
    let mut s = Schema::builder();
    let path = s.add_text_field("path", STRING | STORED);
    let id = s.add_u64_field("id", FAST | STORED);
    let meta = s.add_bytes_field("meta", STORED);
    let how = TextFieldIndexing::default()
        .set_tokenizer(TOKENIZER)
        .set_index_option(IndexRecordOption::Basic)
        .set_fieldnorms(false);
    let pieces = s.add_text_field("pieces", TextOptions::default().set_indexing_options(how));
    (
        s.build(),
        Fields {
            path,
            id,
            meta,
            pieces,
        },
    )
}

const META: usize = 33;

fn pack(e: &Entry) -> [u8; META] {
    let mut out = [0; META];
    let numbers = [
        e.stamp.size,
        e.stamp.modified as u64,
        e.stamp.changed as u64,
        e.stamp.id,
    ];
    for (to, n) in out.as_chunks_mut::<8>().0.iter_mut().zip(numbers) {
        to.copy_from_slice(&n.to_le_bytes());
    }
    out[32] = u8::from(e.binary);
    out
}

fn unpack(id: u64, data: &[u8]) -> Option<Entry> {
    if data.len() != META {
        return None;
    }
    let mut numbers = [0u64; 4];
    for (n, from) in numbers.iter_mut().zip(data.as_chunks::<8>().0) {
        *n = u64::from_le_bytes(*from);
    }
    Some(Entry {
        id,
        stamp: Stamp {
            size: numbers[0],
            modified: numbers[1] as i64,
            changed: numbers[2] as i64,
            id: numbers[3],
        },
        binary: data[32] != 0,
    })
}

pub struct Store {
    fields: Fields,
    writer: IndexWriter,
    reader: IndexReader,
}

impl Store {
    /// The index in `dir`, with the files it holds. One that's damaged or of another format is
    /// deleted and made anew, which is no error.
    pub fn open(dir: &Path) -> Result<(Self, HashMap<PathBuf, Entry>)> {
        if std::fs::read_to_string(dir.join(FORMAT)).is_ok_and(|f| f == format()) {
            match Self::open_as_is(dir) {
                Ok(open) => return Ok(open),
                Err(e) => tracing::warn!("The code index is damaged, so it's made anew: {e}"),
            }
        }
        Self::delete(dir)?;
        std::fs::create_dir_all(dir)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            // The pieces say a lot about a file: the daemon's account only.
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
        }
        let (schema, _) = schema();
        Index::create_in_dir(dir, schema).map_err(AppError::Tantivy)?;
        std::fs::write(dir.join(FORMAT), format())?;
        Self::open_as_is(dir)
    }

    /// Whether the index in `dir` is still there. Told by the file only `open` writes, as Tantivy
    /// can put its own back into a folder that's being deleted.
    pub fn is_there(dir: &Path) -> bool {
        dir.join(FORMAT).exists()
    }

    /// Deletes the index. A writer just closed doesn't wait for its merges and clean-up, which
    /// may still make files in `dir` or hold them open, so it's tried for a while.
    pub fn delete(dir: &Path) -> Result<()> {
        let until = Instant::now() + Duration::from_secs(2);
        loop {
            match std::fs::remove_dir_all(dir) {
                Ok(()) => return Ok(()),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound && !dir.exists() => {
                    return Ok(());
                }
                Err(e) if Instant::now() >= until => return Err(e.into()),
                Err(_) => std::thread::sleep(Duration::from_millis(20)),
            }
        }
    }

    fn open_as_is(dir: &Path) -> Result<(Self, HashMap<PathBuf, Entry>)> {
        let index = Index::open_in_dir(dir).map_err(AppError::Tantivy)?;
        let (schema, fields) = schema();
        if index.schema() != schema {
            return Err(AppError::Index("another schema".into()));
        }
        let ngrams = NgramTokenizer::new(fs_protocol::code::PIECE, fs_protocol::code::PIECE, false)
            .map_err(AppError::Tantivy)?;
        index
            .tokenizers()
            .register(TOKENIZER, TextAnalyzer::from(ngrams));
        let options = IndexWriterOptions::builder()
            .num_worker_threads(1)
            .num_merge_threads(1)
            .memory_budget_per_thread(WRITER_BYTES)
            .build();
        let writer: IndexWriter = index
            .writer_with_options(options)
            .map_err(AppError::Tantivy)?;
        let mut merges = LogMergePolicy::default();
        // By default, deleted files would keep their place until something else merged.
        merges.set_del_docs_ratio_before_merge(0.3);
        writer.set_merge_policy(Box::new(merges));
        let reader = index
            .reader_builder()
            .reload_policy(ReloadPolicy::Manual)
            .try_into()
            .map_err(AppError::Tantivy)?;
        let store = Self {
            fields,
            writer,
            reader,
        };
        let held = store.load()?;
        Ok((store, held))
    }

    fn load(&self) -> Result<HashMap<PathBuf, Entry>> {
        let searcher = self.reader.searcher();
        let mut held = HashMap::new();
        for segment in searcher.segment_readers() {
            let docs = segment.get_store_reader(1)?;
            for n in segment.doc_ids_alive() {
                let doc: TantivyDocument = docs.get(n).map_err(AppError::Tantivy)?;
                let path = doc.get_first(self.fields.path).and_then(|v| v.as_str());
                let id = doc.get_first(self.fields.id).and_then(|v| v.as_u64());
                let entry = id.and_then(|id| {
                    let meta = doc.get_first(self.fields.meta)?.as_bytes()?;
                    unpack(id, meta)
                });
                match (path, entry) {
                    (Some(path), Some(entry)) => held.insert(PathBuf::from(path), entry),
                    _ => return Err(AppError::Index("a document without its parts".into())),
                };
            }
        }
        Ok(held)
    }

    /// Puts `path` in, in place of what the index had of it. `text` is folded
    /// (`fs_protocol::code::folded`); none for a binary file.
    pub fn put(&mut self, path: &str, entry: &Entry, text: Option<String>) -> Result<()> {
        self.remove(path);
        let mut doc = TantivyDocument::default();
        doc.add_text(self.fields.path, path);
        doc.add_u64(self.fields.id, entry.id);
        doc.add_bytes(self.fields.meta, &pack(entry));
        if let Some(text) = text {
            doc.add_field_value(self.fields.pieces, &tantivy::schema::OwnedValue::Str(text));
        }
        self.writer.add_document(doc).map_err(AppError::Tantivy)?;
        Ok(())
    }

    pub fn remove(&mut self, path: &str) {
        self.writer
            .delete_term(Term::from_field_text(self.fields.path, path));
    }

    /// Commits, and gives the searcher that sees what was committed.
    pub fn commit(&mut self) -> Result<Searcher> {
        self.writer.commit().map_err(AppError::Tantivy)?;
        self.reader.reload().map_err(AppError::Tantivy)?;
        Ok(self.searcher())
    }

    pub fn searcher(&self) -> Searcher {
        self.reader.searcher()
    }

    /// Merges everything into one segment, so that what was removed leaves the disk.
    pub fn compact(&mut self) -> Result<()> {
        let segments: Vec<_> = self
            .reader
            .searcher()
            .segment_readers()
            .iter()
            .map(|s| s.segment_id())
            .collect();
        if segments.is_empty() {
            return Ok(());
        }
        self.writer
            .merge(&segments)
            .wait()
            .map_err(AppError::Tantivy)?;
        self.writer
            .garbage_collect_files()
            .wait()
            .map_err(AppError::Tantivy)?;
        self.reader.reload().map_err(AppError::Tantivy)?;
        Ok(())
    }

    /// The ids of the files with every piece of `all_of` and, when `any_of` has any, every
    /// piece of at least one of its lists.
    pub fn matching(
        searcher: &Searcher,
        all_of: &[String],
        any_of: &[Vec<String>],
    ) -> Result<HashSet<u64>> {
        let (_, fields) = schema();
        let every = |pieces: &[String]| -> Box<dyn Query> {
            Box::new(BooleanQuery::new(
                pieces
                    .iter()
                    .map(|p| {
                        let term = Term::from_field_text(fields.pieces, p);
                        let one: Box<dyn Query> =
                            Box::new(TermQuery::new(term, IndexRecordOption::Basic));
                        (Occur::Must, one)
                    })
                    .collect(),
            ))
        };
        let mut must = Vec::new();
        if !all_of.is_empty() {
            must.push((Occur::Must, every(all_of)));
        }
        if !any_of.is_empty() {
            let alternatives = any_of.iter().map(|a| (Occur::Should, every(a))).collect();
            let one: Box<dyn Query> = Box::new(BooleanQuery::new(alternatives));
            must.push((Occur::Must, one));
        }
        let docs = searcher
            .search(&BooleanQuery::new(must), &DocSetCollector)
            .map_err(AppError::Tantivy)?;
        let ids = searcher
            .segment_readers()
            .iter()
            .map(|s| s.fast_fields().u64("id"))
            .collect::<tantivy::Result<Vec<_>>>()
            .map_err(AppError::Tantivy)?;
        Ok(docs
            .iter()
            .filter_map(|d| ids.get(d.segment_ord as usize)?.first(d.doc_id))
            .collect())
    }
}
