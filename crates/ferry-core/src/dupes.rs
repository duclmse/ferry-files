//! Finding duplicate files across folders on any devices: files of the same size, then the same
//! first 64 KiB, then the same whole content (by BLAKE3 hash). Only files still tied are read further,
//! several of the computer's at a time.
//! `emit` gets how far along it is, in words.

use crate::device::{Device, Entry};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::Ordering;

/// A file in a group of duplicates; `at` is the index of the folder it was found under.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Dupe {
    pub at: usize,
    pub path: String,
    pub name: String,
    pub size: u64,
    pub mtime: i64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
pub struct Dupes {
    /// Groups of files with the same content, biggest files first.
    pub groups: Vec<Vec<Dupe>>,
    /// Files looked at.
    pub files: u32,
    /// False when stopped, or the limits cut the search short.
    pub complete: bool,
    /// The files came from fsd's index instead of a walk of the folder: `files` counts only those
    /// that share their size with another, and folders fsd skips weren't looked in.
    pub from_index: bool,
}

/// A search's result as it's kept (`keep`): its groups' `at` index `folders`, (device key,
/// folder).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Kept {
    /// When it was found, in seconds since 1970.
    pub when: i64,
    pub folders: Vec<(String, String)>,
    pub dupes: Dupes,
}

/// What a search of `folders` for files of `min_size` or more is kept by.
fn kept_key<'a>(
    folders: impl IntoIterator<Item = (&'a str, &'a str)>,
    hidden: bool,
    min_size: u64,
) -> String {
    format!(
        "same\u{3}{min_size}\u{3}{}",
        crate::similar::last::key(folders, hidden)
    )
}

/// Keeps `k` as the last result of its folders (beside similar pictures', `similar::last`), to
/// be shown when they're picked again and compared with the next search.
pub fn keep(file: &std::path::Path, hidden: bool, min_size: u64, k: &Kept) -> Result<(), String> {
    let key = kept_key(
        k.folders.iter().map(|(s, d)| (s.as_str(), d.as_str())),
        hidden,
        min_size,
    );
    let bytes = serde_json::to_vec(k).map_err(|e| e.to_string())?;
    crate::similar::last::save_raw(file, &key, k.when, &bytes)
}

/// The result kept for these folders, in any order.
pub fn kept<'a>(
    file: &std::path::Path,
    folders: impl IntoIterator<Item = (&'a str, &'a str)>,
    hidden: bool,
    min_size: u64,
) -> Option<Kept> {
    let raw = crate::similar::last::load_raw(file, &kept_key(folders, hidden, min_size))?;
    let k: Kept = serde_json::from_slice(&raw).ok()?;
    let fits = k
        .dupes
        .groups
        .iter()
        .flatten()
        .all(|d| d.at < k.folders.len());
    fits.then_some(k)
}

/// Most files looked at in one search.
const MAX_FILES: usize = 200_000;
/// Bytes read for the first comparison.
const HEAD: u64 = 64 << 10;

/// How many of the computer's files are read and hashed at once: an SSD and the cores keep up
/// with several. A phone's or a server's are read one at a time, as they take turns anyway.
const AT_ONCE: usize = 4;

type Hash = [u8; 32];

/// BLAKE3 of `len` bytes of `path` from `start`, read in parts.
fn digest(
    dev: &Device,
    path: &str,
    start: u64,
    len: u64,
    stop: &std::sync::atomic::AtomicBool,
) -> Option<Hash> {
    const PART: u64 = 4 << 20;
    let mut h = blake3::Hasher::new();
    let (mut at, end) = (start, start + len);
    while at < end {
        if stop.load(Ordering::Relaxed) {
            return None;
        }
        let data = dev.read_range(path, at, PART.min(end - at)).ok()?;
        if data.is_empty() {
            break;
        }
        at += data.len() as u64;
        h.update(&data);
    }
    Some(*h.finalize().as_bytes())
}

