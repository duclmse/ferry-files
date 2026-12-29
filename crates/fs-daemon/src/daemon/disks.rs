//! Disks connected while fsd runs: with `[disks] watch_new`, each local disk
//! mounted is added to the watch paths once, which crawls it and follows it
//! from then on. Unplugged, it is an offline watch path that keeps its
//! entries, and it is caught up when it comes back.
//!
//! The disks met are kept in `crate::disk_book`, by path and by the identity
//! of their volume, so that:
//! - one whose watch path the user removed isn't added again;
//! - one that comes back elsewhere (another drive letter, `/Volumes/Photos 1`
//!   while another disk named Photos holds `/Volumes/Photos`) has its watch
//!   path moved there: its old path's entries go and it is crawled where it
//!   is now;
//! - another disk mounted where one was isn't taken for it: that path stays
//!   offline, its entries kept, and the newcomer isn't indexed until the old
//!   disk's watch path is removed (or the old disk comes back elsewhere).
//!
//! A disk inside a watch path is indexed with it, but for one fsd stays out of
//! without Full Disk Access (`exclusions::disk_kept_out`): `WatchList::add`
//! puts that on `[disks] allowed`, where it counts as a watch path here does.
//!
//! `[disks] index_all` indexes the startup disk's folders (`startup_disk`),
//! and every other disk too unless `watch_new` is off, whether or not the
//! person picked a folder there: a watch path on one is taken into the disk's (`WatchList::add`
//! absorbs it), so the folders picked stay indexed, and which are followed
//! live is `watcher.live_folders`' choice.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::disk_book::{self, Disk};
use crate::disks_kept;
use crate::indexer::exclusions::{ExclusionEngine, disk_kept_out};

use super::*;

/// How often the mounted disks are listed: a listing asks no disk anything
/// but the mount table (or, on Windows, the drive letters' types) and each
/// one's identity.
pub(super) const DISKS_POLL: Duration = Duration::from_secs(3);

/// What to do about the disks mounted now.
#[derive(Debug, PartialEq, Eq)]
enum Step {
    /// A disk met for the first time: index it.
    Add(PathBuf),
    /// A disk indexed at `from` is mounted at `to` now.
    Move { from: PathBuf, to: PathBuf },
    /// A disk not met before (or without an identity) is where another disk
    /// met was mounted.
    Foreign(PathBuf),
    /// A disk indexed at `from` is mounted at `to` now, where another disk
    /// met was: two watch paths can't be one path, so it stays at `from`,
    /// offline.
    Blocked { from: PathBuf, to: PathBuf },
}

