use std::fs::File;
use std::io::{BufWriter, Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError, RwLock};

use super::state::{IndexState, MemoryPart};
use super::{FileRecord, MemoryStore, RecordView};
use super::{blocks, snapshot};
use crate::error::{AppError, Result};

// ---------------------------------------------------------------------------
// Binary snapshot format (docs/fs/reference/index-fsid-format.md). Saved as
// version 6 (`blocks`):
//   [4 bytes]  magic:          b"FSID"
//   [2 bytes]  version:        6u16 LE
//   [2 bytes]  0
//   [8 bytes]  usn_checkpoint: u64 LE
//   [8 bytes]  entries:        u64 LE
//   [8 bytes]  live entries:   u64 LE, those not removed
//   [8 bytes]  table offset:   u64 LE
//   [8 bytes]  table length:   u64 LE
//   [16 bytes] 0
//   then each part's blocks, then the table of them.
// Version 5 still loads:
//   [4 bytes]  magic, [2 bytes] 5u16, [8 bytes] usn_checkpoint,
//   [8 bytes]  raw_len, [8 bytes] data_len,
//   [data_len] one zstd frame holding `snapshot::Snapshot`.
// Another version is refused, and the index is crawled again.
// ---------------------------------------------------------------------------

const MAGIC: &[u8; 4] = b"FSID";
const V5: u16 = 5;
const V5_HEADER: usize = 4 + 2 + 8 + 8 + 8; // magic + version + checkpoint + raw_len + data_len
/// `compact_if_worth`: removed entries are dropped past one in this many.
const COMPACT_SHARE: usize = 50;
const COMPACT_AT_LEAST: usize = 4096;

fn le_u64(b: &[u8]) -> u64 {
    let mut a = [0u8; 8];
    a.copy_from_slice(&b[..8]);
    u64::from_le_bytes(a)
}

/// Like `read_exact`, but a short file is not an error: returns the bytes read.
fn read_up_to(r: &mut impl Read, buf: &mut [u8]) -> std::io::Result<usize> {
    let mut n = 0;
    while n < buf.len() {
        match r.read(&mut buf[n..])? {
            0 => break,
            k => n += k,
        }
    }
    Ok(n)
}

/// The snapshot's file name in `data_dir`.
pub const SNAPSHOT: &str = "index.fsid";

impl MemoryStore {
    /// Drops removed entries once they are more than `1 / COMPACT_SHARE` of
    /// the index (and at least `COMPACT_AT_LEAST`), as each save does; returns
    /// how many went. Left to the usual threshold, a quarter of the index, a
    /// whole disk's temporary files kept half a million dead entries that
    /// every pass over the index read and memory held: dropping them took
    /// 0.13 s and gave back a fifth of the store.
    pub fn compact_if_worth(&self) -> usize {
        let (dead, len) = {
            let st = self.read_state();
            (st.dead_and_wide().0, st.slots())
        };
        if dead < COMPACT_AT_LEAST || dead * COMPACT_SHARE < len {
            return 0;
        }
        self.compact_now()
    }

    /// See `IndexState::reserve`.
    pub fn reserve(&self, entries: usize, tail_bytes: usize) {
        self.write_state().reserve(entries, tail_bytes);
    }

    /// Done when a crawl ends: `adopt_orphans` and `trim`.
    pub fn trim(&self) {
        let mut st = self.write_state();
        let adopted = st.adopt_orphans();
        if adopted > 0 {
            tracing::debug!("memory store: {adopted} entries now extend their folder");
        }
        st.trim();
    }

    /// `FileStore::compact_now`.
    pub fn compact_now(&self) -> usize {
        let mut st = self.write_state();
        let before = st.dead_and_wide().0;
        if before > 0 {
            st.compact();
        }
        let dropped = before - st.dead_and_wide().0;
        st.trim();
        dropped
    }

    /// Where the store's memory goes, with its live entries, entries removed
    /// and not compacted away yet, and entries with a side row.
    pub fn memory_report(&self) -> (Vec<MemoryPart>, usize, usize, usize) {
        let st = self.read_state();
        let (dead, wide) = st.dead_and_wide();
        (st.memory_parts(), st.len(), dead, wide)
    }

    pub fn heap_summary(&self) -> String {
        self.read_state().heap_summary()
    }

    /// Create a new store, loading a snapshot from `data_dir/index.fsid` when one exists.
    /// An empty store that never reads a file, for tests.
    #[cfg(test)]
    pub fn empty() -> Self {
        Self {
            state: RwLock::new(IndexState::empty()),
            saved_revision: AtomicU64::new(0),
            saving: Mutex::new(()),
        }
    }

