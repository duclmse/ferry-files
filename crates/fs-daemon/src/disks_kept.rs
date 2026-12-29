//! External disks inside a watch path (`/Volumes/Photos` with `/` watched),
//! whose entries stay while they're unplugged (`[disks] keep_unplugged`), as
//! those of a disk that is a watch path itself do. A crawl still removes the
//! entries of every other file that is gone.
//!
//! Only disks seen mounted by `daemon/disks.rs` count, kept in
//! `data_dir/disks_kept`: an installer's image or a server's share that was
//! mounted once would otherwise stay in the index for good. They have a list
//! of their own, as `disk_book`'s says which disks not to add again.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};

use crate::config::Config;

const FILE: &str = "disks_kept";

#[derive(Debug, Clone, PartialEq, Eq)]
struct Kept {
    path: PathBuf,
    /// Its volume's identity (`disk_book::volume_id`).
    id: Option<String>,
    /// Unplugged when last looked at. Kept in the file, so that one that comes
    /// back while fsd is stopped is read again too.
    away: bool,
}

/// What the index has to be told after a look at the disks.
#[derive(Debug, PartialEq, Eq)]
pub enum Change {
    /// A disk is back, or another took its place: files may have come and
    /// gone elsewhere, so it is read again.
    Back(PathBuf),
    /// A disk kept here is mounted elsewhere now, and indexed there.
    Moved(PathBuf),
}

pub struct KeptDisks {
    file: PathBuf,
    disks: Mutex<Vec<Kept>>,
}

static LISTS: LazyLock<Mutex<HashMap<PathBuf, Arc<KeptDisks>>>> = LazyLock::new(Default::default);

/// The list of the daemon whose data folder is `data_dir`, read from its file
/// the first time.
pub fn list(data_dir: &Path) -> Arc<KeptDisks> {
    let mut lists = LISTS.lock().unwrap_or_else(|e| e.into_inner());
    Arc::clone(lists.entry(data_dir.to_path_buf()).or_insert_with(|| {
        let file = data_dir.join(FILE);
        let disks = read(&file);
        Arc::new(KeptDisks {
            file,
            disks: Mutex::new(disks),
        })
    }))
}

/// The disks unplugged now whose entries stay: none with `keep_unplugged`
/// off. No disk is asked, only the mount table.
pub fn unplugged(cfg: &Config) -> Unplugged {
    if !cfg.disks.keep_unplugged {
        return Unplugged::default();
    }
    let known: Vec<PathBuf> = {
        let list = list(&cfg.data_dir);
        let disks = list.lock();
        disks.iter().map(|d| d.path.clone()).collect()
    };
    if known.is_empty() {
        return Unplugged::default();
    }
    let mounted = mount_points();
    Unplugged(known.into_iter().filter(|d| !mounted.contains(d)).collect())
}

#[derive(Debug, Default)]
pub struct Unplugged(Vec<PathBuf>);

impl Unplugged {
    pub fn disks(&self) -> &[PathBuf] {
        &self.0
    }

    /// Whether `path` is an unplugged disk or on one.
    pub fn holds(&self, path: &Path) -> bool {
        self.0.iter().any(|d| path.starts_with(d))
    }

    /// Whether removing `path` would take an unplugged disk's entries along.
    /// The folder a disk mounts in can go with it (`/run/media/me`).
    pub fn touches(&self, path: &Path) -> bool {
        self.0
            .iter()
            .any(|d| path.starts_with(d) || d.starts_with(path))
    }
}

