//! Linux, folder by folder: inotify, a watch on every folder under each
//! path followed (inotify has no recursive watch).
//!
//! The kernel queues events up to `fs.inotify.max_queued_events` and then
//! drops them with one `IN_Q_OVERFLOW`, reported here as lost changes. Each
//! folder costs a watch out of `fs.inotify.max_user_watches`; a folder that
//! can't get one is reported as lost too, so the recovery scan covers it,
//! and the log says which limit to raise.

use std::collections::HashMap;
use std::ffi::{CString, OsStr};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::mpsc::UnboundedSender;

use super::{unix_now, wait_for, Batch, Msg};
use crate::indexer::crawler::IndexEvent;

const MASK: u32 = libc::IN_CREATE
    | libc::IN_DELETE
    | libc::IN_MODIFY
    | libc::IN_CLOSE_WRITE
    | libc::IN_ATTRIB
    | libc::IN_MOVED_FROM
    | libc::IN_MOVED_TO
    | libc::IN_ONLYDIR
    | libc::IN_DONT_FOLLOW
    | libc::IN_EXCL_UNLINK;

/// The inotify instance and its watches, both ways.
struct Watches {
    fd: libc::c_int,
    by_wd: HashMap<libc::c_int, PathBuf>,
    by_path: HashMap<PathBuf, libc::c_int>,
    /// Why a folder went unwatched, once per run of failures.
    failed: Option<String>,
}

impl Drop for Watches {
    fn drop(&mut self) {
        // SAFETY: the descriptor is ours and closed once.
        unsafe { libc::close(self.fd) };
    }
}

impl Watches {
    fn new() -> Result<Self, String> {
        // SAFETY: plain syscall with flags.
        let fd = unsafe { libc::inotify_init1(libc::IN_NONBLOCK | libc::IN_CLOEXEC) };
        if fd < 0 {
            return Err(format!(
                "inotify_init1: {}",
                std::io::Error::last_os_error()
            ));
        }
        Ok(Self {
            fd,
            by_wd: HashMap::new(),
            by_path: HashMap::new(),
            failed: None,
        })
    }

    fn add(&mut self, dir: &Path) -> bool {
        let Ok(c) = CString::new(dir.as_os_str().as_bytes()) else {
            return false;
        };
        // SAFETY: a valid C string and our descriptor.
        let wd = unsafe { libc::inotify_add_watch(self.fd, c.as_ptr(), MASK) };
        if wd < 0 {
            let e = std::io::Error::last_os_error();
            if e.raw_os_error() == Some(libc::ENOSPC) {
                self.failed.get_or_insert_with(|| {
                    "out of inotify watches: raise fs.inotify.max_user_watches".into()
                });
            } else if e.raw_os_error() != Some(libc::ENOENT)
                && e.raw_os_error() != Some(libc::ENOTDIR)
            {
                self.failed
                    .get_or_insert_with(|| format!("cannot watch {}: {e}", dir.display()));
            }
            return false;
        }
        if let Some(old) = self.by_wd.insert(wd, dir.to_path_buf()) {
            self.by_path.remove(&old);
        }
        self.by_path.insert(dir.to_path_buf(), wd);
        true
    }

    /// Watches `dir` and every folder under it.
    fn add_tree(&mut self, dir: &Path) {
        let mut todo = vec![dir.to_path_buf()];
        while let Some(d) = todo.pop() {
            if !self.add(&d) {
                continue;
            }
            let Ok(entries) = std::fs::read_dir(&d) else {
                continue;
            };
            for e in entries.flatten() {
                if e.file_type().is_ok_and(|t| t.is_dir()) {
                    todo.push(e.path());
                }
            }
        }
    }

    /// Stops watching what was under `dir`, which left the paths followed.
    fn remove_tree(&mut self, dir: &Path) {
        let gone: Vec<PathBuf> = self
            .by_path
            .keys()
            .filter(|p| p.starts_with(dir))
            .cloned()
            .collect();
        for p in gone {
            if let Some(wd) = self.by_path.remove(&p) {
                self.by_wd.remove(&wd);
                // SAFETY: our descriptor and one of its watches.
                unsafe { libc::inotify_rm_watch(self.fd, wd) };
            }
        }
    }

    /// `from` and what is under it are at `to` now; the kernel's watches
    /// moved with the folders.
    fn moved(&mut self, from: &Path, to: &Path) {
        let moved: Vec<(PathBuf, libc::c_int)> = self
            .by_path
            .iter()
            .filter(|(p, _)| p.starts_with(from))
            .map(|(p, wd)| (p.clone(), *wd))
            .collect();
        for (old, wd) in moved {
            self.by_path.remove(&old);
            let Ok(rest) = old.strip_prefix(from) else {
                continue;
            };
            let new = if rest.as_os_str().is_empty() {
                to.to_path_buf()
            } else {
                to.join(rest)
            };
            self.by_wd.insert(wd, new.clone());
            self.by_path.insert(new, wd);
        }
    }
}

