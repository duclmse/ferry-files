//! Stale siblings: a file renamed away can leave its row with no event ever
//! telling (FSEvents loses a rename's old side), so each folder something
//! changed in has its indexed children checked on disk.
//!
//! On macOS that follows every batch, but for a folder that is slow to list:
//! one of 100,000 files took 1-2 s for each batch of changes in it. It rests
//! in proportion to what its last sweep cost, and a change meanwhile leaves a
//! sweep owed, done once the rest is over (`sweep_owed`). Elsewhere renames
//! are reported in full and this is only a backstop for lost notifications,
//! so each folder is swept at most once per `SWEEP_EVERY`.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

use tokio::sync::RwLock;

use super::{SLOW, is_hidden_name, remove_path};
use crate::config::Config;
use crate::indexer::exclusions::ExclusionEngine;
use crate::store::{FileStore, tantivy_store::TantivyStore};

const SWEEP_EVERY: Duration = Duration::from_secs(30);
/// Sweeps of one folder take at most about a twentieth of the time.
const REST: u32 = 20;
const LONGEST_REST: Duration = Duration::from_secs(60);
/// A sweep this short is done for every batch.
const CHEAP: Duration = Duration::from_millis(20);

static SWEEPS: LazyLock<Mutex<Sweeps>> =
    LazyLock::new(|| Mutex::new(Sweeps::new(cfg!(target_os = "macos"))));

/// When each folder may be swept again.
struct Sweeps {
    /// Whether every change needs a sweep, soon or late (macOS).
    needed: bool,
    /// When a folder was last swept, and how long it rests after.
    rests: HashMap<String, (Instant, Duration)>,
    owed: BTreeSet<String>,
}

impl Sweeps {
    fn new(needed: bool) -> Self {
        Self {
            needed,
            rests: HashMap::new(),
            owed: BTreeSet::new(),
        }
    }

    fn resting(&self, folder: &str, now: Instant) -> bool {
        self.rests
            .get(folder)
            .is_some_and(|(at, rest)| now.duration_since(*at) < *rest)
    }

    /// Whether a change in `folder` has it swept now.
    fn due(&mut self, folder: &str, now: Instant) -> bool {
        if self.resting(folder, now) {
            if self.needed {
                self.owed.insert(folder.to_owned());
            }
            return false;
        }
        self.owed.remove(folder);
        if !self.needed {
            self.rest(folder, SWEEP_EVERY, now);
        }
        true
    }

    fn swept(&mut self, folder: &str, cost: Duration, now: Instant) {
        if !self.needed {
            return;
        }
        if cost < CHEAP {
            self.rests.remove(folder);
        } else {
            self.rest(folder, (cost * REST).min(LONGEST_REST), now);
        }
    }

    fn rest(&mut self, folder: &str, rest: Duration, now: Instant) {
        if self.rests.len() > 4096 {
            self.rests
                .retain(|_, (at, rest)| now.duration_since(*at) < *rest);
        }
        self.rests.insert(folder.to_owned(), (now, rest));
    }

    /// Takes the folders owed a sweep whose rest is over.
    fn take_owed(&mut self, now: Instant) -> Vec<String> {
        let over: Vec<String> = self
            .owed
            .iter()
            .filter(|f| !self.resting(f, now))
            .cloned()
            .collect();
        for f in &over {
            self.owed.remove(f);
        }
        over
    }
}

/// Those of `folders`, just changed, to sweep now.
pub(super) fn due(folders: BTreeSet<String>) -> Vec<String> {
    let Ok(mut sweeps) = SWEEPS.lock() else {
        return folders.into_iter().collect();
    };
    let now = Instant::now();
    folders.into_iter().filter(|f| sweeps.due(f, now)).collect()
}

/// Counts `folders` as just swept, for a caller that has compared their
/// children with the index itself. Not on macOS, where each change needs one.
pub fn mark_swept<'a>(folders: impl IntoIterator<Item = &'a str>) {
    let Ok(mut sweeps) = SWEEPS.lock() else {
        return;
    };
    if sweeps.needed {
        return;
    }
    let now = Instant::now();
    for f in folders {
        sweeps.rest(f, SWEEP_EVERY, now);
    }
}

#[derive(Default)]
pub(super) struct Did {
    pub folders: usize,
    /// Children missing from their folder's listing, and so checked alone.
    pub checked: usize,
    pub gone: usize,
}

