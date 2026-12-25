//! Following a few folders for changes: the ones the app shows, whether or not fsd runs or
//! follows their disk. Only what's directly in each, never below it.

use super::*;
use std::collections::HashSet;
use std::io;
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::time::Duration;

/// How often a folder that couldn't be followed (gone, its disk away) is tried again.
const RETRY: Duration = Duration::from_secs(5);

/// The folders followed (`follow_folders`), until it's dropped.
pub struct Followed {
    /// None once dropped: the thread ends when it finds this end gone.
    tx: Option<Sender<Vec<String>>>,
    wake: Box<dyn Fn() + Send + Sync>,
}

impl Followed {
    /// Follows `dirs` (app paths) from now on, in place of those before. Doesn't block: a folder
    /// on a slow disk is opened on the thread that follows them.
    pub fn set(&self, dirs: Vec<String>) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(dirs);
        }
        (self.wake)();
    }
}

impl Drop for Followed {
    fn drop(&mut self) {
        self.tx = None;
        (self.wake)();
    }
}

/// Follows folders: `changed` is told, on a thread of its own, which of them had something added,
/// removed or renamed in them, or went or came back themselves. None where that can't start.
///
/// macOS tells through kqueue, Linux through inotify (which also tells when a file in the folder
/// was written; kqueue doesn't, so a file only growing isn't told there). Neither keeps a disk
/// from being ejected. On Windows the folder's modification time is looked at every 2 s: a watch
/// there holds the folder open, so a folder above it couldn't be renamed nor its disk taken out.
/// FAT and exFAT may not keep that time. Changes another computer makes on a share may be missed
/// everywhere.
pub fn follow_folders(changed: impl Fn(Vec<String>) + Send + 'static) -> Option<Followed> {
    start::<sys::Folders>(changed)
}

fn start<S: Source>(changed: impl Fn(Vec<String>) + Send + 'static) -> Option<Followed> {
    let (source, wake) = S::new().ok()?;
    let (tx, rx) = channel();
    std::thread::Builder::new()
        .name("folder-watch".into())
        .spawn(move || run(source, rx, changed))
        .ok()?;
    Some(Followed {
        tx: Some(tx),
        wake: Box::new(wake),
    })
}

/// What happened to a folder followed.
struct Told {
    id: i64,
    /// The folder itself went, so it's followed no more.
    gone: bool,
}

/// A system's way to follow folders. Used from one thread, but for the waker.
trait Source: Sized + Send + 'static {
    /// With what ends a `wait` from another thread.
    fn new() -> io::Result<(Self, impl Fn() + Send + Sync + 'static)>;
    /// The same id for two paths of one folder, where the system says so.
    fn add(&mut self, dir: &Path) -> io::Result<i64>;
    fn remove(&mut self, id: i64);
    /// What changed, once something did; nothing when woken or `most` is over.
    fn wait(&mut self, most: Option<Duration>) -> io::Result<Vec<Told>>;
}