/// One `inotify_event`, its name decoded.
#[derive(Debug, PartialEq)]
struct Raw {
    wd: libc::c_int,
    mask: u32,
    cookie: u32,
    name: PathBuf,
}

/// Parses a read's `inotify_event` records.
fn parse(buf: &[u8], out: &mut Vec<Raw>) {
    const HEAD: usize = 16;
    let mut at = 0;
    while at + HEAD <= buf.len() {
        let int = |o: usize| u32::from_ne_bytes([buf[o], buf[o + 1], buf[o + 2], buf[o + 3]]);
        let wd = int(at) as libc::c_int;
        let mask = int(at + 4);
        let cookie = int(at + 8);
        let len = int(at + 12) as usize;
        let Some(name) = buf.get(at + HEAD..at + HEAD + len) else {
            return;
        };
        let end = name.iter().position(|b| *b == 0).unwrap_or(name.len());
        out.push(Raw {
            wd,
            mask,
            cookie,
            name: PathBuf::from(OsStr::from_bytes(&name[..end])),
        });
        at += HEAD + len;
    }
}

/// Turns events into index events and keeps the watches in step: a folder
/// created or moved in is watched, one moved within is renamed, one moved
/// out is let go. A move's halves share a cookie and come back to back;
/// a lone half is a move across the edge of what is followed.
#[derive(Default)]
struct Pairing {
    from: Option<(u32, PathBuf, bool)>,
}

impl Pairing {
    fn apply(&mut self, ev: &Raw, w: &mut Watches, batch: &mut Batch) -> Option<String> {
        if ev.mask & libc::IN_Q_OVERFLOW != 0 {
            self.flush(w, batch);
            return Some("the inotify queue overflowed".into());
        }
        if ev.mask & libc::IN_IGNORED != 0 {
            if let Some(p) = w.by_wd.remove(&ev.wd) {
                w.by_path.remove(&p);
            }
            return None;
        }
        let dir = w.by_wd.get(&ev.wd)?.clone();
        if ev.name.as_os_str().is_empty() {
            return None;
        }
        let path = dir.join(&ev.name);
        let is_dir = ev.mask & libc::IN_ISDIR != 0;
        if ev.mask & libc::IN_MOVED_TO != 0 {
            match self.from.take() {
                Some((cookie, from, _)) if cookie == ev.cookie => {
                    if is_dir {
                        w.moved(&from, &path);
                    }
                    batch.push(IndexEvent::Renamed { from, to: path });
                }
                other => {
                    self.from = other;
                    self.flush(w, batch);
                    if is_dir {
                        w.add_tree(&path);
                    }
                    batch.push(IndexEvent::Created(path));
                }
            }
            return None;
        }
        self.flush(w, batch);
        if ev.mask & libc::IN_MOVED_FROM != 0 {
            self.from = Some((ev.cookie, path, is_dir));
        } else if ev.mask & libc::IN_CREATE != 0 {
            if is_dir {
                w.add_tree(&path);
            }
            batch.push(IndexEvent::Created(path));
        } else if ev.mask & libc::IN_DELETE != 0 {
            batch.push(IndexEvent::Deleted(path));
        } else if !is_dir || ev.mask & libc::IN_ATTRIB != 0 {
            batch.push(IndexEvent::Modified(path));
        }
        None
    }

    /// A move's first half with no second: moved out, so deleted.
    fn flush(&mut self, w: &mut Watches, batch: &mut Batch) {
        if let Some((_, from, is_dir)) = self.from.take() {
            if is_dir {
                w.remove_tree(&from);
            }
            batch.push(IndexEvent::Deleted(from));
        }
    }
}

pub(super) fn start(
    folders: Vec<PathBuf>,
    window: Duration,
    tx: UnboundedSender<Msg>,
    stop: Arc<AtomicBool>,
) -> Result<std::thread::JoinHandle<()>, String> {
    let mut w = Watches::new()?;
    std::thread::Builder::new()
        .name("fs-inotify".into())
        .spawn(move || {
            let since = unix_now();
            for f in &folders {
                w.add_tree(f);
            }
            tracing::info!(
                "watcher: following {} folders with inotify ({} watches)",
                folders.len(),
                w.by_wd.len()
            );
            run(w, since, window, &tx, &stop)
        })
        .map_err(|e| format!("watcher thread: {e}"))
}

