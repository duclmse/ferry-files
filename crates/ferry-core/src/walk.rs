//! The files under a folder, all of them, for quick open (and searching in them): the
//! computer's folders are read side by side (`ignore`'s walk), a device's one at a time. Files
//! come in batches as they're found, their paths relative to the folder, with "/" between names.

use crate::device::Device;
use crate::platform;
use ignore::{WalkBuilder, WalkState};
use std::collections::{HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

/// Folders not gone into: what tools make, big, and not looked in by name. fsd's code index
/// leaves them out too.
pub const SKIPPED: &[&str] = fs_protocol::code::SKIPPED;
/// How many of the computer's files are listed at most, and as many folders read: a disk's top,
/// or links that lead round and round, still end.
pub const MOST_FILES: usize = 500_000;
/// A device's limits, as each folder is a round trip to it.
pub const DEVICE_FILES: usize = 20_000;
const DEVICE_DIRS: usize = 2_000;
/// How many files a batch holds at most, and how long one is filled.
const BATCH: usize = 4_096;
const EVERY: Duration = Duration::from_millis(30);

/// What a walk of the computer's folders takes in.
#[derive(Clone, Copy, Debug)]
pub struct Options {
    /// Hidden files and folders too: a dot name, or marked hidden by the system.
    pub hidden: bool,
    /// What git ignores is left out: `.gitignore`, `.git/info/exclude` and the user's own list,
    /// in a git project. So is what `.ignore` and `.rgignore` files leave out, in any folder,
    /// as ripgrep reads them: they come before git's, and can let back in what git ignores
    /// (`!name`). fsd's code index does the same: change them together.
    pub ignore_rules: bool,
    /// Folders not gone into, by name.
    pub skip: &'static [&'static str],
    pub max_files: usize,
    /// Links are followed, to files and into folders, wherever they lead. Without, they're left
    /// out, and so is all that's not a regular file (a pipe, a socket, a device).
    pub follow_links: bool,
}

impl Options {
    /// Quick open's: what git ignores is found too (`.env`).
    pub fn quick(hidden: bool) -> Options {
        Options {
            hidden,
            ignore_rules: false,
            skip: SKIPPED,
            max_files: MOST_FILES,
            follow_links: true,
        }
    }
}

/// Some files' paths, in one block of text.
#[derive(Debug, Default)]
pub struct Batch {
    text: String,
    /// Where each path ends in `text`.
    ends: Vec<u32>,
}

impl Batch {
    pub fn push(&mut self, path: &str) {
        self.text.push_str(path);
        self.ends.push(self.text.len() as u32);
    }

    pub fn len(&self) -> usize {
        self.ends.len()
    }

    pub fn is_empty(&self) -> bool {
        self.ends.is_empty()
    }

    /// The `i`th path; panics past the last.
    pub fn get(&self, i: usize) -> &str {
        let start = match i {
            0 => 0,
            i => self.ends[i - 1] as usize,
        };
        &self.text[start..self.ends[i] as usize]
    }

    pub fn paths(&self) -> impl Iterator<Item = &str> {
        (0..self.len()).map(|i| self.get(i))
    }
}

/// How a walk ended.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Walked {
    /// There were more than the limit, and the rest weren't listed.
    pub limited: bool,
    /// How many folders (or files) under the root couldn't be read.
    pub unread: usize,
}

/// The only files a walk lists, where it isn't to list all: `files`, and all that's under
/// `folders` (paths from the root, "/" between names).
pub(crate) struct Only {
    files: HashSet<String>,
    folders: HashSet<String>,
    /// The folders on the way to those.
    above: HashSet<String>,
    /// And the files anywhere whose paths this takes.
    also: Option<fn(&str) -> bool>,
}

impl Only {
    #[cfg_attr(not(feature = "fsd"), allow(dead_code))]
    pub(crate) fn new(
        files: impl IntoIterator<Item = String>,
        folders: impl IntoIterator<Item = String>,
    ) -> Only {
        let files: HashSet<String> = files.into_iter().collect();
        let folders: HashSet<String> = folders.into_iter().collect();
        let mut above = HashSet::new();
        for path in files.iter().chain(&folders) {
            for (at, _) in path.match_indices('/') {
                above.insert(path[..at].to_string());
            }
        }
        Only {
            files,
            folders,
            above,
            also: None,
        }
    }

