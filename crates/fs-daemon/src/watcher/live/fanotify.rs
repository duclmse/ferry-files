//! Linux, a whole disk at a time: fanotify with a mark on each watch path's
//! file system (`FAN_MARK_FILESYSTEM`, Linux 5.9 or later for the names of
//! changed entries), which reports every change on it for one reader, as
//! the USN journal does on Windows.
//!
//! It needs CAP_SYS_ADMIN, to mark a file system, and CAP_DAC_READ_SEARCH,
//! to turn the folder handles events carry into paths
//! (`open_by_handle_at`): root, or a program given both (`watcher.elevate`).
//! Without them, or on a file system fanotify can't mark (a btrfs
//! subvolume, FUSE, a network share), the caller follows those watch paths
//! folder by folder. An event names its folder by handle and the entry by
//! name; a move's halves aren't paired, so a move is a delete and a create,
//! which `process_event` turns into a walk of a moved folder. The queue's
//! overflow is reported as lost changes.

use std::collections::HashMap;
use std::ffi::{CStr, CString, OsStr};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::mpsc::UnboundedSender;

use super::{unix_now, wait_for, Batch, Msg};
use crate::indexer::crawler::IndexEvent;

const MASK: u64 = libc::FAN_CREATE
    | libc::FAN_DELETE
    | libc::FAN_MOVED_FROM
    | libc::FAN_MOVED_TO
    | libc::FAN_MODIFY
    | libc::FAN_CLOSE_WRITE
    | libc::FAN_ATTRIB
    | libc::FAN_ONDIR;

/// Folder handles resolved to paths, until a folder moves or goes.
const CACHED_DIRS: usize = 4096;

/// A marked file system: a descriptor on it for `open_by_handle_at`, and the
/// watch paths on it, resolved and as configured.
struct Fs {
    fsid: [i32; 2],
    mount: libc::c_int,
    prefixes: Vec<(PathBuf, PathBuf)>,
}

struct Notify {
    fd: libc::c_int,
    disks: Vec<Fs>,
    dirs: HashMap<Vec<u8>, PathBuf>,
}

impl Drop for Notify {
    fn drop(&mut self) {
        // SAFETY: descriptors this owns, closed once.
        unsafe {
            for d in &self.disks {
                libc::close(d.mount);
            }
            libc::close(self.fd);
        }
    }
}

fn fsid_of(path: &CStr) -> Option<[i32; 2]> {
    // SAFETY: statfs fills the struct it is given, on a valid C string;
    // `fsid_t` is two ints whose fields libc keeps private.
    unsafe {
        let mut s: libc::statfs = std::mem::zeroed();
        if libc::statfs(path.as_ptr(), &mut s) != 0 {
            return None;
        }
        Some(std::mem::transmute::<libc::fsid_t, [i32; 2]>(s.f_fsid))
    }
}

/// Marks the file systems of `roots` it can and starts reading them.
/// Returns the roots it follows; the rest are the caller's.
pub(super) fn start(
    roots: &[PathBuf],
    window: Duration,
    tx: &UnboundedSender<Msg>,
    stop: &Arc<AtomicBool>,
) -> (Vec<PathBuf>, Option<std::thread::JoinHandle<()>>) {
    // SAFETY: plain syscall with flags.
    let fd = unsafe {
        libc::fanotify_init(
            libc::FAN_CLASS_NOTIF
                | libc::FAN_CLOEXEC
                | libc::FAN_NONBLOCK
                | libc::FAN_REPORT_DFID_NAME,
            (libc::O_RDONLY | libc::O_LARGEFILE) as libc::c_uint,
        )
    };
    if fd < 0 {
        let e = std::io::Error::last_os_error();
        let why = match e.raw_os_error() {
            Some(libc::EPERM) => {
                "needs CAP_SYS_ADMIN (run as root, or set watcher.elevate)".to_string()
            }
            Some(libc::EINVAL) => "this kernel is older than Linux 5.9".to_string(),
            _ => e.to_string(),
        };
        tracing::info!("watcher: no fanotify ({why}); following folder by folder");
        return (Vec::new(), None);
    }
    let mut n = Notify {
        fd,
        disks: Vec::new(),
        dirs: HashMap::new(),
    };
    let mut covered = Vec::new();
    let mut by_dev: HashMap<u64, Option<usize>> = HashMap::new();
    for root in roots {
        let Ok(meta) = std::fs::metadata(root) else {
            continue;
        };
        let slot = match by_dev.get(&meta.dev()) {
            Some(slot) => *slot,
            None => {
                let slot = mark(&mut n, root);
                by_dev.insert(meta.dev(), slot);
                slot
            }
        };
        let Some(i) = slot else { continue };
        let Ok(real) = root.canonicalize() else {
            continue;
        };
        n.disks[i].prefixes.push((real, root.clone()));
        covered.push(root.clone());
    }
    if covered.is_empty() {
        return (covered, None);
    }
    tracing::info!(
        "watcher: following {} file systems with fanotify",
        n.disks.len()
    );
    let (tx, stop) = (tx.clone(), Arc::clone(stop));
    match std::thread::Builder::new()
        .name("fs-fanotify".into())
        .spawn(move || run(n, window, &tx, &stop))
    {
        Ok(t) => (covered, Some(t)),
        Err(e) => {
            tracing::warn!("watcher: fanotify thread: {e}");
            (Vec::new(), None)
        }
    }
}