/// Splits each group by the hash of the part of each file `part` names (start, length), keeping
/// groups of two or more; files that can't be read drop out, and those `part` names no part of
/// stay together. The computer's files are hashed `AT_ONCE` at a time, the others' one at a time
/// beside them, in the groups' order; `done` hears of each file hashed, and `finished` gets each
/// group's split as its last file is hashed.
fn split(
    devs: &[(Arc<Device>, String)],
    groups: Vec<Vec<(usize, Entry)>>,
    part: impl Fn(&Entry) -> Option<(u64, u64)> + Sync,
    stop: &std::sync::atomic::AtomicBool,
    mut done: impl FnMut(),
    mut finished: impl FnMut(Vec<Vec<(usize, Entry)>>),
) -> Vec<Vec<(usize, Entry)>> {
    // Each file's hash, by group and place in it; [0; 32] for those with no part to hash.
    let mut keys: Vec<Vec<Option<Hash>>> = groups
        .iter()
        .map(|g| vec![Some([0; 32]); g.len()])
        .collect();
    let (mut here, mut there) = (vec![], vec![]);
    for (gi, g) in groups.iter().enumerate() {
        for (fi, (at, e)) in g.iter().enumerate() {
            if let Some(p) = part(e) {
                let job = (gi, fi, p);
                if devs[*at].0.kind() == "pc" {
                    here.push(job);
                } else {
                    there.push(job);
                }
            }
        }
    }
    let mut left = vec![0usize; groups.len()];
    for &(gi, _, _) in here.iter().chain(&there) {
        left[gi] += 1;
    }
    let hash = |&(gi, fi, (start, len)): &(usize, usize, (u64, u64))| {
        let (at, e) = &groups[gi][fi];
        (gi, fi, digest(&devs[*at].0, &e.path, start, len, stop))
    };
    let (tx, rx) = std::sync::mpsc::channel();
    let next = std::sync::atomic::AtomicUsize::new(0);
    std::thread::scope(|s| {
        for _ in 0..AT_ONCE.min(here.len()) {
            let (tx, next, here, hash) = (tx.clone(), &next, &here, &hash);
            s.spawn(move || {
                while let Some(job) = here.get(next.fetch_add(1, Ordering::Relaxed)) {
                    if tx.send(hash(job)).is_err() {
                        break;
                    }
                }
            });
        }
        if !there.is_empty() {
            let (tx, there, hash) = (tx.clone(), &there, &hash);
            s.spawn(move || {
                for job in there {
                    if tx.send(hash(job)).is_err() {
                        break;
                    }
                }
            });
        }
        drop(tx);
        for (gi, fi, k) in rx {
            keys[gi][fi] = k;
            done();
            left[gi] -= 1;
            if left[gi] == 0 {
                finished(by_hash(groups[gi].iter().cloned(), &keys[gi]));
            }
        }
    });
    groups
        .into_iter()
        .zip(keys)
        .flat_map(|(g, keys)| by_hash(g.into_iter(), &keys))
        .collect()
}

/// The files of `g` by their hashes `keys`, in groups of two or more; those not read drop out.
fn by_hash(
    g: impl Iterator<Item = (usize, Entry)>,
    keys: &[Option<Hash>],
) -> Vec<Vec<(usize, Entry)>> {
    let mut by: HashMap<Hash, Vec<(usize, Entry)>> = HashMap::new();
    for (f, k) in g.zip(keys) {
        if let Some(k) = k {
            by.entry(*k).or_default().push(f);
        }
    }
    by.into_values().filter(|g| g.len() > 1).collect()
}

/// `group` with each of the computer's files once: a file reached by two paths (two folders
/// searched where one is inside the other by another name, as `/Users/me` and
/// `/System/Volumes/Data/Users/me` on macOS, a link to a folder, or a hard link) isn't a copy of
/// itself, and deleting it "as a duplicate" would delete the only copy. The first path stays.
fn one_path_each(
    devs: &[(Arc<Device>, String)],
    group: Vec<(usize, Entry)>,
) -> Vec<(usize, Entry)> {
    let mut seen = std::collections::HashSet::new();
    group
        .into_iter()
        .filter(|(at, e)| {
            if devs[*at].0.kind() != "pc" {
                return true;
            }
            match crate::platform::file_id(&crate::platform::native(&e.path)) {
                Some(id) => seen.insert(id),
                None => true,
            }
        })
        .collect()
}