    /// And the files `also` takes, in any folder.
    #[cfg_attr(not(feature = "fsd"), allow(dead_code))]
    pub(crate) fn and_also(self, also: fn(&str) -> bool) -> Only {
        Only {
            also: Some(also),
            ..self
        }
    }

    fn takes(&self, path: &str, dir: bool) -> bool {
        if !self.folders.is_empty()
            && (self.folders.contains("")
                || self.folders.contains(path)
                || path
                    .match_indices('/')
                    .any(|(at, _)| self.folders.contains(&path[..at])))
        {
            return true;
        }
        if dir {
            self.also.is_some() || self.above.contains(path)
        } else {
            self.files.contains(path) || self.also.is_some_and(|also| also(path))
        }
    }
}

/// One thread's files, passed on when there are enough or they've waited.
struct Filling<'a> {
    batch: Batch,
    sent: Option<Instant>,
    stop: &'a AtomicBool,
    emit: &'a (dyn Fn(Batch) + Sync),
}

impl Filling<'_> {
    fn send(&mut self) {
        if !self.batch.is_empty() && !self.stop.load(Ordering::Relaxed) {
            (self.emit)(std::mem::take(&mut self.batch));
            self.sent = Some(Instant::now());
        }
    }

    /// Sends what's there if it's full, is the first, or has waited.
    fn due(&mut self) {
        if self.batch.len() >= BATCH || self.sent.is_none_or(|t| t.elapsed() >= EVERY) {
            self.send();
        }
    }
}

impl Drop for Filling<'_> {
    fn drop(&mut self) {
        self.send();
    }
}

/// The files under the computer's folder `root` (an app path), read on several threads until
/// all are listed, the limit is reached or `stop` is set. Links are followed or left out as
/// `options` say; followed, as a folder's listing follows them, but not back to a folder they're
/// in. Fails when `root` can't be read; a folder further down that can't be is passed over.
pub fn on_disk(
    root: &str,
    options: Options,
    stop: &AtomicBool,
    emit: &(dyn Fn(Batch) + Sync),
) -> Result<Walked, String> {
    on_disk_of(root, options, None, stop, emit)
}