pub(super) async fn follow_disks(
    watch_list: Arc<crate::watch_list::WatchList>,
    cfg: Arc<RwLock<config::Config>>,
    ev_tx: mpsc::Sender<IndexEvent>,
    shutdown: CancellationToken,
) {
    // Said once each, not every few seconds.
    let mut told: Vec<PathBuf> = Vec::new();
    // The identities of the disks fsd stays out of, read once each time one is
    // mounted: asking such a disk may have macOS ask the user.
    let mut kept_ids: HashMap<PathBuf, Option<String>> = HashMap::new();
    loop {
        tokio::select! {
            _ = shutdown.cancelled() => return,
            _ = tokio::time::sleep(DISKS_POLL) => {}
        }
        let now = cfg.read().await.clone();
        if now.disks.keep_unplugged {
            keep_unplugged(now, &ev_tx).await;
        }
        let now = cfg.read().await.clone();
        let (new, all) = (now.disks.adds_new(), now.disks.index_all);
        if !new && !all {
            continue;
        }
        let data_dir = now.data_dir.clone();
        let allowed = now.disks.allowed.clone();
        let mut roots = now.watch_paths.clone();
        roots.extend(allowed.iter().cloned());
        let ids = std::mem::take(&mut kept_ids);
        let Ok((found, kept)) = tokio::task::spawn_blocking(move || {
            let mut disks = if all { startup_disk() } else { Vec::new() };
            if new {
                disks.extend(mounted_disks(&|_| false));
            }
            let kept: Vec<PathBuf> = disks
                .iter()
                .filter(|d| disk_kept_out(&now, d).as_ref() == Some(*d))
                .cloned()
                .collect();
            let found: Vec<_> = disks
                .into_iter()
                .map(|d| {
                    let known = ids.get(&d).filter(|_| kept.contains(&d)).cloned();
                    let id = known.unwrap_or_else(|| disk_book::volume_id(&d));
                    (d, id)
                })
                .collect();
            (found, kept)
        })
        .await
        else {
            continue;
        };
        kept_ids = found
            .iter()
            .filter(|(d, _)| kept.contains(d))
            .cloned()
            .collect();
        let book = disk_book::book(&data_dir);
        let steps = match book.change(|met| plan(met, &found, &roots, &kept, all)) {
            Ok(steps) => steps,
            Err(e) => {
                tracing::warn!("cannot record the disks met: {e}");
                continue;
            }
        };
        told.retain(|p| {
            steps
                .iter()
                .any(|s| matches!(s, Step::Foreign(at) | Step::Blocked { to: at, .. } if at == p))
        });
        for step in steps {
            match step {
                // macOS may ask the user about it, who may be away: the other
                // disks are followed meanwhile.
                Step::Add(disk) if kept.contains(&disk) => {
                    let watch_list = Arc::clone(&watch_list);
                    tokio::spawn(async move { add(&watch_list, &disk).await });
                }
                Step::Add(disk) => add(&watch_list, &disk).await,
                Step::Move { from, to } => {
                    tracing::info!(
                        "disk indexed at {} is at {} now: indexing it there",
                        from.display(),
                        to.display()
                    );
                    if let Err(e) = watch_list.remove(&from.to_string_lossy(), true).await {
                        tracing::warn!("cannot remove {}: {e}", from.display());
                    }
                    if let Err(e) = watch_list.add(&to.to_string_lossy()).await {
                        tracing::warn!("disk {} not indexed: {e}", to.display());
                    }
                }
                // Indexed all the same, as part of the watch path it is in.
                Step::Foreign(at) if allowed.contains(&at) => {}
                Step::Foreign(at) if !told.contains(&at) => {
                    tracing::warn!(
                        "the disk at {} isn't the one indexed there, so it isn't indexed and \
                         that disk's entries stay until it comes back; remove the watch path \
                         {} to index this one instead",
                        at.display(),
                        at.display()
                    );
                    told.push(at);
                }
                Step::Blocked { from, to } if !told.contains(&to) => {
                    tracing::warn!(
                        "disk indexed at {} is at {} now, where another disk indexed was \
                         mounted, so its entries stay offline at {}; mount it elsewhere, or \
                         remove the watch path {} (the other disk's) to index it there",
                        from.display(),
                        to.display(),
                        from.display(),
                        to.display()
                    );
                    told.push(to);
                }
                Step::Foreign(_) | Step::Blocked { .. } => {}
            }
        }
    }
}

async fn add(watch_list: &crate::watch_list::WatchList, disk: &Path) {
    match watch_list.add(&disk.to_string_lossy()).await {
        Ok(o) if o.changed => tracing::info!("disk {} connected: indexing it", disk.display()),
        Ok(_) => {}
        Err(e) => tracing::warn!("disk {} connected, not indexed: {e}", disk.display()),
    }
}

/// Notes the external disks inside a watch path, so that their entries stay
/// while they're unplugged (`disks_kept`), and has one that is back read again.
async fn keep_unplugged(cfg: config::Config, ev_tx: &mpsc::Sender<IndexEvent>) {
    let looked = tokio::task::spawn_blocking(move || {
        // A disk macOS keeps fsd out of has nothing indexed to keep, and
        // looking at it would have macOS ask the user.
        let excl = ExclusionEngine::shared(&cfg).map_err(std::io::Error::other)?;
        let found: Vec<_> = mounted_disks(&|d| excl.keeps_out(d))
            .into_iter()
            .map(|d| {
                let id = disk_book::volume_id(&d);
                (d, id)
            })
            .collect();
        // Listed after the disks: one mounted in between isn't taken for gone.
        let mounted = disks_kept::mount_points();
        disks_kept::list(&cfg.data_dir).look(&found, &mounted, &cfg.watch_paths)
    })
    .await;
    let changes = match looked {
        Ok(Ok(changes)) => changes,
        Ok(Err(e)) => {
            tracing::warn!("cannot record the disks whose entries stay: {e}");
            return;
        }
        Err(_) => return,
    };
    for change in changes {
        let events = match change {
            disks_kept::Change::Back(disk) => {
                tracing::info!("disk {} is back: reading it again", disk.display());
                vec![IndexEvent::Deleted(disk.clone()), IndexEvent::Created(disk)]
            }
            disks_kept::Change::Moved(disk) => {
                tracing::info!(
                    "the disk at {} is elsewhere now: its entries there go",
                    disk.display()
                );
                vec![IndexEvent::Deleted(disk)]
            }
        };
        for e in events {
            if ev_tx.send(e).await.is_err() {
                return;
            }
        }
    }
}

