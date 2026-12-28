//! Which folders of a Mac's watch paths FSEvents follows, so that a burst in
//! a folder the settings leave out can't fill its buffer.
//!
//! FSEvents drops everything when too much happens under the paths it
//! follows, and its own exclusion list is applied only after that buffer:
//! 30,000 files made in a left-out folder made it drop events 24 to 74 times
//! with `/` followed, and never with the folders around that one followed.
//! So each folder above a left-out one is *split*: the folders in it are
//! followed one by one, all but the left-out one, and what it holds directly
//! is read from disk every [`EVERY`].
//!
//! Only a folder named whole (`/private/var/folders/**`) can be left out this
//! way. `**/target/**` has no fixed place, so a burst there still counts.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs::Metadata;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::indexer::crawler::IndexEvent;

/// How often the split folders are read.
pub(super) const EVERY: Duration = Duration::from_secs(1);

/// Folders followed at most; a left-out folder that needs more stays in.
const FOLLOWED_MAX: usize = 500;

/// Entries of split folders read at most, each time.
const READ_MAX: usize = 4000;

/// What tells that an entry changed.
#[derive(Clone, PartialEq, Eq, Debug)]
struct Seen {
    dir: bool,
    /// Device and inode: another folder under the same name isn't the same.
    id: (u64, u64),
    size: u64,
    mode: u32,
    modified: (i64, i64),
    changed: (i64, i64),
}

impl Seen {
    fn of(m: &Metadata) -> Self {
        Self {
            dir: m.is_dir(),
            id: (m.dev(), m.ino()),
            size: m.size(),
            mode: m.mode(),
            modified: (m.mtime(), m.mtime_nsec()),
            changed: (m.ctime(), m.ctime_nsec()),
        }
    }
}

/// A split folder as it was read.
#[derive(Clone, PartialEq, Eq, Debug)]
struct Split {
    id: (u64, u64),
    entries: BTreeMap<PathBuf, Seen>,
}

#[derive(Default, Debug)]
pub(super) struct Parts {
    followed: BTreeSet<PathBuf>,
    split: BTreeMap<PathBuf, Split>,
}

/// What came of reading the parts again.
#[derive(Default)]
pub(super) struct Changes {
    pub(super) events: Vec<IndexEvent>,
    /// The folders to follow changed, so the stream must be opened again.
    pub(super) follow: bool,
    /// Which folders are split changed: what happened directly in them
    /// meanwhile may have been seen by neither side.
    pub(super) split: bool,
}