/// Checks the indexed children of `folders` on disk and removes the gone
/// ones. `only_listed` leaves alone a folder that can't be listed.
pub(super) fn sweep(
    folders: &[String],
    cfg: &Config,
    store: &FileStore,
    tantivy: &TantivyStore,
    only_listed: bool,
) -> Did {
    let mut did = Did::default();
    if folders.is_empty() {
        return did;
    }
    let unplugged = crate::disks_kept::unplugged(cfg);
    let start = Instant::now();
    // One pass over the index for every folder, not one each.
    let Ok(all) = store.children_of_many(folders) else {
        return did;
    };
    let asked = start.elapsed().as_secs_f64();
    let total: usize = all.values().map(|c| c.len() + 1).sum();
    for (folder, children) in all {
        let share = asked * (children.len() + 1) as f64 / total as f64;
        let start = Instant::now();
        let listing = std::fs::read_dir(&folder);
        if only_listed && listing.is_err() {
            continue;
        }
        did.folders += 1;
        // One listing of the folder answers for most children: a stat each
        // took seconds for a folder of 10,000 under load. Only one missing
        // from it is checked, in case it is spelled another way or the
        // listing failed.
        let listed: HashSet<std::ffi::OsString> = listing
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.file_name())
            .collect();
        for child in children {
            let named = Path::new(&child).file_name();
            if named.is_some_and(|n| listed.contains(n)) {
                continue;
            }
            if unplugged.touches(Path::new(&child)) {
                continue;
            }
            did.checked += 1;
            // A vanished child may be a folder; dropping only its row would
            // orphan its contents, which catch-up never finds again.
            if std::fs::symlink_metadata(&child).is_err() {
                remove_path(store, tantivy, &child);
                did.gone += 1;
            }
        }
        if let Ok(mut sweeps) = SWEEPS.lock() {
            let cost = start.elapsed() + Duration::from_secs_f64(share);
            sweeps.swept(&folder, cost, Instant::now());
        }
    }
    did
}

/// Whether some folder is owed a sweep, now or later.
pub fn sweeps_owed() -> bool {
    SWEEPS.lock().is_ok_and(|s| !s.owed.is_empty())
}

/// Sweeps the folders owed it whose rest is over. For the one consumer of
/// events, between batches.
pub async fn sweep_owed(
    config: Arc<RwLock<Config>>,
    store: Arc<FileStore>,
    tantivy: Arc<TantivyStore>,
) {
    let folders = match SWEEPS.lock() {
        Ok(mut sweeps) => sweeps.take_owed(Instant::now()),
        Err(_) => return,
    };
    if folders.is_empty() {
        return;
    }
    let cfg = config.read().await.clone();
    let done =
        tokio::task::spawn_blocking(move || sweep_later(folders, &cfg, &store, &tantivy)).await;
    if let Err(e) = done {
        tracing::warn!("sweep: {e}");
    }
}

/// Time has passed since the change: a disk unplugged meanwhile reads as
/// empty, and a folder may have been left out, so those are passed over.
fn sweep_later(folders: Vec<String>, cfg: &Config, store: &FileStore, tantivy: &TantivyStore) {
    let start = Instant::now();
    let Ok(excl) = ExclusionEngine::shared(cfg) else {
        return;
    };
    let book = crate::disk_book::book(&cfg.data_dir);
    let mut here: HashMap<&PathBuf, bool> = HashMap::new();
    let folders: Vec<String> = folders
        .into_iter()
        .filter(|f| {
            let path = Path::new(f);
            let root = cfg
                .watch_paths
                .iter()
                .filter(|r| path.starts_with(r))
                .max_by_key(|r| r.as_os_str().len());
            root.is_some_and(|r| *here.entry(r).or_insert_with(|| book.here(r)))
                && !excl.should_exclude(path, is_hidden_name(path))
        })
        .collect();
    let did = sweep(&folders, cfg, store, tantivy, true);
    let took = start.elapsed();
    if took > SLOW {
        tracing::info!(
            "swept {} folders changed before, {} entries gone, in {:.1}s",
            did.folders,
            did.gone,
            took.as_secs_f64()
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: Duration = Duration::from_millis(1);

    #[test]
    fn a_slow_folder_rests_and_is_owed_one_sweep() {
        let mut s = Sweeps::new(true);
        let t = Instant::now();
        assert!(s.due("/big", t));
        s.swept("/big", 500 * MS, t);
        assert!(!s.due("/big", t + 1000 * MS));
        assert!(!s.due("/big", t + 9000 * MS));
        assert!(s.take_owed(t + 9999 * MS).is_empty(), "still resting");
        assert_eq!(s.take_owed(t + 10_000 * MS), ["/big"]);
        assert!(s.take_owed(t + 10_000 * MS).is_empty(), "taken once");
        // A change once it has rested sweeps at once, and nothing is owed.
        s.swept("/big", 500 * MS, t);
        assert!(!s.due("/big", t + 1000 * MS));
        assert!(s.due("/big", t + 10_000 * MS));
        assert!(s.owed.is_empty());
    }

    #[test]
    fn a_quick_folder_is_swept_every_time_and_none_rests_past_a_minute() {
        let mut s = Sweeps::new(true);
        let t = Instant::now();
        s.swept("/small", 5 * MS, t);
        assert!(s.due("/small", t));
        s.swept("/huge", Duration::from_secs(30), t);
        assert!(!s.due("/huge", t + Duration::from_secs(59)));
        assert!(s.due("/huge", t + Duration::from_secs(60)));
    }

    #[test]
    fn where_renames_are_whole_a_sweep_is_never_owed() {
        let mut s = Sweeps::new(false);
        let t = Instant::now();
        assert!(s.due("/a", t));
        s.swept("/a", 5 * MS, t);
        assert!(!s.due("/a", t + Duration::from_secs(29)));
        assert!(s.owed.is_empty());
        assert!(s.due("/a", t + Duration::from_secs(30)));
    }
}