/// The files of the same size under the one folder given, from fsd's index, when it's a folder
/// on the computer that fsd has indexed: the first step without walking the folder. Each file is
/// looked at again, for its size now and whether it's hidden (fsd goes by the name only). None
/// when the folder has to be walked: hidden files are wanted (fsd may skip some), there are
/// several folders (a file can match one in another folder only), or fsd can't say.
#[cfg(feature = "fsd")]
fn from_index(
    devs: &[(Arc<Device>, String)],
    hidden: bool,
    min_size: u64,
    stop: &std::sync::atomic::AtomicBool,
    emit: &impl Fn(String),
) -> Option<Vec<Entry>> {
    let [(dev, dir)] = devs else { return None };
    if hidden || dev.kind() != "pc" {
        return None;
    }
    emit("Asking Ferry Service for files of the same size…".into());
    let found = crate::fsd::same_size(dir, min_size.max(1), MAX_FILES)?;
    let top = dir.trim_end_matches('/');
    // Whether each folder between `dir` and a file is hidden, looked up once.
    let mut hidden_dirs: HashMap<String, bool> = HashMap::new();
    let mut out = Vec::with_capacity(found.len());
    for (i, f) in found.into_iter().enumerate() {
        if stop.load(Ordering::Relaxed) {
            return Some(out);
        }
        if i % 500 == 499 {
            emit(format!(
                "Checking the files Ferry Service found: {}…",
                i + 1
            ));
        }
        let Ok(Some(e)) = dev.stat(&f.path) else {
            continue;
        };
        if e.dir || e.is_hidden() || e.size < min_size.max(1) {
            continue;
        }
        let mut d = f.path.rsplit_once('/').map_or("", |p| p.0);
        let mut in_hidden = false;
        while d.len() > top.len() {
            let h = *hidden_dirs
                .entry(d.to_string())
                .or_insert_with(|| matches!(dev.stat(d), Ok(Some(e)) if e.is_hidden()));
            if h {
                in_hidden = true;
                break;
            }
            d = d.rsplit_once('/').map_or("", |p| p.0);
        }
        if !in_hidden {
            out.push(e);
        }
    }
    // Sizes that changed since fsd saw them can leave a file alone; the step after drops it.
    Some(out)
}

#[cfg(not(feature = "fsd"))]
fn from_index(
    _: &[(Arc<Device>, String)],
    _: bool,
    _: u64,
    _: &std::sync::atomic::AtomicBool,
    _: &impl Fn(String),
) -> Option<Vec<Entry>> {
    None
}