fn run<S: Source>(mut source: S, rx: Receiver<Vec<String>>, changed: impl Fn(Vec<String>)) {
    let mut want: Vec<String> = vec![];
    let mut on: Vec<(String, i64)> = vec![];
    // Wanted, but not there to follow when last tried.
    let mut away: HashSet<String> = HashSet::new();
    let mut tried = std::time::Instant::now();
    let mut try_now = false;
    loop {
        loop {
            match rx.try_recv() {
                Ok(w) => {
                    want = w;
                    try_now = true;
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => return,
            }
        }
        let mut tell = vec![];
        if try_now || (!away.is_empty() && tried.elapsed() >= RETRY) {
            let (stay, go): (Vec<_>, Vec<_>) = on.into_iter().partition(|(d, _)| want.contains(d));
            on = stay;
            for (_, id) in go {
                if !on.iter().any(|(_, i)| *i == id) {
                    source.remove(id);
                }
            }
            away.retain(|d| want.contains(d));
            for d in &want {
                if on.iter().any(|(o, _)| o == d) {
                    continue;
                }
                match source.add(&native(d)) {
                    Ok(id) => {
                        on.push((d.clone(), id));
                        // It may have changed while it wasn't followed.
                        if away.remove(d) {
                            tell.push(d.clone());
                        }
                    }
                    Err(_) => {
                        away.insert(d.clone());
                    }
                }
            }
            (tried, try_now) = (std::time::Instant::now(), false);
        }
        if tell.is_empty() {
            let most = (!away.is_empty()).then(|| RETRY.saturating_sub(tried.elapsed()));
            let Ok(told) = source.wait(most) else { return };
            for t in told {
                for (d, _) in on.iter().filter(|(_, id)| *id == t.id) {
                    if !tell.contains(d) {
                        tell.push(d.clone());
                    }
                    if t.gone {
                        away.insert(d.clone());
                    }
                }
                if t.gone && on.iter().any(|(_, id)| *id == t.id) {
                    source.remove(t.id);
                    on.retain(|(_, id)| *id != t.id);
                    // Replaced by another at once, it's followed again at once.
                    try_now = true;
                }
            }
        }
        if !tell.is_empty() {
            changed(tell);
        }
    }
}

#[cfg(target_os = "macos")]
mod sys {
    use super::*;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::ffi::OsStrExt;
    use std::sync::Arc;

    /// A kqueue, and the folders open for it (`O_EVTONLY`), by descriptor.
    pub struct Folders {
        kq: Arc<OwnedFd>,
        open: Vec<OwnedFd>,
    }

    fn event(ident: usize, filter: i16, flags: u16, fflags: u32) -> libc::kevent {
        libc::kevent {
            ident,
            filter,
            flags,
            fflags,
            data: 0,
            udata: std::ptr::null_mut(),
        }
    }

    fn change(kq: &OwnedFd, ev: libc::kevent) -> io::Result<()> {
        // SAFETY: one event read from `ev`, none written.
        let n = unsafe {
            libc::kevent(
                kq.as_raw_fd(),
                &ev,
                1,
                std::ptr::null_mut(),
                0,
                std::ptr::null(),
            )
        };
        if n < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    impl Source for Folders {
        fn new() -> io::Result<(Self, impl Fn() + Send + Sync + 'static)> {
            // SAFETY: a new descriptor, owned here once it's known to be one.
            let kq = unsafe {
                let fd = libc::kqueue();
                if fd < 0 {
                    return Err(io::Error::last_os_error());
                }
                Arc::new(OwnedFd::from_raw_fd(fd))
            };
            let clear = libc::EV_ADD | libc::EV_CLEAR;
            change(&kq, event(0, libc::EVFILT_USER, clear, 0))?;
            let waker = kq.clone();
            let wake = move || {
                let _ = change(&waker, event(0, libc::EVFILT_USER, 0, libc::NOTE_TRIGGER));
            };
            Ok((Folders { kq, open: vec![] }, wake))
        }

        fn add(&mut self, dir: &Path) -> io::Result<i64> {
            let c = std::ffi::CString::new(dir.as_os_str().as_bytes())?;
            // SAFETY: a valid C string; the descriptor is owned once it's known to be one.
            let fd = unsafe {
                let fd = libc::open(
                    c.as_ptr(),
                    libc::O_EVTONLY | libc::O_DIRECTORY | libc::O_CLOEXEC,
                );
                if fd < 0 {
                    return Err(io::Error::last_os_error());
                }
                OwnedFd::from_raw_fd(fd)
            };
            let id = fd.as_raw_fd();
            change(
                &self.kq,
                event(
                    id as usize,
                    libc::EVFILT_VNODE,
                    libc::EV_ADD | libc::EV_CLEAR,
                    libc::NOTE_WRITE | libc::NOTE_DELETE | libc::NOTE_RENAME | libc::NOTE_REVOKE,
                ),
            )?;
            self.open.push(fd);
            Ok(id.into())
        }

        /// Closing it takes it off the kqueue.
        fn remove(&mut self, id: i64) {
            self.open.retain(|fd| i64::from(fd.as_raw_fd()) != id);
        }

        fn wait(&mut self, most: Option<Duration>) -> io::Result<Vec<Told>> {
            let mut got = [event(0, 0, 0, 0); 16];
            let most = most.map(|d| libc::timespec {
                tv_sec: d.as_secs() as libc::time_t,
                tv_nsec: d.subsec_nanos().into(),
            });
            let most = most.as_ref().map_or(std::ptr::null(), std::ptr::from_ref);
            // SAFETY: at most `got.len()` events written to `got`; `most` outlives the call.
            let n = unsafe {
                libc::kevent(
                    self.kq.as_raw_fd(),
                    std::ptr::null(),
                    0,
                    got.as_mut_ptr(),
                    got.len() as i32,
                    most,
                )
            };
            if n < 0 {
                let e = io::Error::last_os_error();
                return if e.kind() == io::ErrorKind::Interrupted {
                    Ok(vec![])
                } else {
                    Err(e)
                };
            }
            const GONE: u32 = libc::NOTE_DELETE | libc::NOTE_RENAME | libc::NOTE_REVOKE;
            Ok(got[..n as usize]
                .iter()
                .filter(|e| e.filter == libc::EVFILT_VNODE)
                .map(|e| Told {
                    id: e.ident as i64,
                    gone: e.fflags & GONE != 0,
                })
                .collect())
        }
    }
}

#[cfg(target_os = "linux")]
mod sys {
    use super::*;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::ffi::OsStrExt;
    use std::sync::Arc;

    /// An inotify instance, its watches, and the eventfd that ends a wait.
    pub struct Folders {
        ino: OwnedFd,
        wake: Arc<OwnedFd>,
        on: Vec<i32>,
    }

    /// The descriptor a system call returned, owned.
    fn owned(fd: i32) -> io::Result<OwnedFd> {
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: a new descriptor nothing else owns.
        Ok(unsafe { OwnedFd::from_raw_fd(fd) })
    }

    impl Source for Folders {
        fn new() -> io::Result<(Self, impl Fn() + Send + Sync + 'static)> {
            // SAFETY: plain system calls that return a new descriptor.
            let ino = owned(unsafe { libc::inotify_init1(libc::IN_NONBLOCK | libc::IN_CLOEXEC) })?;
            // SAFETY: as above.
            let wake = Arc::new(owned(unsafe {
                libc::eventfd(0, libc::EFD_NONBLOCK | libc::EFD_CLOEXEC)
            })?);
            let waker = wake.clone();
            let f = move || {
                let one = 1u64.to_ne_bytes();
                // SAFETY: writes 8 bytes from `one`.
                unsafe { libc::write(waker.as_raw_fd(), one.as_ptr().cast(), one.len()) };
            };
            let on = vec![];
            Ok((Folders { ino, wake, on }, f))
        }

        fn add(&mut self, dir: &Path) -> io::Result<i64> {
            let c = std::ffi::CString::new(dir.as_os_str().as_bytes())?;
            let mask = libc::IN_CREATE
                | libc::IN_DELETE
                | libc::IN_MOVED_FROM
                | libc::IN_MOVED_TO
                | libc::IN_CLOSE_WRITE
                | libc::IN_DELETE_SELF
                | libc::IN_MOVE_SELF
                | libc::IN_ONLYDIR;
            // SAFETY: a valid C string and an inotify descriptor.
            let wd = unsafe { libc::inotify_add_watch(self.ino.as_raw_fd(), c.as_ptr(), mask) };
            if wd < 0 {
                return Err(io::Error::last_os_error());
            }
            if !self.on.contains(&wd) {
                self.on.push(wd);
            }
            Ok(wd.into())
        }

        fn remove(&mut self, id: i64) {
            self.on.retain(|w| i64::from(*w) != id);
            // SAFETY: a watch already gone is refused, harmlessly.
            unsafe { libc::inotify_rm_watch(self.ino.as_raw_fd(), id as i32) };
        }

        fn wait(&mut self, most: Option<Duration>) -> io::Result<Vec<Told>> {
            let one = |fd: &OwnedFd| libc::pollfd {
                fd: fd.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            let mut fds = [one(&self.ino), one(&self.wake)];
            // Rounded up, so it isn't asked again and again in the last millisecond.
            let ms = most.map_or(-1, |d| d.as_millis() as i32 + 1);
            // SAFETY: two pollfds for descriptors this keeps open.
            if unsafe { libc::poll(fds.as_mut_ptr(), 2, ms) } < 0 {
                let e = io::Error::last_os_error();
                return if e.kind() == io::ErrorKind::Interrupted {
                    Ok(vec![])
                } else {
                    Err(e)
                };
            }
            let mut buf = [0u8; 16 * 1024];
            // SAFETY: reads at most `buf`'s length into it; nothing to read is an error, ignored.
            unsafe { libc::read(self.wake.as_raw_fd(), buf.as_mut_ptr().cast(), 8) };
            // SAFETY: as above.
            let n = unsafe { libc::read(self.ino.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len()) };
            Ok(self.parse(&buf[..n.max(0) as usize]))
        }
    }

    impl Folders {
        /// `inotify_event`s: the watch, the mask, a cookie and the name's length, 4 bytes each,
        /// then the name.
        fn parse(&self, mut b: &[u8]) -> Vec<Told> {
            let mut out: Vec<Told> = vec![];
            while b.len() >= 16 {
                let at = |i: usize| u32::from_ne_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]);
                let (wd, mask, len) = (at(0) as i32, at(4), at(12) as usize);
                if mask & libc::IN_Q_OVERFLOW != 0 {
                    // Some were left out: any folder may have changed.
                    out.extend(self.on.iter().map(|w| Told {
                        id: i64::from(*w),
                        gone: false,
                    }));
                } else {
                    const GONE: u32 = libc::IN_DELETE_SELF
                        | libc::IN_MOVE_SELF
                        | libc::IN_UNMOUNT
                        | libc::IN_IGNORED;
                    out.push(Told {
                        id: wd.into(),
                        gone: mask & GONE != 0,
                    });
                }
                b = b.get(16 + len..).unwrap_or_default();
            }
            out
        }
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
use polled as sys;

/// The folders' modification times, looked at now and then.
#[cfg(any(test, not(any(target_os = "macos", target_os = "linux"))))]
mod polled {
    use super::*;
    use std::sync::{Arc, Condvar, Mutex, PoisonError};
    use std::time::{Instant, SystemTime};

    const EVERY: Duration = Duration::from_secs(2);

    pub struct Folders {
        on: Vec<(i64, PathBuf, SystemTime)>,
        next: i64,
        woken: Arc<(Mutex<bool>, Condvar)>,
    }

    fn time(dir: &Path) -> io::Result<SystemTime> {
        let m = std::fs::metadata(dir)?;
        if !m.is_dir() {
            return Err(io::ErrorKind::NotADirectory.into());
        }
        m.modified()
    }

    impl Source for Folders {
        fn new() -> io::Result<(Self, impl Fn() + Send + Sync + 'static)> {
            let woken = Arc::new((Mutex::new(false), Condvar::new()));
            let waker = woken.clone();
            let wake = move || {
                *waker.0.lock().unwrap_or_else(PoisonError::into_inner) = true;
                waker.1.notify_one();
            };
            let (on, next) = (vec![], 0);
            Ok((Folders { on, next, woken }, wake))
        }

        fn add(&mut self, dir: &Path) -> io::Result<i64> {
            let t = time(dir)?;
            self.next += 1;
            self.on.push((self.next, dir.to_path_buf(), t));
            Ok(self.next)
        }

        fn remove(&mut self, id: i64) {
            self.on.retain(|(i, ..)| *i != id);
        }

        fn wait(&mut self, most: Option<Duration>) -> io::Result<Vec<Told>> {
            let end = most.map(|d| Instant::now() + d);
            loop {
                // With nothing to look at, only a new list or the end of `most` matters.
                let every = (!self.on.is_empty()).then_some(EVERY);
                let left = end.map(|e| e.saturating_duration_since(Instant::now()));
                let nap = [every, left].into_iter().flatten().min();
                {
                    let (lock, ring) = &*self.woken;
                    let guard = lock.lock().unwrap_or_else(PoisonError::into_inner);
                    let mut woken = match nap {
                        Some(d) => {
                            ring.wait_timeout_while(guard, d, |w| !*w)
                                .unwrap_or_else(PoisonError::into_inner)
                                .0
                        }
                        None => ring
                            .wait_while(guard, |w| !*w)
                            .unwrap_or_else(PoisonError::into_inner),
                    };
                    if std::mem::take(&mut *woken) {
                        return Ok(vec![]);
                    }
                }
                let mut told = vec![];
                for (id, dir, was) in &mut self.on {
                    match time(dir) {
                        Ok(t) if t == *was => {}
                        Ok(t) => {
                            *was = t;
                            told.push(Told {
                                id: *id,
                                gone: false,
                            });
                        }
                        Err(_) => told.push(Told {
                            id: *id,
                            gone: true,
                        }),
                    }
                }
                if !told.is_empty() || end.is_some_and(|e| Instant::now() >= e) {
                    return Ok(told);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    /// Waits until `dir` is told; what came before it for others is passed over.
    fn told(rx: &Receiver<Vec<String>>, dir: &str) -> bool {
        let end = Instant::now() + Duration::from_secs(20);
        while let Ok(dirs) = rx.recv_timeout(end.saturating_duration_since(Instant::now())) {
            if dirs.iter().any(|d| d == dir) {
                return true;
            }
        }
        false
    }

    fn follows<S: Source>() {
        let scratch = tempfile::tempdir().unwrap();
        let (a, b) = (scratch.path().join("a"), scratch.path().join("b"));
        std::fs::create_dir_all(a.join("deep")).unwrap();
        let (app_a, app_b) = (app_path(&a), app_path(&b));
        let (tx, rx) = channel();
        let f = start::<S>(move |dirs| {
            let _ = tx.send(dirs);
        })
        .unwrap();
        // `b` isn't there yet: it's told once it is.
        f.set(vec![app_a.clone(), app_b.clone()]);
        std::thread::sleep(Duration::from_millis(500));
        assert!(rx.try_recv().is_err(), "told before anything changed");

        std::fs::write(a.join("new.txt"), "x").unwrap();
        assert!(told(&rx, &app_a), "a file made");
        std::fs::create_dir(&b).unwrap();
        assert!(told(&rx, &app_b), "a folder come back");

        // Gone and made again, it's followed again.
        std::fs::remove_dir(&b).unwrap();
        assert!(told(&rx, &app_b), "a folder deleted");
        std::fs::create_dir(&b).unwrap();
        assert!(told(&rx, &app_b), "a folder made again");

        // Followed no more, `a` isn't told.
        f.set(vec![app_b.clone()]);
        std::thread::sleep(Duration::from_millis(500));
        while rx.try_recv().is_ok() {}
        std::fs::remove_file(a.join("new.txt")).unwrap();
        std::fs::write(b.join("new.txt"), "x").unwrap();
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(20)).unwrap(),
            std::slice::from_ref(&app_b)
        );

        // Dropped, its thread ends, and `changed` with it.
        drop(f);
        let end = Instant::now() + Duration::from_secs(20);
        loop {
            match rx.recv_timeout(end.saturating_duration_since(Instant::now())) {
                Ok(_) => {}
                Err(e) => {
                    assert_eq!(e, std::sync::mpsc::RecvTimeoutError::Disconnected);
                    break;
                }
            }
        }
    }

    #[test]
    fn folders_are_followed() {
        follows::<sys::Folders>();
    }

    #[test]
    fn folders_are_followed_by_their_times() {
        follows::<polled::Folders>();
    }
}