/// What to do about `found`, the disks mounted now with their identities,
/// given `met`, the disks met before, which it brings up to date, and the
/// watch paths, `[disks] allowed` among them. One of `kept`, which fsd stays out
/// of, isn't indexed with the watch path it is in. With `absorb` (`index_all`) a disk holding a watch path is
/// added too, and takes it in.
fn plan(
    met: &mut Vec<Disk>,
    found: &[(PathBuf, Option<String>)],
    roots: &[PathBuf],
    kept: &[PathBuf],
    absorb: bool,
) -> Vec<Step> {
    let free = |disk: &Path, roots: &[PathBuf]| {
        if kept.iter().any(|k| k == disk) {
            true
        } else if absorb {
            !roots.iter().any(|r| disk.starts_with(r))
        } else {
            unrelated(disk, roots)
        }
    };
    let mut steps = Vec::new();
    // Moved as the steps move them, so a disk found after one that left its
    // place is weighed against where the watch paths will be.
    let mut roots = roots.to_vec();
    for (at, id) in found {
        if let Some(id) = id
            && let Some(i) = met.iter().position(|d| d.id.as_ref() == Some(id))
        {
            let was = met[i].path.clone();
            // Mounted at its old place too (a second mount of it).
            let also_there = found
                .iter()
                .any(|(p, i)| *p == was && i.as_ref() == Some(id));
            if was == *at || also_there {
                continue;
            }
            if let Some(j) = met.iter().position(|d| d.path == *at) {
                if roots.contains(at) {
                    if roots.contains(&was) {
                        steps.push(Step::Blocked {
                            from: was,
                            to: at.clone(),
                        });
                    }
                    continue;
                }
                met[j].path = PathBuf::new();
            }
            if roots.contains(&was) {
                let others: Vec<PathBuf> = roots.iter().filter(|r| **r != was).cloned().collect();
                if !free(at, &others) {
                    continue;
                }
                for r in roots.iter_mut().filter(|r| **r == was) {
                    *r = at.clone();
                }
                steps.push(Step::Move {
                    from: was,
                    to: at.clone(),
                });
            }
            met[i].path = at.clone();
            continue;
        }
        if let Some(d) = met.iter_mut().find(|d| d.path == *at) {
            match (&d.id, id) {
                // Met before identities were kept: taken to be the same disk.
                (None, Some(_)) => d.id = id.clone(),
                (None, None) => {}
                (Some(_), _) if roots.contains(at) => steps.push(Step::Foreign(at.clone())),
                // The disk met there isn't indexed: this one takes its place,
                // and that one stays known by its identity alone.
                (Some(_), _) => {
                    d.path = PathBuf::new();
                    met.push(Disk {
                        path: at.clone(),
                        id: id.clone(),
                    });
                    if free(at, &roots) {
                        steps.push(Step::Add(at.clone()));
                    }
                }
            }
            continue;
        }
        met.push(Disk {
            path: at.clone(),
            id: id.clone(),
        });
        if free(at, &roots) {
            steps.push(Step::Add(at.clone()));
        }
    }
    steps
}

/// Whether `disk` neither holds a watch path (the user picked a folder of
/// theirs there) nor lies inside one (it's indexed already).
fn unrelated(disk: &Path, roots: &[PathBuf]) -> bool {
    !roots
        .iter()
        .any(|r| r.starts_with(disk) || disk.starts_with(r))
}