/// The files with the same content under the folders `devs`. `so_far` gets the groups found
/// before the end, to show while it goes on (not `complete`): the small files' as their starts are
/// compared (each a group in full), then each size's as its files have been read whole, the
/// biggest first. The first at once, then at most every `SHOW_EVERY`.
pub fn find_dupes(
    devs: &[(Arc<Device>, String)],
    hidden: bool,
    min_size: u64,
    stop: &std::sync::atomic::AtomicBool,
    emit: impl Fn(String),
    so_far: impl Fn(Dupes),
) -> Dupes {
    let mut report = Dupes {
        complete: true,
        ..Default::default()
    };
    // Every file, by size.
    let mut by_size: HashMap<u64, Vec<(usize, Entry)>> = HashMap::new();
    let mut seen = std::collections::HashSet::new();
    let mut told = 0;
    if let Some(files) = from_index(devs, hidden, min_size, stop, &emit) {
        report.from_index = true;
        for e in files {
            report.files += 1;
            by_size.entry(e.size).or_default().push((0, e));
        }
    }
    'walk: for (at, (dev, dir)) in devs.iter().enumerate() {
        if report.from_index {
            break;
        }
        let mut queue = std::collections::VecDeque::from([dir.clone()]);
        while let Some(d) = queue.pop_front() {
            if stop.load(Ordering::Relaxed) || report.files as usize >= MAX_FILES {
                report.complete = false;
                break 'walk;
            }
            let Ok(items) = dev.listdir(&d) else { continue };
            for e in items {
                if !hidden && e.is_hidden() {
                    continue;
                }
                if e.dir {
                    queue.push_back(e.path.clone());
                } else if e.size >= min_size.max(1) && seen.insert((dev.key(), e.path.clone())) {
                    report.files += 1;
                    by_size.entry(e.size).or_default().push((at, e));
                }
            }
            if report.files >= told + 500 {
                told = report.files;
                emit(format!("Looked at {} files…", report.files));
            }
        }
    }
    let groups: Vec<_> = by_size
        .into_values()
        .filter(|g| g.len() > 1)
        .map(|g| one_path_each(devs, g))
        .filter(|g| g.len() > 1)
        .collect();
    let to_dupes = |mut g: Vec<(usize, Entry)>| -> Vec<Dupe> {
        g.sort_by(|a, b| (a.0, &a.1.path).cmp(&(b.0, &b.1.path)));
        g.into_iter()
            .map(|(at, e)| Dupe {
                at,
                path: e.path,
                name: e.name,
                size: e.size,
                mtime: e.mtime,
            })
            .collect()
    };
    let (files, from_index) = (report.files, report.from_index);
    let mut found: Vec<Vec<Dupe>> = vec![];
    // When the groups were last shown, and how many: at most every SHOW_EVERY, the first at once.
    let mut shown: Option<(std::time::Instant, usize)> = None;
    let mut show = |found: &mut Vec<Vec<Dupe>>, now: bool| {
        let due = shown.is_none_or(|(t, n)| n < found.len() && (now || t.elapsed() >= SHOW_EVERY));
        if found.is_empty() || !due || stop.load(Ordering::Relaxed) {
            return;
        }
        found.sort_by_key(|g| std::cmp::Reverse(g[0].size));
        shown = Some((std::time::Instant::now(), found.len()));
        so_far(Dupes {
            groups: found.clone(),
            files,
            complete: false,
            from_index,
        });
    };
    let n: usize = groups.iter().map(Vec::len).sum();
    let mut done = 0;
    let groups = split(
        devs,
        groups,
        |e| Some((0, e.size.min(HEAD))),
        stop,
        || {
            done += 1;
            if done % 50 == 0 {
                emit(format!(
                    "Comparing the starts of {n} files of the same size: {done}…"
                ));
            }
        },
        // Files no bigger than their start are compared whole already: shown as they're found,
        // as reading every start of a phone's or a server's files takes a while.
        |gs| {
            found.extend(gs.into_iter().filter(|g| g[0].1.size <= HEAD).map(to_dupes));
            show(&mut found, false);
        },
    );
    let mut big: Vec<_> = groups.into_iter().filter(|g| g[0].1.size > HEAD).collect();
    if !big.is_empty() {
        show(&mut found, true);
    }
    // The biggest first: the most to free, shown soonest.
    big.sort_by_key(|g| std::cmp::Reverse(g[0].1.size));
    let n: usize = big.iter().map(Vec::len).sum();
    // The rest of each file: their starts are the same already.
    let mut done = 0;
    split(
        devs,
        big,
        |e| (e.size > HEAD).then(|| (HEAD, e.size - HEAD)),
        stop,
        || {
            done += 1;
            emit(format!("Comparing {n} files whole: {done}…"));
        },
        |gs| {
            found.extend(gs.into_iter().map(to_dupes));
            show(&mut found, false);
        },
    );
    if stop.load(Ordering::Relaxed) {
        report.complete = false;
    }
    found.sort_by_key(|g| std::cmp::Reverse(g[0].size));
    report.groups = found;
    report
}

/// The least time between two of `find_dupes`'s groups so far.
const SHOW_EVERY: std::time::Duration = std::time::Duration::from_millis(500);

/// What `sort_into_folders` did.
#[derive(Debug, Default)]
pub struct Sorted {
    /// Each file moved: (folder index, path before, path now).
    pub moved: Vec<(usize, String, String)>,
    /// Files left where they were, by name, and why.
    pub skipped: Vec<(String, String)>,
    /// How to put them back: one per device.
    pub undo: Vec<crate::undo::Undo>,
}

/// Where `sort_into_folders` puts a group numbered `n` of the files found in folder `top`.
pub fn group_folder(top: &str, folder: &str, n: usize) -> String {
    crate::device::join(&crate::device::join(top, folder), &format!("Group {n:03}"))
}

