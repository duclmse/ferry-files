use std::fs::{Metadata, ReadDir};
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub mod archive;
pub mod content;
pub mod crawler;
pub mod disks;
pub mod exclusions;
pub mod file_lists;
pub mod mft;
pub mod priority;
pub mod tidy;

/// The walk settings every crawl and scan shares: hidden entries included,
/// no ignore files honoured, git's or `.ignore`, in the tree or above it: the
/// skip list is the only rule, as live events and the file table crawl know
/// no other. `git_global` and `git_exclude` default to on even with `git_ignore` off, so a user's
/// global gitignore hid matching files inside repositories, and each folder
/// cost a `.git` probe (15% of a walk over 83k entries).
///
/// Folders left out go in `filter_entry`: the parallel walk opens a folder
/// before its visitor sees it, and opening one macOS guards asks the user.
pub fn walk_builder(root: &Path) -> ignore::WalkBuilder {
    let mut wb = ignore::WalkBuilder::new(root);
    wb.hidden(false)
        .ignore(false)
        .parents(false)
        .git_ignore(false)
        .git_global(false)
        .git_exclude(false);
    wb
}

/// Whether a path (and whether its name is hidden) is left out of the index.
pub type Skip = Arc<dyn Fn(&Path, bool) -> bool + Send + Sync>;

/// `excl` as walks and catch-up ask it.
pub fn skip_of(excl: Arc<exclusions::ExclusionEngine>) -> Skip {
    Arc::new(move |p, hidden| excl.should_exclude(p, hidden))
}

/// Everything under a folder but what is left out, a folder before what is in
/// it, one folder open at a time. `ignore`'s serial walk opens a folder before
/// its filter is asked, which on macOS asks the user about the ones it guards.
pub struct PrunedWalk {
    skip: Skip,
    left: Vec<PathBuf>,
    listing: Option<ReadDir>,
}

impl PrunedWalk {
    /// `dir` itself is neither given nor asked about.
    pub fn new(dir: &Path, skip: Skip) -> Self {
        Self {
            skip,
            left: vec![dir.to_path_buf()],
            listing: None,
        }
    }
}

impl Iterator for PrunedWalk {
    /// A path and its own metadata: a link's, not its target's.
    type Item = (PathBuf, Metadata);

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            let Some(listing) = &mut self.listing else {
                self.listing = std::fs::read_dir(self.left.pop()?).ok();
                continue;
            };
            let Some(entry) = listing.next() else {
                self.listing = None;
                continue;
            };
            let Ok(entry) = entry else { continue };
            let path = entry.path();
            if (self.skip)(&path, crawler::is_hidden_name(&path)) {
                continue;
            }
            let Ok(meta) = entry.metadata() else { continue };
            if meta.is_dir() {
                self.left.push(path.clone());
            }
            return Some((path, meta));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pruned_walk_gives_folders_first_and_nothing_left_out() {
        let dir = tempfile::TempDir::new().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("a/b")).unwrap();
        std::fs::create_dir_all(root.join("out/deep")).unwrap();
        for f in ["a/1.txt", "a/b/2.txt", "out/3.txt", "out/deep/4.txt"] {
            std::fs::write(root.join(f), b"x").unwrap();
        }
        let asked = Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen = Arc::clone(&asked);
        let skip: Skip = Arc::new(move |p, _| {
            seen.lock().unwrap().push(p.to_path_buf());
            p.ends_with("out")
        });
        let found: Vec<PathBuf> = PrunedWalk::new(root, skip).map(|(p, _)| p).collect();
        let at = |p: &str| found.iter().position(|f| *f == root.join(p));
        assert_eq!(found.len(), 4, "{found:?}");
        assert!(at("a") < at("a/b") && at("a/b") < at("a/b/2.txt"));
        assert!(at("a/1.txt").is_some());
        // Never listed: nothing in it was even asked about.
        assert!(!asked.lock().unwrap().contains(&root.join("out/3.txt")));
    }
}