/// `on_disk`, listing only what `only` takes where it's given: by the same rules, and without
/// going into the other folders.
pub(crate) fn on_disk_of(
    root: &str,
    options: Options,
    only: Option<Only>,
    stop: &AtomicBool,
    emit: &(dyn Fn(Batch) + Sync),
) -> Result<Walked, String> {
    let fail = |e: std::io::Error| format!("{}: {e}", platform::shown(root));
    // The folder a link leads to, or the walk would take the link for a file.
    let top = std::fs::canonicalize(platform::native(root)).map_err(fail)?;
    std::fs::read_dir(&top).map_err(fail)?;
    let (files, dirs) = (AtomicUsize::new(0), AtomicUsize::new(0));
    let limited = AtomicBool::new(false);
    let unread = AtomicUsize::new(0);
    let Options {
        hidden,
        ignore_rules,
        skip,
        max_files,
        follow_links,
    } = options;
    let from = top.clone();
    let mut walk = WalkBuilder::new(&top);
    if ignore_rules {
        walk.add_custom_ignore_filename(fs_protocol::code::RGIGNORE);
    }
    walk.hidden(false)
        .ignore(ignore_rules)
        .parents(ignore_rules)
        .git_ignore(ignore_rules)
        .git_exclude(ignore_rules)
        .git_global(ignore_rules)
        .follow_links(follow_links)
        .filter_entry(move |e| {
            if let Some(only) = &only
                && let Ok(path) = e.path().strip_prefix(&from)
                && !path.as_os_str().is_empty()
                && !only.takes(
                    &platform::relative(path),
                    e.file_type().is_some_and(|t| t.is_dir()),
                )
            {
                return false;
            }
            let name = e.file_name().as_encoded_bytes();
            if e.file_type().is_some_and(|t| t.is_dir())
                && skip.iter().any(|s| s.as_bytes() == name)
            {
                return false;
            }
            hidden
                || !(name.starts_with(b".")
                    || platform::HIDDEN_FLAG
                        && e.metadata().is_ok_and(|m| crate::local::flagged_hidden(&m)))
        })
        .build_parallel()
        .run(|| {
            let mut filling = Filling {
                batch: Batch::default(),
                sent: None,
                stop,
                emit,
            };
            let (top, files, dirs, limited) = (&top, &files, &dirs, &limited);
            let unread = &unread;
            Box::new(move |entry| {
                if stop.load(Ordering::Relaxed) || limited.load(Ordering::Relaxed) {
                    return WalkState::Quit;
                }
                // A broken link, or a folder that can't be read.
                let Ok(entry) = entry else {
                    unread.fetch_add(1, Ordering::Relaxed);
                    return WalkState::Continue;
                };
                let over = if entry.file_type().is_some_and(|t| t.is_dir()) {
                    filling.due();
                    dirs.fetch_add(1, Ordering::Relaxed) >= max_files
                } else {
                    if !follow_links && !entry.file_type().is_some_and(|t| t.is_file()) {
                        return WalkState::Continue;
                    }
                    let Ok(path) = entry.path().strip_prefix(top) else {
                        return WalkState::Continue;
                    };
                    let over = files.fetch_add(1, Ordering::Relaxed) >= max_files;
                    if !over {
                        filling.batch.push(&platform::relative(path));
                        filling.due();
                    }
                    over
                };
                if over {
                    limited.store(true, Ordering::Relaxed);
                    return WalkState::Quit;
                }
                WalkState::Continue
            })
        });
    Ok(Walked {
        limited: limited.into_inner(),
        unread: unread.into_inner(),
    })
}