/// Moves each group's files into a folder of their own, to look at them together: a file found
/// in folder `folders[at]` (device key, folder) goes to `group_folder` there, on its own device,
/// numbered after the group folders already there, so a group moved before isn't joined.
/// Two files of one name in a group: the second goes into a folder "2" inside it, and so on, so
/// every file keeps its name and Undo puts it back. A file is moved in one step where it can be,
/// else copied and its original removed once the copy reads back the same (`run_transfer`).
/// Slow: off the UI thread.
pub fn sort_into_folders(
    st: &crate::state::AppState,
    groups: &[Vec<Dupe>],
    folders: &[(String, String)],
    folder: &str,
    stop: &std::sync::atomic::AtomicBool,
) -> Sorted {
    use crate::device::{basename, dirname, join};
    let mut out = Sorted::default();
    let mut back: Vec<(String, Vec<(String, String)>)> = vec![];
    let opts = crate::transfer::Opts {
        moving: true,
        verify: true,
        ..Default::default()
    };
    // By (device key, folder): the next group number to try there.
    let mut next: std::collections::HashMap<(String, String), usize> = Default::default();
    for g in groups {
        // This group's folder in each searched folder it has files from.
        let mut here: std::collections::HashMap<(String, String), String> = Default::default();
        for f in g {
            if stop.load(Ordering::Relaxed) {
                break;
            }
            let Some((src, top)) = folders.get(f.at) else {
                continue;
            };
            let name = basename(&f.path).to_string();
            let moved = (|| -> Result<String, String> {
                let d = st.source(Some(src))?;
                let msg = |e: crate::device::DevError| e.to_string();
                let key = (src.clone(), top.clone());
                let mut dir = match here.get(&key) {
                    Some(dir) => dir.clone(),
                    None => {
                        let all = join(top, folder);
                        if d.stat(&all).map_err(msg)?.is_none() {
                            d.mkdir(&all).map_err(msg)?;
                        }
                        let n = next.entry(key.clone()).or_insert(1);
                        while d
                            .stat(&group_folder(top, folder, *n))
                            .map_err(msg)?
                            .is_some()
                        {
                            *n += 1;
                        }
                        let dir = group_folder(top, folder, *n);
                        d.mkdir(&dir).map_err(msg)?;
                        *n += 1;
                        here.insert(key, dir.clone());
                        dir
                    }
                };
                let first = dir.clone();
                let mut n = 1;
                while d.stat(&join(&dir, &name)).map_err(msg)?.is_some() {
                    n += 1;
                    dir = join(&first, &n.to_string());
                    if d.stat(&dir).map_err(msg)?.is_none() {
                        d.mkdir(&dir).map_err(msg)?;
                    }
                }
                let to = join(&dir, &name);
                if d.move_to(&f.path, &to).map_err(msg)? {
                    return Ok(to);
                }
                let r = crate::transfer::run_transfer(
                    &d,
                    &d,
                    true,
                    0,
                    std::slice::from_ref(&f.path),
                    &dir,
                    opts,
                    stop,
                    |_| {},
                )?;
                match r.skipped.first() {
                    Some((_, why)) => Err(why.clone()),
                    None if r.moved + r.copied == 1 => Ok(to),
                    None => Err("It wasn't moved.".into()),
                }
            })();
            match moved {
                Ok(now) => {
                    let dir = dirname(&f.path);
                    match back.iter_mut().find(|b| b.0 == *src) {
                        Some(b) => b.1.push((now.clone(), dir)),
                        None => back.push((src.clone(), vec![(now.clone(), dir)])),
                    }
                    out.moved.push((f.at, f.path.clone(), now));
                }
                Err(why) => out.skipped.push((name, why)),
            }
        }
    }
    out.undo = back
        .into_iter()
        .map(|(src, back)| crate::undo::Undo::Move {
            from: src.clone(),
            to: src,
            back,
        })
        .collect();
    out
}

#[cfg(test)]
mod tests {