    pub fn new(data_dir: &Path) -> Result<Self> {
        let bin = data_dir.join(SNAPSHOT);
        let state = if bin.exists() {
            match Self::load_snapshot(&bin) {
                Ok(s) => {
                    tracing::info!("memory store: loaded {}", bin.display());
                    tracing::info!("memory store: {}", s.heap_summary());
                    s
                }
                Err(e) => {
                    tracing::warn!("memory store: snapshot load failed ({e}), starting empty");
                    IndexState::empty()
                }
            }
        } else {
            IndexState::empty()
        };
        Ok(Self {
            state: RwLock::new(state),
            saved_revision: AtomicU64::new(0),
            saving: Mutex::new(()),
        })
    }

    /// Reads the index file at `path` as a start would, and returns how
    /// many entries it holds; an error says what is wrong with it.
    pub fn check_snapshot(path: &Path) -> Result<usize> {
        Self::load_snapshot(path).map(|s| s.len())
    }

    fn load_snapshot(path: &Path) -> Result<IndexState> {
        let mut file = File::open(path).map_err(AppError::Io)?;
        let file_len = file.metadata().map_err(AppError::Io)?.len();
        let mut header = [0u8; blocks::HEADER];
        let got = read_up_to(&mut file, &mut header).map_err(AppError::Io)?;
        if got < 6 || &header[..4] != MAGIC {
            return Err(AppError::Index("corrupt snapshot: bad magic".into()));
        }
        let version = u16::from_le_bytes([header[4], header[5]]);
        let corrupt = |e: String| AppError::Index(format!("corrupt snapshot: {e}"));
        let decode = |e: std::io::Error| AppError::Index(format!("snapshot decode: {e}"));
        if version == blocks::VERSION {
            if got < blocks::HEADER {
                return Err(AppError::Index("corrupt snapshot: header too short".into()));
            }
            let usn_checkpoint = le_u64(&header[8..16]);
            let (snap, beside) = blocks::read(&mut file, &header).map_err(decode)?;
            return IndexState::from_snapshot(snap, beside, usn_checkpoint).map_err(corrupt);
        }
        if version != V5 {
            return Err(AppError::Index(format!(
                "unsupported index version {version}"
            )));
        }
        if got < V5_HEADER {
            return Err(AppError::Index("corrupt snapshot: header too short".into()));
        }
        let usn_checkpoint = le_u64(&header[6..14]);
        let raw_len = le_u64(&header[V5_HEADER - 16..V5_HEADER - 8]);
        let data_len = le_u64(&header[V5_HEADER - 8..V5_HEADER]);
        if file_len - (V5_HEADER as u64) < data_len {
            return Err(AppError::Index("corrupt snapshot: truncated data".into()));
        }
        file.seek(SeekFrom::Start(V5_HEADER as u64))
            .map_err(AppError::Io)?;
        let (snap, beside) = read_compressed(file.take(data_len), raw_len).map_err(decode)?;
        IndexState::from_snapshot(snap, beside, usn_checkpoint).map_err(corrupt)
    }

    /// Serialize the index to `data_dir/index.fsid` in version 6.
    pub fn flush_to_disk(&self, data_dir: &Path) -> Result<()> {
        let _saving = self.saving.lock().unwrap_or_else(PoisonError::into_inner);
        // Write-then-rename so a crash mid-write keeps the previous snapshot.
        let path = data_dir.join(SNAPSHOT);
        let tmp = data_dir.join(format!("{SNAPSHOT}.tmp"));
        // The read lock holds up every change to the index while it is held,
        // so only a copy is made under it, and encoded once it is let go.
        let (saved, revision, entries, checkpoint) = {
            let state = self.read_state();
            (
                state.copy_for_save(),
                state.revision(),
                state.len(),
                state.usn_checkpoint,
            )
        };
        let encode = || -> std::io::Result<()> {
            let mut w = BufWriter::with_capacity(1 << 20, File::create(&tmp)?);
            // Patched once the parts are out.
            w.write_all(&[0u8; blocks::HEADER])?;
            let [count, live, table_at, table_len] = blocks::write(&mut w, &saved.to_snapshot())?;
            let mut file = w.into_inner().map_err(|e| e.into_error())?;
            let mut head = [0u8; blocks::HEADER];
            head[..4].copy_from_slice(MAGIC);
            head[4..6].copy_from_slice(&blocks::VERSION.to_le_bytes());
            for (k, v) in [checkpoint, count, live, table_at, table_len]
                .iter()
                .enumerate()
            {
                head[8 + 8 * k..16 + 8 * k].copy_from_slice(&v.to_le_bytes());
            }
            file.seek(SeekFrom::Start(0))?;
            file.write_all(&head)?;
            // As large as the index, so not kept through the fsync.
            drop(saved);
            file.sync_all()
        };
        encode().map_err(AppError::Io)?;
        std::fs::rename(&tmp, &path).map_err(AppError::Io)?;
        self.saved_revision.store(revision, Ordering::Release);
        tracing::info!(
            "memory store: flushed {entries} records (checkpoint={checkpoint}) to {}",
            path.display(),
        );
        Ok(())
    }