/// Reads `dir`, or `None` when it can't be split: unreadable, too big, or
/// gone, replaced or unmounted meanwhile, which must not read as all its
/// entries having been deleted.
fn read(dir: &Path) -> Option<Split> {
    let id = |dir: &Path| {
        let m = std::fs::metadata(dir).ok()?;
        m.is_dir().then(|| (m.dev(), m.ino()))
    };
    let before = id(dir)?;
    let mut paths = Vec::new();
    for entry in std::fs::read_dir(dir).ok()? {
        if paths.len() == READ_MAX {
            return None;
        }
        paths.push(entry.ok()?.path());
    }
    let mut entries = BTreeMap::new();
    for path in paths {
        match path.symlink_metadata() {
            Ok(m) => {
                // FSEvents takes its paths as text.
                if m.is_dir() && path.to_str().is_none() {
                    return None;
                }
                entries.insert(path, Seen::of(&m));
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return None,
        }
    }
    (id(dir)? == before).then_some(Split {
        id: before,
        entries,
    })
}

impl Parts {
    /// The parts of `roots` that keep the folders `left_out` out.
    pub(super) fn of(roots: &[PathBuf], left_out: &[PathBuf]) -> Self {
        let left_out: BTreeSet<&Path> = left_out.iter().map(PathBuf::as_path).collect();
        let mut cache: HashMap<PathBuf, Option<Split>> = HashMap::new();
        let mut out = Self::default();
        for root in roots {
            let mut split: BTreeSet<PathBuf> = BTreeSet::new();
            let mut followed = BTreeSet::from([root.clone()]);
            for folder in &left_out {
                let Some(chain) = above(folder, root, &left_out) else {
                    continue;
                };
                if chain.iter().all(|d| split.contains(*d)) || !can_split(&chain, &mut cache) {
                    continue;
                }
                let mut wider = split.clone();
                wider.extend(chain.iter().map(|d| d.to_path_buf()));
                let around: BTreeSet<PathBuf> = wider
                    .iter()
                    .filter_map(|d| cache.get(d)?.as_ref())
                    .flat_map(|s| &s.entries)
                    .filter(|(p, seen)| {
                        seen.dir && !wider.contains(*p) && !left_out.contains(p.as_path())
                    })
                    .map(|(p, _)| p.clone())
                    .collect();
                let entries: usize = wider
                    .iter()
                    .filter_map(|d| cache.get(d)?.as_ref())
                    .map(|s| s.entries.len())
                    .sum();
                if out.followed.len() + around.len() > FOLLOWED_MAX || entries > READ_MAX {
                    continue;
                }
                (split, followed) = (wider, around);
            }
            out.followed.extend(followed);
            for dir in split {
                if let Some(Some(read)) = cache.get(&dir) {
                    out.split.insert(dir, read.clone());
                }
            }
        }
        out
    }

    pub(super) fn followed(&self) -> Vec<PathBuf> {
        self.followed.iter().cloned().collect()
    }

    pub(super) fn split_count(&self) -> usize {
        self.split.len()
    }

    /// What changed from these parts to `next`, read later.
    pub(super) fn changes(&self, next: &Parts) -> Changes {
        let mut out = Changes {
            follow: self.followed != next.followed,
            split: self.split.len() != next.split.len(),
            ..Changes::default()
        };
        for (dir, now) in &next.split {
            let Some(before) = self.split.get(dir).filter(|b| b.id == now.id) else {
                // Followed whole until now. Each is read again; one that
                // went is found by the check of their folder that follows.
                out.split = true;
                out.events
                    .extend(now.entries.keys().cloned().map(IndexEvent::Modified));
                continue;
            };
            for (path, seen) in &now.entries {
                match before.entries.get(path) {
                    Some(b) if b == seen => {}
                    Some(b) => {
                        out.follow |= (b.dir || seen.dir) && b.id != seen.id;
                        out.events.push(if b.id == seen.id {
                            IndexEvent::Modified(path.clone())
                        } else {
                            IndexEvent::Created(path.clone())
                        });
                    }
                    None => out.events.push(IndexEvent::Created(path.clone())),
                }
            }
            for path in before.entries.keys() {
                if !now.entries.contains_key(path) {
                    out.events.push(IndexEvent::Deleted(path.clone()));
                }
            }
        }
        out
    }
}

/// The folders from `root` down to the one holding `folder`, which must be
/// split to leave it out. `None` when that isn't needed or wise.
fn above<'a>(folder: &'a Path, root: &Path, left_out: &BTreeSet<&Path>) -> Option<Vec<&'a Path>> {
    if folder == root || !folder.starts_with(root) {
        return None;
    }
    let up = || folder.ancestors().skip(1);
    if up().any(|a| left_out.contains(a)) {
        return None;
    }
    let mut chain: Vec<&Path> = up().take_while(|a| a.starts_with(root)).collect();
    // Asking about a volume whose server is gone waits for it, and this
    // thread carries every other change.
    if chain.contains(&Path::new("/Volumes")) {
        return None;
    }
    chain.reverse();
    Some(chain)
}