fn run(mut w: Watches, since: u64, window: Duration, tx: &UnboundedSender<Msg>, stop: &AtomicBool) {
    let mut batch = Batch::default();
    let mut pairing = Pairing::default();
    let mut buf = vec![0u8; 64 * 1024];
    let mut raw = Vec::new();
    let mut since = since;
    while !stop.load(Ordering::Relaxed) {
        let mut lost = w.failed.take();
        let wait = wait_for(&batch, window);
        let mut pfd = libc::pollfd {
            fd: w.fd,
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: one valid pollfd.
        let ready = unsafe { libc::poll(&mut pfd, 1, wait.as_millis() as libc::c_int) };
        if ready > 0 {
            loop {
                // SAFETY: reads into our buffer, within its length.
                let n = unsafe { libc::read(w.fd, buf.as_mut_ptr().cast(), buf.len()) };
                if n <= 0 {
                    break;
                }
                raw.clear();
                parse(&buf[..n as usize], &mut raw);
                for ev in &raw {
                    if let Some(why) = pairing.apply(ev, &mut w, &mut batch) {
                        lost.get_or_insert(why);
                    }
                }
            }
        }
        // The second half of a move comes in the same read as the first.
        pairing.flush(&mut w, &mut batch);
        if let Some(reason) = lost.or_else(|| w.failed.take()) {
            if tx.send(Msg::Lost { since, reason }).is_err() {
                return;
            }
        }
        if batch
            .deadline(window)
            .is_some_and(|d| d <= std::time::Instant::now())
        {
            since = unix_now();
            if tx.send(Msg::Events(batch.take())).is_err() {
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(wd: i32, mask: u32, cookie: u32, name: &str) -> Vec<u8> {
        let mut name = name.as_bytes().to_vec();
        if !name.is_empty() {
            name.resize(name.len().div_ceil(16) * 16, 0);
        }
        let mut v = Vec::new();
        v.extend((wd as u32).to_ne_bytes());
        v.extend(mask.to_ne_bytes());
        v.extend(cookie.to_ne_bytes());
        v.extend((name.len() as u32).to_ne_bytes());
        v.extend(name);
        v
    }

    fn events(b: &mut Batch) -> Vec<String> {
        b.take().iter().map(|e| format!("{e:?}")).collect()
    }

    #[test]
    fn follows_changes_and_folders_made_moved_and_removed() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_path_buf();
        std::fs::create_dir_all(root.join("a/b")).unwrap();
        let mut w = Watches::new().unwrap();
        w.add_tree(&root);
        assert_eq!(w.by_wd.len(), 3);
        let wd = |w: &Watches, p: &Path| w.by_path[p];

        let mut buf = Vec::new();
        buf.extend(record(
            wd(&w, &root),
            libc::IN_MOVED_FROM | libc::IN_ISDIR,
            7,
            "a",
        ));
        buf.extend(record(
            wd(&w, &root),
            libc::IN_MOVED_TO | libc::IN_ISDIR,
            7,
            "c",
        ));
        buf.extend(record(wd(&w, &root.join("a/b")), libc::IN_CREATE, 0, "f"));
        buf.extend(record(wd(&w, &root), libc::IN_MOVED_FROM, 9, "gone"));
        buf.extend(record(wd(&w, &root), libc::IN_Q_OVERFLOW, 0, ""));
        let mut raw = Vec::new();
        parse(&buf, &mut raw);
        assert_eq!(raw.len(), 5);
        assert_eq!(raw[0].name, PathBuf::from("a"));

        let mut batch = Batch::default();
        let mut pairing = Pairing::default();
        let mut lost = None;
        for ev in &raw {
            if let Some(why) = pairing.apply(ev, &mut w, &mut batch) {
                lost = Some(why);
            }
        }
        pairing.flush(&mut w, &mut batch);
        assert!(lost.is_some());
        // The rename moved the watches: the file event under the moved
        // folder is named where it is now.
        assert_eq!(
            events(&mut batch),
            [
                format!(
                    "{:?}",
                    IndexEvent::Renamed {
                        from: root.join("a"),
                        to: root.join("c")
                    }
                ),
                format!("{:?}", IndexEvent::Created(root.join("c/b/f"))),
                format!("{:?}", IndexEvent::Deleted(root.join("gone"))),
            ]
        );
        assert!(w.by_path.contains_key(&root.join("c/b")));
    }

    #[test]
    fn follows_a_change_as_it_happens() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_path_buf();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let stop = Arc::new(AtomicBool::new(false));
        let t = start(
            vec![root.clone()],
            Duration::from_millis(50),
            tx,
            Arc::clone(&stop),
        )
        .unwrap();
        std::thread::sleep(Duration::from_millis(200));
        std::fs::create_dir(root.join("d")).unwrap();
        std::thread::sleep(Duration::from_millis(200));
        std::fs::write(root.join("d/new.txt"), b"x").unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        let mut seen = false;
        while !seen && std::time::Instant::now() < deadline {
            match rx.try_recv() {
                Ok(Msg::Events(evs)) => {
                    seen = evs.iter().any(|e| {
                        matches!(e, IndexEvent::Created(p) | IndexEvent::Modified(p)
                            if p.ends_with("d/new.txt"))
                    })
                }
                Ok(Msg::Lost { .. }) => {}
                Err(_) => std::thread::sleep(Duration::from_millis(20)),
            }
        }
        stop.store(true, Ordering::Relaxed);
        t.join().unwrap();
        assert!(seen, "no event for the new file");
    }
}