    /// Saves only if an entry changed since the last save. Metadata alone
    /// does not count: the change-log position moves every minute even on an
    /// idle tree, and an older position only means replaying an empty range.
    /// Entry changes since the last save (each change counted once).
    pub fn changes_since_save(&self) -> u64 {
        let current = self.read_state().revision();
        current.abs_diff(self.saved_revision.load(Ordering::Acquire))
    }

    pub fn flush_if_changed(&self, data_dir: &Path) -> Result<bool> {
        let current = self.read_state().revision();
        if current == self.saved_revision.load(Ordering::Acquire) {
            return Ok(false);
        }
        self.flush_to_disk(data_dir)?;
        Ok(true)
    }

    pub fn get_usn_checkpoint(&self) -> u64 {
        self.read_state().usn_checkpoint
    }

    pub fn set_usn_checkpoint(&self, checkpoint: u64) {
        self.write_state().usn_checkpoint = checkpoint;
    }

    // -----------------------------------------------------------------------
    // Upsert / delete
    // -----------------------------------------------------------------------

    pub fn upsert_file(&self, record: &FileRecord) {
        self.write_state().upsert(record);
    }

    pub fn remove_file(&self, path: &str) -> bool {
        self.write_state().remove(path)
    }

    fn remove_where(
        state: &mut IndexState,
        pred: impl Fn(&super::state::EntryRef<'_>) -> bool,
    ) -> usize {
        let hits: Vec<u32> = state
            .iter()
            .filter(|e| pred(e))
            .map(|e| e.index())
            .collect();
        for &i in &hits {
            state.remove_at(i);
        }
        state.maybe_compact();
        hits.len()
    }

    /// Removes `path` and, if it is a folder, everything under it, found by
    /// following the folder's links rather than reading every entry; returns
    /// how many entries went and whether `path` was a folder, or `None` if it
    /// was not indexed. No path is spelled out: a folder of half a million
    /// entries made as many strings.
    pub fn remove_tree(&self, path: &str) -> Option<(usize, bool)> {
        let mut state = self.write_state();
        let top = state.find(path)?;
        let dir = state.view(top).is_dir();
        let mut hits = if dir {
            state.descendants(path)
        } else {
            Vec::new()
        };
        hits.push(top);
        for &i in &hits {
            state.remove_at(i);
        }
        state.maybe_compact();
        Some((hits.len(), dir))
    }

    pub fn remove_directory(&self, path: &str) -> usize {
        let mut state = self.write_state();
        let hits = state.descendants(path);
        for &i in &hits {
            state.remove_at(i);
        }
        state.maybe_compact();
        hits.len()
    }

    /// `tag`, when set, stamps every row with the current crawl's generation:
    /// without it,
    /// `remove_stale_for_root`'s untagged-means-stale rule deletes archive
    /// entries right after the walk that just inserted them finishes.
    pub fn upsert_archive_batch(&self, records: &[FileRecord], tag: Option<(&str, i64)>) {
        let mut state = self.write_state();
        let generation = tag.map(|(_, g)| state.short_generation(g));
        for r in records {
            let i = state.upsert(r);
            if let Some(generation) = generation {
                state.set_generation(i, generation);
            }
        }
    }

    // -----------------------------------------------------------------------
    // Crawl generation
    // -----------------------------------------------------------------------

    pub fn begin_crawl_generation(&self) -> i64 {
        let mut state = self.write_state();
        state.begin_generation()
    }

    /// The watch root is not stored per entry: stale removal selects entries
    /// by path prefix, so only the generation is needed.
    pub fn batch_upsert_crawl(&self, batch: &[(FileRecord, String)], generation: i64) {
        let mut state = self.write_state();
        let generation = state.short_generation(generation);
        let mut hint = super::state::ParentHint::default();
        for (record, _watch_root) in batch {
            let i = state.upsert_with(record, &mut hint);
            state.set_generation(i, generation);
        }
    }

    /// The memory store sweeps by path, so only the generation changes.
    pub fn retag_under(&self, dir: &str, generation: i64) -> usize {
        let mut state = self.write_state();
        let generation = state.short_generation(generation);
        let hits: Vec<u32> = state
            .iter()
            .filter(|e| e.under(dir).is_some() || e.path_is(dir))
            .map(|e| e.index())
            .collect();
        for &i in &hits {
            state.set_generation(i, generation);
        }
        hits.len()
    }

    pub fn remove_stale_for_root(&self, watch_root: &str, generation: i64) -> usize {
        // One lock for both: a crawl beginning in between can change what the
        // entries' generations count from.
        let mut state = self.write_state();
        let generation = state.short_generation(generation);
        Self::remove_where(&mut state, |e| {
            (e.generation() == 0 || e.generation() < generation)
                && (e.under(watch_root).is_some() || e.path_is(watch_root))
        })
    }

    pub fn remove_archive_entries(&self, archive_path: &str) -> usize {
        // Run for each archive crawled: reading every entry to find its own
        // held the write lock for half a second a time on a whole disk, with
        // searches and file changes waiting behind it.
        let mut state = self.write_state();
        let hits = state.archive_members(archive_path);
        for &i in &hits {
            state.remove_at(i);
        }
        state.maybe_compact();
        hits.len()
    }

    // -----------------------------------------------------------------------
    // Queries
    // -----------------------------------------------------------------------

    pub fn get_by_path(&self, path: &str) -> Result<Option<FileRecord>> {
        let state = self.read_state();
        Ok(state.find(path).map(|i| state.view(i).to_record()))
    }

    pub fn total_files(&self) -> i64 {
        let state = self.read_state();
        state.iter().filter(|e| !e.is_archive()).count() as i64
    }

    /// Real (not archive) files and folders.
    pub fn entry_counts(&self) -> (u64, u64) {
        let state = self.read_state();
        state
            .iter()
            .filter(|e| !e.is_archive())
            .fold(
                (0, 0),
                |(f, d), e| if e.is_dir() { (f, d + 1) } else { (f + 1, d) },
            )
    }

    pub fn total_archive_entries(&self) -> i64 {
        let state = self.read_state();
        state.iter().filter(|e| e.is_archive()).count() as i64
    }

    // -----------------------------------------------------------------------
    // Metadata (key-value)
    // -----------------------------------------------------------------------

    pub fn get_meta(&self, key: &str) -> Option<String> {
        self.read_state().meta.get(key).cloned()
    }

    pub fn set_meta(&self, key: &str, value: &str) {
        self.write_state()
            .meta
            .insert(key.to_owned(), value.to_owned());
    }
}

/// Decompresses on a second thread while this one decodes: each took about
/// 85 ms of a 270 ms load at 2M entries, one after the other.
fn read_compressed(
    compressed: impl Read + Send,
    raw_len: u64,
) -> std::io::Result<snapshot::Packed> {
    use std::sync::mpsc;
    const CHUNK: u64 = 1 << 20;
    let mut decoder = zstd::Decoder::new(compressed)?;
    // A few chunks ahead is enough to keep both threads busy.
    let (tx, rx) = mpsc::sync_channel::<std::io::Result<Vec<u8>>>(4);
    std::thread::scope(|scope| {
        scope.spawn(move || {
            loop {
                let mut chunk = Vec::with_capacity(CHUNK as usize);
                match (&mut decoder).take(CHUNK).read_to_end(&mut chunk) {
                    Ok(0) => return,
                    Ok(_) => {
                        if tx.send(Ok(chunk)).is_err() {
                            return;
                        }
                    }
                    Err(e) => {
                        let _ = tx.send(Err(e));
                        return;
                    }
                }
            }
        });
        let body = ChunkReader {
            rx,
            chunk: Vec::new(),
            pos: 0,
        };
        // `read` consumes `body`, receiver included, so a decode error also
        // ends the decompressing thread's next send before the scope joins.
        snapshot::read_packed(body, raw_len)
    })
}

/// Reads the chunks `read_compressed` sends, in order; the sender hanging up
/// is the end of the data.
struct ChunkReader {
    rx: std::sync::mpsc::Receiver<std::io::Result<Vec<u8>>>,
    chunk: Vec<u8>,
    pos: usize,
}

impl Read for ChunkReader {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        while self.pos == self.chunk.len() {
            match self.rx.recv() {
                Ok(Ok(chunk)) => (self.chunk, self.pos) = (chunk, 0),
                Ok(Err(e)) => return Err(e),
                Err(_) => return Ok(0),
            }
        }
        let n = out.len().min(self.chunk.len() - self.pos);
        out[..n].copy_from_slice(&self.chunk[self.pos..self.pos + n]);
        self.pos += n;
        Ok(n)
    }
}