/// Marks `root`'s file system; its index in `n.disks`.
fn mark(n: &mut Notify, root: &Path) -> Option<usize> {
    let c = CString::new(root.as_os_str().as_bytes()).ok()?;
    // SAFETY: our descriptor and a valid C string.
    let r = unsafe {
        libc::fanotify_mark(
            n.fd,
            libc::FAN_MARK_ADD | libc::FAN_MARK_FILESYSTEM,
            MASK,
            libc::AT_FDCWD,
            c.as_ptr(),
        )
    };
    if r != 0 {
        tracing::info!(
            "watcher: fanotify can't follow the disk of {} ({}); following it folder by folder",
            root.display(),
            std::io::Error::last_os_error()
        );
        return None;
    }
    let fsid = fsid_of(&c)?;
    // SAFETY: a valid C string; the descriptor is kept in `n` and closed
    // with it.
    let mount = unsafe {
        libc::open(
            c.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC,
        )
    };
    if mount < 0 {
        return None;
    }
    n.disks.push(Fs {
        fsid,
        mount,
        prefixes: Vec::new(),
    });
    Some(n.disks.len() - 1)
}

/// One event: its mask and the info record naming the folder and entry.
#[derive(Debug, PartialEq)]
struct Raw {
    mask: u64,
    fsid: [i32; 2],
    /// `struct file_handle`: its byte count, type and bytes, as the kernel
    /// wrote them.
    handle: Vec<u8>,
    name: PathBuf,
}

/// Parses a read's `fanotify_event_metadata` records, keeping each one's
/// folder-and-name record; overflow comes back as an event without one.
fn parse(buf: &[u8], out: &mut Vec<Raw>) {
    let u16_at = |o: usize| u16::from_ne_bytes([buf[o], buf[o + 1]]);
    let u32_at = |o: usize| u32::from_ne_bytes([buf[o], buf[o + 1], buf[o + 2], buf[o + 3]]);
    let i32_at = |o: usize| u32_at(o) as i32;
    let mut at = 0;
    while at + 24 <= buf.len() {
        let len = u32_at(at) as usize;
        let meta_len = u16_at(at + 6) as usize;
        if len < 24 || at + len > buf.len() {
            return;
        }
        let mut mask_bytes = [0u8; 8];
        mask_bytes.copy_from_slice(&buf[at + 8..at + 16]);
        let mask = u64::from_ne_bytes(mask_bytes);
        let mut raw = Raw {
            mask,
            fsid: [0, 0],
            handle: Vec::new(),
            name: PathBuf::new(),
        };
        let mut info = at + meta_len;
        while info + 4 <= at + len {
            let kind = buf[info];
            let info_len = u16_at(info + 2) as usize;
            if info_len < 4 || info + info_len > at + len {
                break;
            }
            if kind == libc::FAN_EVENT_INFO_TYPE_DFID_NAME && info_len >= 4 + 8 + 8 {
                raw.fsid = [i32_at(info + 4), i32_at(info + 8)];
                let h = info + 12;
                let bytes = u32_at(h) as usize;
                let end = h + 8 + bytes;
                if end <= info + info_len {
                    raw.handle = buf[h..end].to_vec();
                    let name = &buf[end..info + info_len];
                    let stop = name.iter().position(|b| *b == 0).unwrap_or(name.len());
                    raw.name = PathBuf::from(OsStr::from_bytes(&name[..stop]));
                }
            }
            info += info_len;
        }
        out.push(raw);
        at += len;
    }
}

impl Notify {
    /// The folder a handle names, as a watch path's path; `None` when it is
    /// gone (its own delete names it from its parent) or outside them.
    fn folder(&mut self, fsid: [i32; 2], handle: &[u8]) -> Option<PathBuf> {
        let disk = self.disks.iter().find(|d| d.fsid == fsid)?;
        let real = match self.dirs.get(handle) {
            Some(p) => p.clone(),
            None => {
                // `file_handle` is followed by its bytes; keep it aligned.
                let mut words = vec![0u64; handle.len().div_ceil(8)];
                // SAFETY: `words` holds at least `handle.len()` bytes.
                unsafe {
                    std::ptr::copy_nonoverlapping(
                        handle.as_ptr(),
                        words.as_mut_ptr().cast::<u8>(),
                        handle.len(),
                    );
                }
                // SAFETY: a handle the kernel wrote, on a descriptor of its
                // file system; the descriptor returned is closed below.
                let fd = unsafe {
                    libc::open_by_handle_at(
                        disk.mount,
                        words.as_mut_ptr().cast::<libc::file_handle>(),
                        libc::O_PATH | libc::O_CLOEXEC,
                    )
                };
                if fd < 0 {
                    return None;
                }
                let link = std::fs::read_link(format!("/proc/self/fd/{fd}"));
                // SAFETY: the descriptor opened above.
                unsafe { libc::close(fd) };
                let real = link.ok()?;
                if self.dirs.len() >= CACHED_DIRS {
                    self.dirs.clear();
                }
                self.dirs.insert(handle.to_vec(), real.clone());
                real
            }
        };
        disk.prefixes.iter().find_map(|(r, root)| {
            real.strip_prefix(r).ok().map(|rest| {
                if rest.as_os_str().is_empty() {
                    root.clone()
                } else {
                    root.join(rest)
                }
            })
        })
    }