/// The startup disk's folders that hold what a person has, to index as
/// disks with `index_all`: on macOS its firmlinked folders of the data
/// volume a person writes to (the system volume is sealed, `/private` is the
/// system's own churn, `/Volumes` holds the other disks), on Linux the top
/// folders of `/` but the kernel's, the run's and the mount points, on
/// Windows the system drive.
pub(super) fn startup_disk() -> Vec<PathBuf> {
    #[cfg(target_os = "macos")]
    let dirs: Vec<PathBuf> = ["/Applications", "/Library", "/Users", "/opt", "/usr/local"]
        .iter()
        .map(PathBuf::from)
        .collect();
    #[cfg(target_os = "linux")]
    let dirs: Vec<PathBuf> = {
        const SKIP: [&str; 9] = [
            "proc",
            "sys",
            "dev",
            "run",
            "tmp",
            "media",
            "mnt",
            "lost+found",
            "snap",
        ];
        std::fs::read_dir("/")
            .map(|d| {
                d.flatten()
                    .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
                    .filter(|e| !SKIP.iter().any(|s| e.file_name() == *s))
                    .map(|e| e.path())
                    .collect()
            })
            .unwrap_or_default()
    };
    #[cfg(windows)]
    let dirs: Vec<PathBuf> = {
        let system = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into());
        vec![PathBuf::from(format!("{}\\", system.to_ascii_uppercase()))]
    };
    #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
    let dirs: Vec<PathBuf> = Vec::new();
    dirs.into_iter().filter(|d| d.is_dir()).collect()
}

/// The local disks mounted where a person's disks go, which can be written:
/// on macOS the browsable volumes in /Volumes (not the system's, which macOS
/// hides from the Finder, nor disk images, which mount read-only), on Linux
/// the devices mounted under /media, /run/media and /mnt, on Windows the
/// fixed and removable drives but the system's. Those `skip` names aren't
/// looked at.
pub(super) fn mounted_disks(skip: &dyn Fn(&Path) -> bool) -> Vec<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        mac_disks(skip)
    }
    #[cfg(target_os = "linux")]
    {
        std::fs::read_to_string("/proc/self/mounts")
            .map(|t| linux_disks(&t))
            .unwrap_or_default()
            .into_iter()
            .filter(|p| !skip(p))
            .collect()
    }
    #[cfg(windows)]
    {
        windows_disks().into_iter().filter(|p| !skip(p)).collect()
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
    {
        let _ = skip;
        Vec::new()
    }
}

#[cfg(target_os = "macos")]
fn mac_disks(skip: &dyn Fn(&Path) -> bool) -> Vec<PathBuf> {
    use std::os::unix::ffi::OsStrExt;
    let Ok(dir) = std::fs::read_dir("/Volumes") else {
        return Vec::new();
    };
    dir.flatten()
        .filter(|e| {
            let name = e.file_name();
            // "Macintosh HD" is a link to /; Time Machine's snapshots hide
            // behind a dot.
            !name.as_bytes().starts_with(b".") && e.file_type().is_ok_and(|t| t.is_dir())
        })
        .map(|e| e.path())
        .filter(|p| !skip(p))
        .filter(|p| {
            let Ok(c) = std::ffi::CString::new(p.as_os_str().as_bytes()) else {
                return false;
            };
            // SAFETY: statfs fills the struct it is given, on a path that is
            // a valid C string.
            let flags = unsafe {
                let mut s: libc::statfs = std::mem::zeroed();
                if libc::statfs(c.as_ptr(), &mut s) != 0 {
                    return false;
                }
                // Not mounted: still the startup disk's folder.
                if std::ffi::CStr::from_ptr(s.f_mntonname.as_ptr()).to_bytes()
                    != p.as_os_str().as_bytes()
                {
                    return false;
                }
                s.f_flags
            };
            let want = libc::MNT_LOCAL as u32;
            let refuse = (libc::MNT_RDONLY | libc::MNT_DONTBROWSE) as u32;
            flags & want != 0 && flags & refuse == 0
        })
        .filter(|p| !p.join("Backups.backupdb").exists())
        .collect()
}