impl KeptDisks {
    /// Brings the list up to date with `found`, the external disks mounted
    /// now with their identities, and `mounted`, every mount point.
    pub fn look(
        &self,
        found: &[(PathBuf, Option<String>)],
        mounted: &[PathBuf],
        roots: &[PathBuf],
    ) -> std::io::Result<Vec<Change>> {
        let mut disks = self.lock();
        let before = disks.clone();
        let changes = update(&mut disks, found, mounted, roots);
        if *disks != before
            && let Err(e) = write(&self.file, &disks)
        {
            // Told again at the next look.
            *disks = before;
            return Err(e);
        }
        Ok(changes)
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Vec<Kept>> {
        self.disks.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// Whether `disk` is inside a watch path, and not one itself: those are
/// offline watch paths when unplugged (`daemon/watch_paths.rs`).
fn inside(disk: &Path, roots: &[PathBuf]) -> bool {
    !roots.iter().any(|r| r == disk) && roots.iter().any(|r| disk.starts_with(r))
}

fn update(
    kept: &mut Vec<Kept>,
    found: &[(PathBuf, Option<String>)],
    mounted: &[PathBuf],
    roots: &[PathBuf],
) -> Vec<Change> {
    let mut changes = Vec::new();
    kept.retain(|k| inside(&k.path, roots));
    kept.retain_mut(|k| {
        if mounted.contains(&k.path) {
            return true;
        }
        // Another place that isn't indexed doesn't make up for this one's
        // entries.
        let moved = k.id.is_some()
            && found
                .iter()
                .any(|(at, id)| *id == k.id && roots.iter().any(|r| at.starts_with(r)));
        if moved {
            changes.push(Change::Moved(k.path.clone()));
        }
        k.away = true;
        !moved
    });
    for (at, id) in found.iter().filter(|(at, _)| inside(at, roots)) {
        let Some(k) = kept.iter_mut().find(|k| k.path == *at) else {
            // Met for the first time: its arrival has it read already.
            kept.push(Kept {
                path: at.clone(),
                id: id.clone(),
                away: false,
            });
            continue;
        };
        let another = k.id.is_some() && k.id != *id;
        if k.away || another {
            changes.push(Change::Back(at.clone()));
        }
        k.away = false;
        k.id = id.clone();
    }
    changes
}

/// A line per disk: its path, its identity (or nothing) and whether it's
/// away, with tabs between.
fn read(file: &Path) -> Vec<Kept> {
    std::fs::read_to_string(file)
        .map(|t| {
            t.lines()
                .filter_map(|l| {
                    // From the end: a path may have a tab in it.
                    let mut f = l.rsplitn(3, '\t');
                    let (away, id, path) = (f.next()?, f.next()?, f.next()?);
                    Some(Kept {
                        path: PathBuf::from(path),
                        id: Some(id.to_owned()).filter(|i| !i.is_empty()),
                        away: away == "away",
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

fn write(file: &Path, disks: &[Kept]) -> std::io::Result<()> {
    let mut text = String::new();
    for d in disks {
        text.push_str(&d.path.to_string_lossy());
        text.push('\t');
        text.push_str(d.id.as_deref().unwrap_or_default());
        text.push('\t');
        text.push_str(if d.away { "away" } else { "here" });
        text.push('\n');
    }
    std::fs::write(file, text)
}

/// Where volumes are mounted now, from what the kernel holds. None on
/// Windows, where a drive letter is never inside a watch path.
pub fn mount_points() -> Vec<PathBuf> {
    #[cfg(target_os = "linux")]
    {
        std::fs::read_to_string("/proc/self/mounts")
            .map(|t| {
                t.lines()
                    .filter_map(|l| l.split(' ').nth(1))
                    .map(|at| PathBuf::from(crate::disk_book::unescape_mount(at)))
                    .collect()
            })
            .unwrap_or_default()
    }
    #[cfg(not(target_os = "linux"))]
    {
        crate::indexer::exclusions::mount_points()
    }
}

/// Has the disk at `path` be on the list, for tests of what follows from it.
#[cfg(test)]
pub(crate) fn keep_for_test(data_dir: &Path, path: &Path) {
    list(data_dir).lock().push(Kept {
        path: path.to_path_buf(),
        id: None,
        away: true,
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> PathBuf {
        PathBuf::from(s)
    }

    fn at(list: &[(&str, &str)]) -> Vec<(PathBuf, Option<String>)> {
        list.iter()
            .map(|(d, id)| (p(d), Some((*id).to_owned())))
            .collect()
    }

    fn kept(path: &str, id: &str, away: bool) -> Kept {
        Kept {
            path: p(path),
            id: Some(id.into()),
            away,
        }
    }

    #[test]
    fn a_disk_inside_a_watch_path_is_kept_and_read_again_when_back() {
        let roots = [p("/")];
        let photos = at(&[("/Volumes/Photos", "A")]);
        let mut list = Vec::new();
        let here = [p("/"), p("/Volumes/Photos")];
        assert_eq!(update(&mut list, &photos, &here, &roots), []);
        assert_eq!(list, [kept("/Volumes/Photos", "A", false)]);
        assert_eq!(update(&mut list, &photos, &here, &roots), []);

        assert_eq!(update(&mut list, &[], &here[..1], &roots), []);
        assert_eq!(list, [kept("/Volumes/Photos", "A", true)]);
        assert_eq!(
            update(&mut list, &photos, &here, &roots),
            [Change::Back(p("/Volumes/Photos"))]
        );
        assert_eq!(update(&mut list, &photos, &here, &roots), []);
    }

    #[test]
    fn a_disk_that_is_a_watch_path_or_outside_them_is_not_kept() {
        let now = at(&[("/Volumes/Photos", "A"), ("/Volumes/Work", "B")]);
        let here = [p("/"), p("/Volumes/Photos"), p("/Volumes/Work")];
        let roots = [p("/Users/me"), p("/Volumes/Photos")];
        let mut list = vec![kept("/Volumes/Work", "B", false)];
        assert_eq!(update(&mut list, &now, &here, &roots), []);
        assert_eq!(list, []);
    }

    #[test]
    fn a_disk_indexed_elsewhere_leaves_its_old_place() {
        let mut list = vec![kept("/Volumes/Photos", "A", true)];
        let now = at(&[("/Volumes/Photos 1", "A")]);
        let here = [p("/"), p("/Volumes/Photos 1")];
        assert_eq!(
            update(&mut list, &now, &here, &[p("/")]),
            [Change::Moved(p("/Volumes/Photos"))]
        );
        assert_eq!(list, [kept("/Volumes/Photos 1", "A", false)]);

        // Not indexed where it is now: its entries stay.
        let mut list = vec![kept("/mnt/data", "A", false)];
        let now = at(&[("/media/data", "A")]);
        let here = [p("/"), p("/media/data")];
        assert_eq!(update(&mut list, &now, &here, &[p("/mnt")]), []);
        assert_eq!(list, [kept("/mnt/data", "A", true)]);
    }

    #[test]
    fn another_disk_in_its_place_is_read() {
        let mut list = vec![kept("/Volumes/USB", "A", false)];
        let now = at(&[("/Volumes/USB", "B")]);
        let here = [p("/"), p("/Volumes/USB")];
        assert_eq!(
            update(&mut list, &now, &here, &[p("/")]),
            [Change::Back(p("/Volumes/USB"))]
        );
        assert_eq!(list, [kept("/Volumes/USB", "B", false)]);
    }

    #[test]
    fn the_list_reads_back() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(FILE);
        let mut disks = vec![
            kept("/Volumes/My Photos", "A-1", true),
            kept("/Volumes/a\tb", "B", false),
        ];
        disks.push(Kept {
            path: p("/mnt/x"),
            id: None,
            away: true,
        });
        write(&file, &disks).unwrap();
        assert_eq!(read(&file), disks);
        assert_eq!(read(&dir.path().join("none")), []);
    }

    #[cfg(unix)]
    #[test]
    fn the_startup_disk_is_mounted() {
        assert!(mount_points().contains(&p("/")));
    }
}