    fn apply(&mut self, ev: &Raw, batch: &mut Batch) -> Option<String> {
        if ev.mask & libc::FAN_Q_OVERFLOW != 0 {
            return Some("the fanotify queue overflowed".into());
        }
        if ev.handle.is_empty() || ev.name.as_os_str().is_empty() || ev.name == Path::new(".") {
            return None;
        }
        let is_dir = ev.mask & libc::FAN_ONDIR != 0;
        let gone = ev.mask & (libc::FAN_DELETE | libc::FAN_MOVED_FROM) != 0;
        if is_dir && gone {
            // Its handle may now name a folder elsewhere, or none.
            self.dirs.clear();
        }
        let path = self.folder(ev.fsid, &ev.handle)?.join(&ev.name);
        let event = if gone {
            IndexEvent::Deleted(path)
        } else if ev.mask & (libc::FAN_CREATE | libc::FAN_MOVED_TO) != 0 {
            IndexEvent::Created(path)
        } else {
            IndexEvent::Modified(path)
        };
        batch.push(event);
        None
    }
}

fn run(mut n: Notify, window: Duration, tx: &UnboundedSender<Msg>, stop: &AtomicBool) {
    let mut since = unix_now();
    let mut batch = Batch::default();
    let mut buf = vec![0u8; 256 * 1024];
    let mut raw = Vec::new();
    while !stop.load(Ordering::Relaxed) {
        let mut lost = None;
        let wait = wait_for(&batch, window);
        let mut pfd = libc::pollfd {
            fd: n.fd,
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: one valid pollfd.
        let ready = unsafe { libc::poll(&mut pfd, 1, wait.as_millis() as libc::c_int) };
        if ready > 0 {
            loop {
                // SAFETY: reads into our buffer, within its length.
                let got = unsafe { libc::read(n.fd, buf.as_mut_ptr().cast(), buf.len()) };
                if got <= 0 {
                    break;
                }
                raw.clear();
                parse(&buf[..got as usize], &mut raw);
                for ev in &raw {
                    if let Some(why) = n.apply(ev, &mut batch) {
                        lost.get_or_insert(why);
                    }
                }
            }
        }
        if let Some(reason) = lost {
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

    /// A `fanotify_event_metadata` with one folder-and-name record.
    fn record(mask: u64, fsid: [i32; 2], handle: &[u8], name: &str) -> Vec<u8> {
        let mut info = vec![libc::FAN_EVENT_INFO_TYPE_DFID_NAME, 0, 0, 0];
        info.extend(fsid[0].to_ne_bytes());
        info.extend(fsid[1].to_ne_bytes());
        info.extend((handle.len() as u32).to_ne_bytes());
        info.extend(1i32.to_ne_bytes());
        info.extend(handle);
        info.extend(name.as_bytes());
        info.push(0);
        info.resize(info.len().div_ceil(4) * 4, 0);
        let info_len = info.len() as u16;
        info[2..4].copy_from_slice(&info_len.to_ne_bytes());
        let mut v = Vec::new();
        v.extend(((24 + info.len()) as u32).to_ne_bytes());
        v.extend([libc::FANOTIFY_METADATA_VERSION, 0]);
        v.extend(24u16.to_ne_bytes());
        v.extend(mask.to_ne_bytes());
        v.extend(libc::FAN_NOFD.to_ne_bytes());
        v.extend(0i32.to_ne_bytes());
        v.extend(info);
        v
    }

    #[test]
    fn parses_folder_and_name_records() {
        let mut buf = record(libc::FAN_CREATE, [3, 4], &[9, 9, 9, 9], "new.txt");
        buf.extend(record(
            libc::FAN_DELETE | libc::FAN_ONDIR,
            [3, 4],
            &[7; 8],
            "old",
        ));
        let mut out = Vec::new();
        parse(&buf, &mut out);
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].mask, libc::FAN_CREATE);
        assert_eq!(out[0].fsid, [3, 4]);
        assert_eq!(out[0].handle.len(), 8 + 4);
        assert_eq!(out[0].name, PathBuf::from("new.txt"));
        assert_eq!(out[1].name, PathBuf::from("old"));
    }

    #[test]
    fn overflow_is_reported_as_lost() {
        let mut n = Notify {
            fd: -1,
            disks: Vec::new(),
            dirs: HashMap::new(),
        };
        let mut batch = Batch::default();
        let ev = Raw {
            mask: libc::FAN_Q_OVERFLOW,
            fsid: [0, 0],
            handle: Vec::new(),
            name: PathBuf::new(),
        };
        assert!(n.apply(&ev, &mut batch).is_some());
        std::mem::forget(n);
    }
}