/// Whether each folder of `chain` can be read and holds the next by that very
/// name: one spelled in another case, or a link, would give its entries paths
/// the index doesn't have.
fn can_split(chain: &[&Path], cache: &mut HashMap<PathBuf, Option<Split>>) -> bool {
    chain.iter().enumerate().all(|(i, dir)| {
        let read = cache
            .entry(dir.to_path_buf())
            .or_insert_with(|| read(dir))
            .as_ref();
        read.is_some_and(|s| {
            chain
                .get(i + 1)
                .is_none_or(|next| s.entries.get(*next).is_some_and(|e| e.dir))
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree(dirs: &[&str]) -> (tempfile::TempDir, PathBuf) {
        let t = tempfile::tempdir().unwrap();
        let root = t.path().canonicalize().unwrap();
        for d in dirs {
            std::fs::create_dir_all(root.join(d)).unwrap();
        }
        (t, root)
    }

    fn names(parts: &Parts, root: &Path) -> Vec<String> {
        parts
            .followed
            .iter()
            .map(|p| p.strip_prefix(root).unwrap().display().to_string())
            .collect()
    }

    fn events(c: &Changes, root: &Path) -> Vec<String> {
        let mut v: Vec<String> = c
            .events
            .iter()
            .map(|e| format!("{e:?}").replace(&format!("{}/", root.display()), ""))
            .collect();
        v.sort();
        v
    }

    #[test]
    fn follows_the_folders_around_the_ones_left_out() {
        let (_t, root) = tree(&["a", "b/noise/deep", "b/c", "b/d", "other"]);
        std::fs::write(root.join("file"), b"x").unwrap();
        std::os::unix::fs::symlink(root.join("a"), root.join("link")).unwrap();
        let roots = [root.clone()];
        let none = Parts::of(&roots, &[]);
        assert_eq!(names(&none, &root), [""], "whole, with nothing left out");
        assert!(none.split.is_empty());

        let out = [
            root.join("b/noise"),
            root.join("b/noise/deep"),
            root.clone(),
        ];
        let parts = Parts::of(&roots, &out[..2]);
        assert_eq!(names(&parts, &root), ["a", "b/c", "b/d", "other"]);
        assert_eq!(parts.split.len(), 2);
        assert_eq!(names(&Parts::of(&roots, &out), &root), [""]);
    }

    #[test]
    fn a_folder_left_out_that_cannot_be_split_off_stays_in() {
        let (_t, root) = tree(&["a", "b"]);
        std::os::unix::fs::symlink(root.join("a"), root.join("link")).unwrap();
        let roots = [root.clone()];
        for l in ["link/x", "missing/x", "B/x"] {
            let parts = Parts::of(&roots, &[root.join(l)]);
            assert_eq!(names(&parts, &root), [""], "{l}");
        }
        // Not made yet, but its folder is: out from the moment it is.
        let parts = Parts::of(&roots, &[root.join("a/x")]);
        assert_eq!(names(&parts, &root), ["b"]);

        for i in 0..=FOLLOWED_MAX {
            std::fs::create_dir(root.join(format!("a/{i}"))).unwrap();
        }
        let parts = Parts::of(&roots, &[root.join("a/x"), root.join("noise")]);
        assert_eq!(names(&parts, &root), ["a", "b"], "too many beside a/x");
        assert!(above(Path::new("/Volumes/x"), Path::new("/"), &BTreeSet::new()).is_none());
    }

    #[test]
    fn what_a_split_folder_holds_directly_is_compared() {
        let (_t, root) = tree(&["noise", "goes", "stays"]);
        for f in ["changes", "leaves", "same"] {
            std::fs::write(root.join(f), b"x").unwrap();
        }
        let (roots, out) = ([root.clone()], [root.join("noise")]);
        let before = Parts::of(&roots, &out);
        let same = before.changes(&Parts::of(&roots, &out));
        assert!(same.events.is_empty() && !same.follow && !same.split);

        std::fs::write(root.join("changes"), b"longer").unwrap();
        std::fs::remove_file(root.join("leaves")).unwrap();
        std::fs::write(root.join("new"), b"x").unwrap();
        let files = Parts::of(&roots, &out);
        let c = before.changes(&files);
        assert_eq!(
            events(&c, &root),
            [
                "Created(\"new\")",
                "Deleted(\"leaves\")",
                "Modified(\"changes\")"
            ]
        );
        assert!(!c.follow && !c.split);

        std::fs::create_dir(root.join("made")).unwrap();
        std::fs::remove_dir(root.join("goes")).unwrap();
        let c = files.changes(&Parts::of(&roots, &out));
        assert_eq!(
            events(&c, &root),
            ["Created(\"made\")", "Deleted(\"goes\")"]
        );
        assert!(c.follow && !c.split);
    }

    #[test]
    fn a_watch_path_that_goes_away_is_not_emptied() {
        let (_t, root) = tree(&["w/noise", "w/a"]);
        let (w, away) = (root.join("w"), root.join("away"));
        let (roots, out) = ([w.clone()], [w.join("noise")]);
        let before = Parts::of(&roots, &out);
        std::fs::rename(&w, &away).unwrap();
        let gone = Parts::of(&roots, &out);
        let c = before.changes(&gone);
        assert!(c.events.is_empty() && c.follow && c.split);
        std::fs::rename(&away, &w).unwrap();
        let c = gone.changes(&Parts::of(&roots, &out));
        assert_eq!(events(&c, &w), ["Modified(\"a\")", "Modified(\"noise\")"]);

        // Another folder in its place, as when a disk is unmounted.
        std::fs::rename(&w, &away).unwrap();
        std::fs::create_dir(&w).unwrap();
        let c = before.changes(&Parts::of(&roots, &out));
        assert!(c.events.is_empty() && c.split);
    }
}