/// The `/proc/self/mounts` lines of devices mounted read-write under the
/// folders where disks are mounted for people.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn linux_disks(mounts: &str) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    for line in mounts.lines() {
        let mut f = line.split(' ');
        let (Some(dev), Some(at), Some(_kind), Some(opts)) =
            (f.next(), f.next(), f.next(), f.next())
        else {
            continue;
        };
        if !dev.starts_with("/dev/") || !opts.split(',').any(|o| o == "rw") {
            continue;
        }
        let at = PathBuf::from(disk_book::unescape_mount(at));
        let under = ["/media", "/run/media", "/mnt"]
            .iter()
            .any(|top| at.starts_with(top) && at != Path::new(top));
        if under && !out.contains(&at) {
            out.push(at);
        }
    }
    out
}

#[cfg(windows)]
fn windows_disks() -> Vec<PathBuf> {
    use windows::Win32::Storage::FileSystem::{GetDriveTypeW, GetLogicalDrives};
    use windows::core::PCWSTR;
    const DRIVE_REMOVABLE: u32 = 2;
    const DRIVE_FIXED: u32 = 3;
    let system = std::env::var("SystemDrive")
        .unwrap_or_else(|_| "C:".into())
        .to_ascii_uppercase();
    // SAFETY: takes no arguments.
    let mask = unsafe { GetLogicalDrives() };
    (0u8..26)
        .filter(|bit| mask & (1 << bit) != 0)
        .map(|bit| (b'A' + bit) as char)
        .filter(|letter| format!("{letter}:") != system)
        .filter(|letter| {
            let root: Vec<u16> = format!("{letter}:\\")
                .encode_utf16()
                .chain(std::iter::once(0))
                .collect();
            // SAFETY: a NUL-ended wide string that outlives the call.
            let kind = unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) };
            // A card reader's empty slot is a removable drive with nothing
            // to read.
            matches!(kind, DRIVE_REMOVABLE | DRIVE_FIXED)
                && std::fs::metadata(format!("{letter}:\\")).is_ok()
        })
        .map(|letter| PathBuf::from(format!("{letter}:\\")))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn disk(path: &str, id: Option<&str>) -> Disk {
        Disk {
            path: path.into(),
            id: id.map(str::to_owned),
        }
    }

    fn found(list: &[(&str, Option<&str>)]) -> Vec<(PathBuf, Option<String>)> {
        list.iter()
            .map(|(p, i)| (PathBuf::from(p), i.map(str::to_owned)))
            .collect()
    }

    #[test]
    fn a_disk_met_first_is_added_unless_it_holds_or_lies_in_a_watch_path() {
        let p = PathBuf::from;
        let roots = [
            p("/Users/me"),
            p("/Volumes/Work/projects"),
            p("/Volumes/All"),
        ];
        let mut met = Vec::new();
        let now = found(&[
            ("/Volumes/Photos", Some("A")),
            ("/Volumes/Work", Some("B")),
            ("/Volumes/All/inner", None),
        ]);
        assert_eq!(
            plan(&mut met, &now, &roots, &[], false),
            [Step::Add(p("/Volumes/Photos"))]
        );
        // Each is met now, the left-out ones too, and isn't added again.
        assert_eq!(
            met,
            [
                disk("/Volumes/Photos", Some("A")),
                disk("/Volumes/Work", Some("B")),
                disk("/Volumes/All/inner", None),
            ]
        );
        assert_eq!(plan(&mut met, &now, &[], &[], false), []);
    }

    #[test]
    fn a_disk_fsd_stays_out_of_is_added_inside_a_watch_path_once() {
        let p = PathBuf::from;
        let (whole, photos) = (p("/"), p("/Volumes/Photos"));
        let now = found(&[("/Volumes/Photos", Some("A"))]);
        let kept = [photos.clone()];
        let mut met = Vec::new();
        assert_eq!(
            plan(&mut met, &now, std::slice::from_ref(&whole), &kept, false),
            [Step::Add(photos.clone())]
        );
        // Let in, refused or taken off again, it isn't asked about again.
        let let_in = [whole.clone(), photos.clone()];
        assert_eq!(plan(&mut met, &now, &let_in, &[], false), []);
        assert_eq!(
            plan(&mut met, &now, std::slice::from_ref(&whole), &kept, false),
            []
        );

        // Let in and back elsewhere, it is let in there.
        let now = found(&[("/Volumes/Photos 1", Some("A"))]);
        let at = p("/Volumes/Photos 1");
        assert_eq!(
            plan(&mut met, &now, &let_in, std::slice::from_ref(&at), false),
            [Step::Move {
                from: photos,
                to: at
            }]
        );
    }

    #[test]
    fn a_disk_back_elsewhere_moves_its_watch_path_there() {
        let p = PathBuf::from;
        let roots = [p("/Users/me"), p("/Volumes/Photos")];
        let mut met = vec![disk("/Volumes/Photos", Some("A"))];
        // Another disk named Photos took /Volumes/Photos first.
        let now = found(&[
            ("/Volumes/Photos", Some("B")),
            ("/Volumes/Photos 1", Some("A")),
        ]);
        assert_eq!(
            plan(&mut met, &now, &roots, &[], false),
            [
                Step::Foreign(p("/Volumes/Photos")),
                Step::Move {
                    from: p("/Volumes/Photos"),
                    to: p("/Volumes/Photos 1")
                },
            ]
        );
        assert_eq!(met, [disk("/Volumes/Photos 1", Some("A"))]);
        // Its watch path moved, the newcomer is a disk met first.
        let roots = [p("/Users/me"), p("/Volumes/Photos 1")];
        assert_eq!(
            plan(&mut met, &now, &roots, &[], false),
            [Step::Add(p("/Volumes/Photos"))]
        );
        assert_eq!(plan(&mut met, &now, &roots, &[], false), []);

        // Found first, the disk that moved frees its place for the other.
        let roots = [p("/Volumes/Photos")];
        let mut met = vec![disk("/Volumes/Photos", Some("A"))];
        let now = found(&[
            ("/Volumes/Photos 1", Some("A")),
            ("/Volumes/Photos", Some("B")),
        ]);
        assert_eq!(
            plan(&mut met, &now, &roots, &[], false),
            [
                Step::Move {
                    from: p("/Volumes/Photos"),
                    to: p("/Volumes/Photos 1")
                },
                Step::Add(p("/Volumes/Photos")),
            ]
        );
    }

    #[test]
    fn a_disk_back_where_another_was_met_stays_where_it_is_indexed() {
        let p = PathBuf::from;
        let roots = [p("/Volumes/Photos 1"), p("/Volumes/Photos")];
        let mut met = vec![
            disk("/Volumes/Photos 1", Some("A")),
            disk("/Volumes/Photos", Some("B")),
        ];
        let now = found(&[("/Volumes/Photos", Some("A"))]);
        let blocked = Step::Blocked {
            from: p("/Volumes/Photos 1"),
            to: p("/Volumes/Photos"),
        };
        assert_eq!(plan(&mut met, &now, &roots, &[], false), [blocked]);
        assert_eq!(met[0], disk("/Volumes/Photos 1", Some("A")));
        // Without a watch path, it isn't indexed anywhere: nothing to say.
        assert_eq!(plan(&mut met, &now, &roots[1..], &[], false), []);
        // The other disk's watch path removed, the place is this one's.
        assert_eq!(
            plan(&mut met, &now, &roots[..1], &[], false),
            [Step::Move {
                from: p("/Volumes/Photos 1"),
                to: p("/Volumes/Photos")
            }]
        );
        assert_eq!(
            met,
            [disk("/Volumes/Photos", Some("A")), disk("", Some("B"))]
        );
    }

    #[test]
    fn a_disk_whose_watch_path_was_removed_is_only_followed() {
        let mut met = vec![disk("E:\\", Some("G"))];
        let now = found(&[("F:\\", Some("G"))]);
        assert_eq!(
            plan(
                &mut met,
                &now,
                &[PathBuf::from("C:\\Users\\me")],
                &[],
                false
            ),
            []
        );
        assert_eq!(met, [disk("F:\\", Some("G"))]);
    }

    #[test]
    fn another_disk_where_one_was_is_not_taken_for_it() {
        let p = PathBuf::from;
        let roots = [p("/media/me/USB")];
        let mut met = vec![disk("/media/me/USB", Some("A"))];
        for other in [Some("B"), None] {
            let now = found(&[("/media/me/USB", other)]);
            assert_eq!(
                plan(&mut met, &now, &roots, &[], false),
                [Step::Foreign(p("/media/me/USB"))]
            );
            assert_eq!(met, [disk("/media/me/USB", Some("A"))]);
        }
        // A disk met before identities were kept is taken to be the one there.
        let mut met = vec![disk("/media/me/USB", None)];
        assert_eq!(
            plan(
                &mut met,
                &found(&[("/media/me/USB", Some("B"))]),
                &roots,
                &[],
                false
            ),
            []
        );
        assert_eq!(met, [disk("/media/me/USB", Some("B"))]);

        // That disk's watch path removed, the newcomer takes its place, and
        // that disk, back, isn't added again.
        let mut met = vec![disk("/media/me/USB", Some("A"))];
        let now = found(&[("/media/me/USB", Some("B"))]);
        assert_eq!(
            plan(&mut met, &now, &[], &[], false),
            [Step::Add(p("/media/me/USB"))]
        );
        assert_eq!(met, [disk("", Some("A")), disk("/media/me/USB", Some("B"))]);
        assert_eq!(
            plan(
                &mut met,
                &found(&[("/media/me/USB2", Some("A"))]),
                &[],
                &[],
                false
            ),
            []
        );
        assert_eq!(met[0], disk("/media/me/USB2", Some("A")));
    }

    #[test]
    fn a_disk_mounted_twice_stays_where_it_was_met() {
        let p = PathBuf::from;
        let roots = [p("/mnt/data")];
        let mut met = vec![disk("/mnt/data", Some("A"))];
        let now = found(&[("/mnt/data", Some("A")), ("/mnt/data2", Some("A"))]);
        assert_eq!(plan(&mut met, &now, &roots, &[], false), []);
        assert_eq!(met, [disk("/mnt/data", Some("A"))]);
    }

    #[test]
    fn linux_disks_are_devices_mounted_writable_for_people() {
        let mounts = "\
/dev/nvme0n1p2 / ext4 rw,relatime 0 0
/dev/nvme0n1p1 /boot/efi vfat rw,relatime 0 0
proc /proc proc rw,nosuid 0 0
/dev/sda1 /media/me/My\\040Photos exfat rw,nosuid,nodev 0 0
/dev/sdb1 /run/media/me/BACKUP ext4 rw,nosuid 0 0
/dev/sr0 /media/me/CD iso9660 ro,nosuid 0 0
/dev/sdc1 /mnt/data xfs rw 0 0
/dev/sdc1 /mnt/data xfs rw 0 0
//server/share /mnt/share cifs rw 0 0
/dev/loop3 /snap/core/1 squashfs ro 0 0
tmpfs /run/media tmpfs rw 0 0
/dev/sdd1 /mnt ext4 rw 0 0
";
        let p = PathBuf::from;
        assert_eq!(
            linux_disks(mounts),
            [
                p("/media/me/My Photos"),
                p("/run/media/me/BACKUP"),
                p("/mnt/data")
            ]
        );
    }

    #[test]
    fn with_index_all_a_disk_holding_a_watch_path_takes_it_in() {
        let p = PathBuf::from;
        let roots = [
            p("/Users/me"),
            p("/Volumes/Work/projects"),
            p("/Volumes/All"),
        ];
        let mut met = Vec::new();
        let now = found(&[
            ("/Users", None),
            ("/Volumes/Work", Some("B")),
            ("/Volumes/All/inner", None),
        ]);
        assert_eq!(
            plan(&mut met, &now, &roots, &[], true),
            [Step::Add(p("/Users")), Step::Add(p("/Volumes/Work"))]
        );
        assert_eq!(plan(&mut met, &now, &roots, &[], true), []);
    }

    #[test]
    fn the_startup_disk_folders_are_on_this_computer() {
        let dirs = startup_disk();
        assert!(dirs.iter().all(|d| d.is_dir()), "{dirs:?}");
        #[cfg(unix)]
        assert!(
            !dirs
                .iter()
                .any(|d| d.starts_with("/proc") || d.starts_with("/Volumes"))
        );
    }

    /// The disks this computer has mounted now: none of the system's own.
    #[test]
    fn the_startup_disk_is_never_one() {
        let disks = mounted_disks(&|_| false);
        assert!(!disks.iter().any(|d| d == Path::new("/")), "{disks:?}");
        #[cfg(target_os = "macos")]
        assert!(
            !disks
                .iter()
                .any(|d| d.ends_with("Recovery") || d.ends_with("Macintosh HD")),
            "{disks:?}"
        );
    }
}