/// The files under `root` on `dev`, a folder at a time and the nearest first: a phone, a
/// server, or a folder in an archive. Each folder's files are passed on as it's read.
pub fn through(
    dev: &Device,
    root: &str,
    hidden: bool,
    stop: &AtomicBool,
    emit: &(dyn Fn(Batch) + Sync),
) -> Result<Walked, String> {
    let top = format!("{}/", root.trim_end_matches('/'));
    let mut dirs = VecDeque::from([root.to_string()]);
    let (mut read, mut files) = (0, 0);
    while let Some(dir) = dirs.pop_front() {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        if read >= DEVICE_DIRS || files >= DEVICE_FILES {
            return Ok(Walked {
                limited: true,
                unread: 0,
            });
        }
        let list = match dev.listdir(&dir) {
            Ok(list) => list,
            Err(e) if read == 0 => return Err(e.to_string()),
            Err(_) => vec![],
        };
        read += 1;
        let mut batch = Batch::default();
        for e in list {
            if !hidden && e.is_hidden() {
                continue;
            }
            if e.dir {
                if !SKIPPED.contains(&e.name.as_str()) {
                    dirs.push_back(e.path);
                }
            } else {
                batch.push(e.path.strip_prefix(&top).unwrap_or(&e.path));
            }
        }
        files += batch.len();
        if !batch.is_empty() {
            emit(batch);
        }
    }
    Ok(Walked::default())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::Mutex;

    /// A scratch folder holding `files`, removed when dropped.
    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str, files: &[&str]) -> Folder {
            let dir =
                std::env::temp_dir().join(format!("ferry-walk-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            let folder = Folder(dir);
            for f in files {
                folder.write(f, "");
            }
            folder
        }

        fn write(&self, file: &str, text: &str) {
            let p = self.0.join(file);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        }

        fn path(&self) -> String {
            platform::app_path(&self.0)
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn walk(root: &str, options: Options) -> (Vec<String>, Walked) {
        let out = Mutex::new(vec![]);
        let end = on_disk(root, options, &AtomicBool::new(false), &|b| {
            out.lock().unwrap().extend(b.paths().map(str::to_string))
        })
        .unwrap();
        let mut out = out.into_inner().unwrap();
        out.sort();
        (out, end)
    }

    #[test]
    fn a_batch_keeps_each_path() {
        let mut b = Batch::default();
        for p in ["a", "", "é/日.txt"] {
            b.push(p);
        }
        assert_eq!(b.paths().collect::<Vec<_>>(), ["a", "", "é/日.txt"]);
    }

    #[test]
    fn a_walk_of_some_files_lists_those_by_the_same_rules() {
        let f = Folder::new(
            "only",
            &[
                "a",
                "b",
                "d/e/f",
                "d/g",
                "all/h",
                "all/i/j",
                "all/out/k",
                ".l",
            ],
        );
        std::fs::create_dir_all(f.0.join(".git")).unwrap();
        f.write(".gitignore", "out/\n");
        let only = Only::new(
            ["a", "d/e/f", "gone", "all/out/k", ".l"].map(String::from),
            ["all".to_string()],
        );
        let options = Options {
            ignore_rules: true,
            ..Options::quick(false)
        };
        let out = Mutex::new(vec![]);
        let root = f.path();
        on_disk_of(&root, options, Some(only), &AtomicBool::new(false), &|b| {
            out.lock().unwrap().extend(b.paths().map(str::to_string))
        })
        .unwrap();
        let mut out = out.into_inner().unwrap();
        out.sort();
        assert_eq!(out, ["a", "all/h", "all/i/j", "d/e/f"]);
    }

    #[test]
    fn what_git_ignores_is_listed_unless_its_rules_are_asked_for() {
        let f = Folder::new(
            "git",
            &[
                "src/kept.rs",
                "out/made.rs",
                ".env",
                "target/debug/x",
                "node_modules/y/z.js",
                "src/target",
            ],
        );
        std::fs::create_dir_all(f.0.join(".git/info")).unwrap();
        f.write(".git/config", "");
        f.write(".git/info/exclude", "kept-out.rs\n");
        f.write("kept-out.rs", "");
        f.write(".gitignore", "out/\n.env\n");
        let root = f.path();
        assert_eq!(
            walk(&root, Options::quick(true)).0,
            [
                ".env",
                ".gitignore",
                "kept-out.rs",
                "out/made.rs",
                "src/kept.rs",
                // A file of a skipped folder's name is a file.
                "src/target",
            ]
        );
        assert_eq!(
            walk(&root, Options::quick(false)).0,
            ["kept-out.rs", "out/made.rs", "src/kept.rs", "src/target"]
        );
        let git = Options {
            ignore_rules: true,
            ..Options::quick(true)
        };
        assert_eq!(
            walk(&root, git).0,
            [".gitignore", "src/kept.rs", "src/target"]
        );
        // The project's rules hold in a folder of it too.
        f.write("src/.env", "");
        assert_eq!(walk(&format!("{root}/src"), git).0, ["kept.rs", "target"]);
        // A skipped folder is read when it's the one asked for.
        assert_eq!(
            walk(&format!("{root}/target"), Options::quick(false)).0,
            ["debug/x"]
        );
    }

    #[test]
    fn ignore_files_hold_outside_git_and_come_before_it() {
        let f = Folder::new("ignore", &["a.log", "b.log", "c.txt", "d/a.log", "d/e.txt"]);
        f.write(".ignore", "*.log\n");
        f.write("d/.rgignore", "!a.log\ne.txt\n");
        let root = f.path();
        let by_rules = Options {
            ignore_rules: true,
            ..Options::quick(false)
        };
        // git's own are for a git project alone.
        f.write(".gitignore", "c.txt\n");
        assert_eq!(walk(&root, by_rules).0, ["c.txt", "d/a.log"]);
        std::fs::create_dir_all(f.0.join(".git")).unwrap();
        assert_eq!(walk(&root, by_rules).0, ["d/a.log"]);
        f.write(".ignore", "!c.txt\n");
        assert_eq!(
            walk(&root, by_rules).0,
            ["a.log", "b.log", "c.txt", "d/a.log"]
        );
        // The rules of the folders above hold too.
        f.write(".ignore", "d/x.txt\n");
        f.write("d/x.txt", "");
        assert_eq!(walk(&format!("{root}/d"), by_rules).0, ["a.log"]);
        assert_eq!(walk(&root, Options::quick(false)).0.len(), 6);
    }

    #[test]
    fn stops_at_the_limit_and_when_told() {
        let names: Vec<String> = (0..60).map(|i| format!("d{}/f{i}", i % 5)).collect();
        let f = Folder::new(
            "limit",
            &names.iter().map(String::as_str).collect::<Vec<_>>(),
        );
        let few = |max_files| Options {
            max_files,
            ..Options::quick(true)
        };
        let (got, end) = walk(&f.path(), few(10));
        assert_eq!((got.len(), end.limited), (10, true));
        let (got, end) = walk(&f.path(), few(60));
        assert_eq!((got.len(), end.limited), (60, false));
        // Stopped before it starts: nothing is passed on.
        on_disk(&f.path(), few(100), &AtomicBool::new(true), &|_| {
            panic!("listed after being stopped")
        })
        .unwrap();
        assert!(
            on_disk(
                &format!("{}/none", f.path()),
                few(1),
                &AtomicBool::new(false),
                &|_| {}
            )
            .is_err()
        );
    }

    #[cfg(unix)]
    #[test]
    fn links_are_followed_but_not_round() {
        use std::os::unix::fs::symlink;
        use std::path::Path;
        let out = Folder::new("outside", &["far.txt"]);
        let f = Folder::new("links", &["a/one.txt", "b/two.txt"]);
        symlink(&out.0, f.0.join("out")).unwrap();
        symlink(Path::new(".."), f.0.join("a/up")).unwrap();
        symlink(Path::new("nowhere"), f.0.join("broken")).unwrap();
        symlink(Path::new("one.txt"), f.0.join("a/same")).unwrap();
        let (got, end) = walk(&f.path(), Options::quick(true));
        assert_eq!(got, ["a/one.txt", "a/same", "b/two.txt", "out/far.txt"]);
        assert!(!end.limited);
        // Left out: each file is found where it is, and nothing outside.
        let stay = Options {
            follow_links: false,
            ..Options::quick(true)
        };
        assert_eq!(walk(&f.path(), stay).0, ["a/one.txt", "b/two.txt"]);
        // A folder that is a link is read.
        symlink(&out.0, f.0.join("link")).unwrap();
        let link = format!("{}/link", f.path());
        assert_eq!(walk(&link, Options::quick(true)).0, ["far.txt"]);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn what_the_system_hides_is_hidden() {
        let f = Folder::new("flag", &["shown/a", "flagged/b", "c"]);
        for p in ["flagged", "c"] {
            let done = std::process::Command::new("chflags")
                .arg("hidden")
                .arg(f.0.join(p))
                .status()
                .unwrap();
            assert!(done.success());
        }
        assert_eq!(walk(&f.path(), Options::quick(false)).0, ["shown/a"]);
        assert_eq!(walk(&f.path(), Options::quick(true)).0.len(), 3);
    }

    #[test]
    fn a_device_is_read_folder_by_folder() {
        let f = Folder::new(
            "device",
            &["b.txt", "x/y/z.txt", ".env", "target/no", "x/a.txt"],
        );
        let dev = Device::new(Box::new(crate::local::Local));
        let read = |hidden| {
            let out = Mutex::new(vec![]);
            let end = through(&dev, &f.path(), hidden, &AtomicBool::new(false), &|b| {
                let mut b: Vec<String> = b.paths().map(str::to_string).collect();
                b.sort();
                out.lock().unwrap().push(b)
            })
            .unwrap();
            assert!(!end.limited);
            out.into_inner().unwrap()
        };
        assert_eq!(
            read(false),
            [vec!["b.txt"], vec!["x/a.txt"], vec!["x/y/z.txt"]]
        );
        assert_eq!(read(true)[0], [".env", "b.txt"]);
    }
}