    #[test]
    fn groups_are_moved_into_folders_of_their_own_and_back() {
        use crate::device::join;
        let dir = tempfile::tempdir().unwrap();
        let st = crate::state::AppState::default();
        let top = crate::platform::app_path(dir.path());
        let mac = &st.pc;
        mac.mkdir(&join(&top, "sub")).unwrap();
        for p in ["a.jpg", "b.jpg", "sub/a.jpg", "c.jpg"] {
            mac.write(&join(&top, p), p.as_bytes(), None, true).unwrap();
        }
        let d = |path: &str| super::Dupe {
            at: 0,
            path: join(&top, path),
            name: crate::device::basename(path).into(),
            size: 1,
            mtime: 0,
        };
        let groups = vec![
            vec![d("a.jpg"), d("sub/a.jpg"), d("b.jpg")],
            vec![d("c.jpg")],
        ];
        let folders = vec![("pc".to_string(), top.clone())];
        let stop = std::sync::atomic::AtomicBool::new(false);
        let r = super::sort_into_folders(&st, &groups, &folders, "To check", &stop);
        assert!(r.skipped.is_empty(), "{:?}", r.skipped);
        let g1 = super::group_folder(&top, "To check", 1);
        let now: Vec<&str> = r.moved.iter().map(|m| m.2.as_str()).collect();
        let want = [
            join(&g1, "a.jpg"),
            join(&join(&g1, "2"), "a.jpg"),
            join(&g1, "b.jpg"),
            join(&super::group_folder(&top, "To check", 2), "c.jpg"),
        ];
        assert_eq!(now, want.iter().map(String::as_str).collect::<Vec<_>>());
        // Each one's bytes went with it.
        let read = |p: &str| std::fs::read(crate::platform::native(p)).unwrap();
        assert_eq!(read(&want[1]), b"sub/a.jpg");
        assert!(mac.stat(&join(&top, "a.jpg")).unwrap().is_none());
        // Undo puts each back where it was.
        assert_eq!(r.undo.len(), 1);
        crate::undo::run(&st, &r.undo[0]).said.unwrap();
        for p in ["a.jpg", "b.jpg", "sub/a.jpg", "c.jpg"] {
            assert_eq!(read(&join(&top, p)), p.as_bytes(), "{p}");
        }
        // Moved again, a group joins no folder made before.
        let r = super::sort_into_folders(&st, &groups[1..], &folders, "To check", &stop);
        let g3 = super::group_folder(&top, "To check", 3);
        assert_eq!(r.moved[0].2, join(&g3, "c.jpg"));
    }
    #[test]
    fn a_result_is_kept_by_its_folders_and_smallest_size() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("similar.sqlite");
        let d = |at, path: &str| super::Dupe {
            at,
            path: path.into(),
            name: path.rsplit('/').next().unwrap_or(path).into(),
            size: 10,
            mtime: 1,
        };
        let k = super::Kept {
            when: 9,
            folders: vec![("pc".into(), "/a".into()), ("phone".into(), "/b".into())],
            dupes: super::Dupes {
                groups: vec![vec![d(0, "/a/x"), d(1, "/b/x")]],
                files: 2,
                complete: true,
                from_index: false,
            },
        };
        super::keep(&file, false, 1, &k).unwrap();
        let folders = [("phone", "/b"), ("pc", "/a")];
        assert_eq!(super::kept(&file, folders, false, 1), Some(k));
        assert_eq!(super::kept(&file, folders, false, 2), None);
        assert_eq!(super::kept(&file, folders, true, 1), None);
        // Pictures' results are another kind: not mistaken for these.
        assert_eq!(
            crate::similar::last::load(&file, &crate::similar::last::key(folders, false)),
            None
        );
    }

    #[test]
    fn finds_duplicates() {
        let root = std::env::temp_dir().join(format!("ff-dupes-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("a/sub")).unwrap();
        std::fs::create_dir_all(root.join("b")).unwrap();
        let big: Vec<u8> = (0..200_000u32).map(|i| (i % 251) as u8).collect();
        let mut other = big.clone();
        *other.last_mut().unwrap() ^= 1;
        std::fs::write(root.join("a/one.bin"), &big).unwrap();
        std::fs::write(root.join("a/sub/two.bin"), &big).unwrap();
        std::fs::write(root.join("b/three.bin"), &big).unwrap();
        std::fs::write(root.join("b/near.bin"), &other).unwrap();
        std::fs::write(root.join("a/x.txt"), "same").unwrap();
        std::fs::write(root.join("b/y.txt"), "same").unwrap();
        std::fs::write(root.join("b/z.txt"), "diff").unwrap();
        std::fs::write(root.join("b/empty1"), "").unwrap();
        std::fs::write(root.join("b/empty2"), "").unwrap();
        let s = |p: std::path::PathBuf| crate::platform::app_path(&p);
        let mac = || std::sync::Arc::new(crate::device::Device::new(Box::new(crate::local::Local)));
        let devs = [(mac(), s(root.join("a"))), (mac(), s(root.join("b")))];
        let stop = std::sync::atomic::AtomicBool::new(false);
        let shown = std::sync::Mutex::new(vec![]);
        let r = super::find_dupes(
            &devs,
            false,
            0,
            &stop,
            |_| {},
            |d| shown.lock().unwrap().push(d),
        );
        assert!(r.complete);
        // The small files' group is shown before the big ones are read whole.
        let shown = shown.into_inner().unwrap();
        assert!(!shown[0].complete);
        let early: Vec<Vec<&str>> = shown[0]
            .groups
            .iter()
            .map(|g| g.iter().map(|d| d.name.as_str()).collect())
            .collect();
        assert_eq!(early, vec![vec!["x.txt", "y.txt"]]);
        let names: Vec<Vec<&str>> = r
            .groups
            .iter()
            .map(|g| g.iter().map(|d| d.name.as_str()).collect())
            .collect();
        assert_eq!(
            names,
            vec![
                vec!["one.bin", "two.bin", "three.bin"],
                vec!["x.txt", "y.txt"]
            ]
        );
        assert_eq!(r.groups[0][2].at, 1);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Small files' groups are shown as they're found, before the starts of the others are read.
    #[test]
    fn small_files_groups_are_shown_while_the_rest_are_compared() {
        let dir = tempfile::tempdir().unwrap();
        // 60 pairs, each of a size of its own.
        for i in 0..60 {
            let bytes = vec![i as u8; 100 + i];
            std::fs::write(dir.path().join(format!("{i}a")), &bytes).unwrap();
            std::fs::write(dir.path().join(format!("{i}b")), &bytes).unwrap();
        }
        let dev = std::sync::Arc::new(crate::device::Device::new(Box::new(crate::local::Local)));
        let devs = [(dev, crate::platform::app_path(dir.path()))];
        let stop = std::sync::atomic::AtomicBool::new(false);
        let said = std::sync::Mutex::new(vec![]);
        let r = super::find_dupes(
            &devs,
            false,
            0,
            &stop,
            |m| said.lock().unwrap().push(m),
            |d| {
                said.lock()
                    .unwrap()
                    .push(format!("shown {}", d.groups.len()))
            },
        );
        assert_eq!(r.groups.len(), 60);
        let said = said.into_inner().unwrap();
        let first = said.iter().position(|m| m.starts_with("shown")).unwrap();
        let fifty = said.iter().position(|m| m.ends_with(" 50…")).unwrap();
        assert!(first < fifty, "{said:?}");
    }

    #[test]
    fn one_file_by_two_paths_is_not_a_duplicate_of_itself() {
        let root = std::env::temp_dir().join(format!("ff-dupes-same-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("a")).unwrap();
        std::fs::create_dir_all(root.join("b")).unwrap();
        std::fs::write(root.join("a/one.txt"), "the same words").unwrap();
        // The same file in another folder: what a folder reached by two paths looks like.
        std::fs::hard_link(root.join("a/one.txt"), root.join("b/one.txt")).unwrap();
        let s = |p: std::path::PathBuf| crate::platform::app_path(&p);
        let mac = || std::sync::Arc::new(crate::device::Device::new(Box::new(crate::local::Local)));
        let devs = [(mac(), s(root.join("a"))), (mac(), s(root.join("b")))];
        let stop = std::sync::atomic::AtomicBool::new(false);
        let r = super::find_dupes(&devs, false, 0, &stop, |_| {}, |_| {});
        assert!(r.groups.is_empty(), "{:?}", r.groups);
        // A real copy beside it is still found, once.
        std::fs::write(root.join("b/copy.txt"), "the same words").unwrap();
        let r = super::find_dupes(&devs, false, 0, &stop, |_| {}, |_| {});
        let names: Vec<Vec<&str>> = r
            .groups
            .iter()
            .map(|g| g.iter().map(|d| d.name.as_str()).collect())
            .collect();
        assert_eq!(names, vec![vec!["one.txt", "copy.txt"]]);
        let _ = std::fs::remove_dir_all(&root);
    }
}
