//! In-memory file-metadata store with binary snapshot persistence.
//!
//! Layout: entries are fixed-size records holding a parent entry number and
//! the path's tail (the last component, stored once in a shared string
//! arena), so a full path is rebuilt by walking the parent chain. Names are
//! slices of the tail, and the path index is a hash table of entry numbers.
//! Snapshots (`index.fsid`) hold those arrays plus the key-value metadata, so a
//! restart reloads the index without rebuilding strings or re-crawling.
//!
//! This store is single-writer: all mutating methods take an exclusive lock.
//! Use the SQLite store when you need concurrent writers.

use std::sync::atomic::AtomicU64;
use std::sync::{Mutex, RwLock};
use std::time::{Duration, Instant};

use super::{
    CmpOp, DupeKind, FileRecord, FuzzyKeep, FuzzyRank, MetaFilters, RecordView, RowKeep, Sort,
    SortKey, SqlCondition,
};

mod crud;
mod matching;
mod name_filter;
mod search;
mod snapshot;
mod sort;
mod state;
#[cfg(test)]
mod tests;

pub use crud::{snapshot_path, OLD_SNAPSHOT, SNAPSHOT};
use state::IndexState;
pub use state::MemoryPart;

// ---------------------------------------------------------------------------

pub struct MemoryStore {
    state: RwLock<IndexState>,
    /// `IndexState::revision` of the last save.
    saved_revision: AtomicU64,
    /// Saves share one temporary file, so they must not overlap.
    saving: Mutex<()>,
}

impl MemoryStore {
    // A poisoned lock means a writer panicked mid-call; every mutation on
    // IndexState leaves it structurally valid between statements, so keep
    // serving rather than turning one panic into a panic on every request.
    #[track_caller]
    fn read_state(&self) -> Timed<std::sync::RwLockReadGuard<'_, IndexState>> {
        let start = Instant::now();
        let guard = self
            .state
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        Timed::new(guard, start, "read")
    }

    #[track_caller]
    fn write_state(&self) -> Timed<std::sync::RwLockWriteGuard<'_, IndexState>> {
        let start = Instant::now();
        let guard = self
            .state
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        Timed::new(guard, start, "write")
    }
}

/// Waits for, or holds of, the store's lock longer than this are logged
/// with the code that took it: one writer at a time means a long read holds
/// up every change, and a long write every search.
const SLOW_LOCK: Duration = Duration::from_millis(500);

thread_local! {
    /// Time this thread has spent waiting for the store's lock, for `lock_wait`.
    static LOCK_WAIT: std::cell::Cell<Duration> = const { std::cell::Cell::new(Duration::ZERO) };
}

/// How long this thread has waited for the store's lock in all: a caller
/// reads it before and after some work to learn how much of that work was
/// waiting.
pub fn lock_wait() -> Duration {
    LOCK_WAIT.with(std::cell::Cell::get)
}

/// A lock guard that logs a long wait for it, and a long hold when dropped.
struct Timed<G> {
    guard: G,
    taken: Instant,
    kind: &'static str,
    at: &'static std::panic::Location<'static>,
}

impl<G> Timed<G> {
    #[track_caller]
    fn new(guard: G, start: Instant, kind: &'static str) -> Self {
        let taken = Instant::now();
        let waited = taken - start;
        LOCK_WAIT.with(|w| w.set(w.get() + waited));
        let at = std::panic::Location::caller();
        if waited > SLOW_LOCK {
            tracing::info!(
                "memory store: waited {:.1}s for the {kind} lock at {}:{}",
                waited.as_secs_f64(),
                at.file(),
                at.line()
            );
        }
        Timed {
            guard,
            taken,
            kind,
            at,
        }
    }
}

impl<G> Drop for Timed<G> {
    fn drop(&mut self) {
        let held = self.taken.elapsed();
        if held > SLOW_LOCK {
            tracing::info!(
                "memory store: held the {} lock {:.1}s at {}:{}",
                self.kind,
                held.as_secs_f64(),
                self.at.file(),
                self.at.line()
            );
        }
    }
}

impl<G: std::ops::Deref> std::ops::Deref for Timed<G> {
    type Target = G::Target;
    fn deref(&self) -> &G::Target {
        &self.guard
    }
}

impl<G: std::ops::DerefMut> std::ops::DerefMut for Timed<G> {
    fn deref_mut(&mut self) -> &mut G::Target {
        &mut self.guard
    }
}
