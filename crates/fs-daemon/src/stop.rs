//! `fsd stop`: a clean stop of the daemon that uses a config's data folder,
//! as Ctrl-C gives one running in a console. It saves the memory store and
//! commits the full-text index on the way out, which killing it does not.
//!
//! Unix sends SIGTERM to the PID in `data_dir/fs.pid`, and only while a lock
//! shows that a daemon runs: a crash leaves the file behind, and its number
//! may since have gone to another program. Only the lock's holder writes the
//! file, so it names the right process; where it doesn't (an fsd from before
//! `fs.lock`), the system is asked which process has the lock open. Windows has no such
//! signal for a process without a console window of its own, so the daemon
//! waits on a named event beside its instance mutex and `stop` sets it. The
//! event gets the creator's default security: a service's can be set only by
//! an administrator, a user's daemon's only by that user.

use std::path::Path;
use std::time::{Duration, Instant};

use crate::error::AppError;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// It stopped within the wait.
    Stopped,
    /// It was asked to stop and is still shutting down.
    Stopping,
    NotRunning,
}

/// Asks the daemon using `data_dir` to stop, and waits up to `wait` for it.
pub fn stop(data_dir: &Path, wait: Duration) -> Result<Outcome, AppError> {
    let asked = holder(data_dir);
    if !imp::request(data_dir)? {
        return Ok(Outcome::NotRunning);
    }
    let deadline = Instant::now() + wait;
    while Instant::now() < deadline {
        // A service manager may start another one the moment this one is gone.
        let next = asked.is_some() && holder(data_dir).is_some_and(|p| Some(p) != asked);
        if next || !imp::running(data_dir) {
            return Ok(Outcome::Stopped);
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    Ok(Outcome::Stopping)
}

/// Whether a daemon is running with `data_dir`.
pub fn is_running(data_dir: &Path) -> bool {
    imp::running(data_dir)
}

/// The process id of the daemon running with `data_dir`. None when there is
/// none, or it can't be told (always on Windows).
pub fn holder(data_dir: &Path) -> Option<u32> {
    #[cfg(unix)]
    {
        imp::holder(data_dir).and_then(|p| u32::try_from(p.as_raw()).ok())
    }
    #[cfg(not(unix))]
    {
        let _ = data_dir;
        None
    }
}

#[cfg(windows)]
pub(crate) use imp::listen;

#[cfg(unix)]
pub(crate) use imp::acquire;

#[cfg(windows)]
mod imp {
    use std::path::Path;

    use tokio_util::sync::CancellationToken;
    use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
    use windows::Win32::System::Threading::{
        CreateEventW, EVENT_MODIFY_STATE, OpenEventW, OpenMutexW, SYNCHRONIZATION_SYNCHRONIZE,
        SetEvent, WaitForSingleObject,
    };
    use windows::core::PCWSTR;

    use crate::error::AppError;

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn event_name(data_dir: &Path) -> Vec<u16> {
        let mutex = crate::daemon::instance_mutex_name(data_dir);
        wide(&mutex.replacen("fs_daemon_", "fs_daemon_stop_", 1))
    }

    struct Owned(HANDLE);

    // SAFETY: an event handle may be waited on and closed from any thread;
    // `listen` hands its one to the thread that waits on it.
    unsafe impl Send for Owned {}

    impl Drop for Owned {
        fn drop(&mut self) {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }

    /// Daemon side: cancels `shutdown` when `stop` sets the event. The
    /// thread ends with the daemon, so tests that run several leave none.
    pub fn listen(data_dir: &Path, shutdown: CancellationToken) -> Result<(), AppError> {
        let name = event_name(data_dir);
        let event = unsafe { CreateEventW(None, true, false, PCWSTR(name.as_ptr())) }
            .map_err(|e| AppError::Config(format!("CreateEventW: {e}")))?;
        let event = Owned(event);
        std::thread::Builder::new()
            .name("fsd-stop".into())
            .spawn(move || {
                // The whole guard, not just its handle, so it closes here.
                let event = event;
                while !shutdown.is_cancelled() {
                    if unsafe { WaitForSingleObject(event.0, 500) } == WAIT_OBJECT_0 {
                        tracing::info!("stop requested, shutting down");
                        shutdown.cancel();
                    }
                }
            })
            .map_err(AppError::Io)?;
        Ok(())
    }

    /// Sets the event; false when no daemon made it.
    pub fn request(data_dir: &Path) -> Result<bool, AppError> {
        let name = event_name(data_dir);
        let event = match unsafe { OpenEventW(EVENT_MODIFY_STATE, false, PCWSTR(name.as_ptr())) } {
            Ok(h) => Owned(h),
            Err(e) if e.code() == windows::Win32::Foundation::ERROR_ACCESS_DENIED.to_hresult() => {
                return Err(AppError::Config(
                    "not allowed to stop this fsd: a service is stopped from an elevated \
                     prompt (Stop-Service FsDaemon)"
                        .into(),
                ));
            }
            Err(_) => return Ok(false),
        };
        unsafe { SetEvent(event.0) }.map_err(|e| AppError::Config(format!("SetEvent: {e}")))?;
        Ok(true)
    }

    /// Whether the instance mutex is still held.
    pub fn running(data_dir: &Path) -> bool {
        let name = wide(&crate::daemon::instance_mutex_name(data_dir));
        match unsafe { OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, false, PCWSTR(name.as_ptr())) } {
            Ok(h) => {
                drop(Owned(h));
                true
            }
            Err(_) => false,
        }
    }
}

#[cfg(unix)]
mod imp {
    use std::fs::{File, OpenOptions, TryLockError};
    use std::io::Write;
    use std::path::{Path, PathBuf};

    use nix::errno::Errno;
    use nix::sys::signal::{Signal, kill};
    use nix::unistd::Pid;

    use crate::error::AppError;

    fn pid(data_dir: &Path) -> Option<Pid> {
        let text = std::fs::read_to_string(data_dir.join("fs.pid")).ok()?;
        // 0 and negative numbers would signal whole groups of processes.
        text.trim()
            .parse()
            .ok()
            .filter(|p| *p > 0)
            .map(Pid::from_raw)
    }

    fn lock_path(data_dir: &Path) -> PathBuf {
        data_dir.join("fs.lock")
    }

    /// Tantivy's writer lock. An fsd from before `fs.lock` holds only this.
    fn index_lock_path(data_dir: &Path) -> PathBuf {
        data_dir.join("tantivy").join(".tantivy-writer.lock")
    }

    /// Whether another open file holds the lock on `path`. Never creates it.
    fn held(path: &Path) -> bool {
        OpenOptions::new().write(true).open(path).is_ok_and(|f| {
            let busy = matches!(f.try_lock(), Err(TryLockError::WouldBlock));
            if !busy {
                let _ = f.unlock();
            }
            busy
        })
    }

    /// The processes, this one aside, that have `path` open.
    fn having_open(path: &Path) -> Vec<Pid> {
        let me = std::process::id().to_string();
        #[cfg(target_os = "linux")]
        let pids: Vec<String> = {
            let path = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
            let has = |proc: &Path| {
                std::fs::read_dir(proc.join("fd")).is_ok_and(|fds| {
                    fds.flatten()
                        .any(|fd| std::fs::read_link(fd.path()).is_ok_and(|to| to == path))
                })
            };
            std::fs::read_dir("/proc")
                .into_iter()
                .flatten()
                .flatten()
                .filter(|p| has(&p.path()))
                .map(|p| p.file_name().to_string_lossy().into_owned())
                .collect()
        };
        #[cfg(not(target_os = "linux"))]
        let pids: Vec<String> = {
            // By its full path: a service's PATH may leave /usr/sbin out.
            let lsof = if cfg!(target_os = "macos") {
                "/usr/sbin/lsof"
            } else {
                "lsof"
            };
            std::process::Command::new(lsof)
                .args(["-t", "-n", "-P", "--"])
                .arg(path)
                .output()
                .map(|out| {
                    String::from_utf8_lossy(&out.stdout)
                        .lines()
                        .map(|l| l.trim().to_owned())
                        .collect()
                })
                .unwrap_or_default()
        };
        pids.iter()
            .filter(|p| **p != me)
            .filter_map(|p| p.parse().ok())
            .filter(|p| *p > 0)
            .map(Pid::from_raw)
            .collect()
    }

    /// The daemon running with `data_dir`, where it can be told for sure.
    pub fn holder(data_dir: &Path) -> Option<Pid> {
        let named = || pid(data_dir).filter(|p| kill(*p, None) != Err(Errno::ESRCH));
        let only = |pids: Vec<Pid>| match pids[..] {
            [one] => Some(one),
            _ => None,
        };
        if held(&lock_path(data_dir)) {
            return named().or_else(|| only(having_open(&lock_path(data_dir))));
        }
        let index_lock = index_lock_path(data_dir);
        if !held(&index_lock) {
            return None;
        }
        // Older fsds overwrote each other's PID file, so it comes second.
        match having_open(&index_lock) {
            // Another user's process is not shown.
            none if none.is_empty() => named(),
            pids => only(pids),
        }
    }

    /// Daemon side: the one daemon on a data folder, until this is dropped.
    /// The system lets go of the lock when the process ends, however it ends.
    pub struct InstanceGuard {
        lock: File,
        pid_path: PathBuf,
    }

    impl Drop for InstanceGuard {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.pid_path);
            // Closing the file is not enough while a process just started still has a copy of it.
            let _ = self.lock.unlock();
        }
    }

    pub fn acquire(data_dir: &Path) -> Result<InstanceGuard, AppError> {
        let lock = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(lock_path(data_dir))
            .map_err(AppError::Io)?;
        // `held` takes the lock for a moment to look at it, and a process just started has a copy
        // of it until it runs its program, so one refusal is not yet an answer.
        let settled = |busy: &dyn Fn() -> bool| {
            for _ in 0..5 {
                if !busy() {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
        };
        settled(&|| matches!(lock.try_lock(), Err(TryLockError::WouldBlock)));
        let index_lock = index_lock_path(data_dir);
        let taken = match lock.try_lock() {
            Ok(()) => {
                settled(&|| held(&index_lock));
                held(&index_lock)
            }
            Err(TryLockError::WouldBlock) => true,
            // Some network file systems have no locks; Tantivy's own check is left there.
            Err(TryLockError::Error(e)) => {
                tracing::warn!("cannot tell whether another fsd uses this data folder: {e}");
                false
            }
        };
        if taken {
            let who = holder(data_dir)
                .map(|p| format!(" (PID {p})"))
                .unwrap_or_default();
            return Err(AppError::Config(format!(
                "fs daemon is already running for {}{who}; `fsd stop` with the same config stops it",
                data_dir.display()
            )));
        }
        let pid_path = data_dir.join("fs.pid");
        let mut f = File::create(&pid_path).map_err(AppError::Io)?;
        writeln!(f, "{}", std::process::id()).map_err(AppError::Io)?;
        Ok(InstanceGuard { lock, pid_path })
    }

    /// Sends SIGTERM; false when no daemon runs.
    pub fn request(data_dir: &Path) -> Result<bool, AppError> {
        if !running(data_dir) {
            return Ok(false);
        }
        let unnamed = || {
            AppError::Config(format!(
                "an fsd is using {}, but its process can't be told: stop it where it was started",
                data_dir.display()
            ))
        };
        let Some(pid) = holder(data_dir) else {
            return if running(data_dir) {
                Err(unnamed())
            } else {
                Ok(false)
            };
        };
        match kill(pid, Signal::SIGTERM) {
            Ok(()) => Ok(true),
            // It may have finished stopping since `running` looked.
            Err(Errno::ESRCH) if !running(data_dir) => Ok(false),
            Err(Errno::ESRCH) => Err(unnamed()),
            Err(Errno::EPERM) => Err(AppError::Config(format!(
                "not allowed to stop fsd (PID {pid}); a service is stopped with systemctl \
                 or launchctl"
            ))),
            Err(e) => Err(AppError::Config(format!("kill {pid}: {e}"))),
        }
    }

    pub fn running(data_dir: &Path) -> bool {
        held(&lock_path(data_dir)) || held(&index_lock_path(data_dir))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_to_stop_is_not_an_error() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            stop(dir.path(), Duration::from_millis(10)).unwrap(),
            Outcome::NotRunning
        );
    }

    #[cfg(unix)]
    #[test]
    fn one_daemon_to_a_data_folder() {
        let dir = tempfile::tempdir().unwrap();
        let pid_file = dir.path().join("fs.pid");
        let guard = acquire(dir.path()).unwrap();
        assert!(is_running(dir.path()));
        let said = acquire(dir.path()).err().unwrap().to_string();
        assert!(said.contains("already running"), "{said}");
        assert!(said.contains(&format!("PID {}", std::process::id())));
        // The one refused leaves the running one's PID file alone.
        assert!(pid_file.exists());
        drop(guard);
        assert!(!is_running(dir.path()));
        assert!(!pid_file.exists());
        acquire(dir.path()).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn an_older_fsd_is_known_by_its_index_lock() {
        let dir = tempfile::tempdir().unwrap();
        // An older fsd took the index's writer at start; this one takes it
        // only when it indexes text.
        let tantivy = dir.path().join("tantivy");
        crate::store::tantivy_store::TantivyStore::new(&tantivy).unwrap();
        let index = tantivy::Index::open_in_dir(&tantivy)
            .unwrap()
            .writer::<tantivy::TantivyDocument>(15_000_000)
            .unwrap();
        assert!(is_running(dir.path()));
        let said = acquire(dir.path()).err().unwrap().to_string();
        assert!(said.contains("already running"), "{said}");
        assert!(stop(dir.path(), Duration::ZERO).is_err(), "no PID to stop");
        drop(index);
        acquire(dir.path()).unwrap();
    }

    /// Runs the test below in a process of its own, as an fsd whose PID file
    /// is no use.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn the_system_names_a_daemon_its_pid_file_does_not() {
        for lock in ["fs.lock", "tantivy/.tantivy-writer.lock"] {
            let dir = tempfile::tempdir().unwrap();
            std::fs::create_dir(dir.path().join("tantivy")).unwrap();
            let file = dir.path().join(lock);
            std::fs::write(&file, "").unwrap();
            let mut other = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--ignored", "--exact", "stop::tests::hold_a_lock"])
                .env("FSD_TEST_HOLD", &file)
                .stdout(std::process::Stdio::null())
                .spawn()
                .unwrap();
            let start = Instant::now();
            while !is_running(dir.path()) && start.elapsed() < Duration::from_secs(20) {
                std::thread::sleep(Duration::from_millis(20));
            }
            let found = holder(dir.path());
            let asked = imp::request(dir.path());
            if !matches!(asked, Ok(true)) {
                let _ = other.kill();
            }
            other.wait().unwrap();
            assert_eq!(found, Some(other.id()), "{lock}");
            assert!(asked.unwrap(), "{lock}");
            assert!(!is_running(dir.path()), "{lock}");
        }
    }

    #[cfg(unix)]
    #[test]
    #[ignore = "a process the test above runs"]
    fn hold_a_lock() {
        let Some(path) = std::env::var_os("FSD_TEST_HOLD") else {
            return;
        };
        let file = std::fs::File::options().write(true).open(path).unwrap();
        file.lock().unwrap();
        std::thread::sleep(Duration::from_secs(60));
    }

    #[cfg(unix)]
    #[test]
    fn a_left_behind_pid_file_stops_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let mut other = std::process::Command::new("sleep")
            .arg("60")
            .spawn()
            .unwrap();
        std::fs::write(dir.path().join("fs.pid"), other.id().to_string()).unwrap();
        let outcome = stop(dir.path(), Duration::ZERO).unwrap();
        let alive = other.try_wait().unwrap().is_none();
        other.kill().unwrap();
        other.wait().unwrap();
        assert_eq!(outcome, Outcome::NotRunning);
        assert!(alive);
    }

    #[cfg(windows)]
    #[test]
    fn a_listening_daemon_is_told_to_stop() {
        let dir = tempfile::tempdir().unwrap();
        let shutdown = tokio_util::sync::CancellationToken::new();
        listen(dir.path(), shutdown.clone()).unwrap();
        assert!(imp::request(dir.path()).unwrap());
        let deadline = Instant::now() + Duration::from_secs(5);
        while !shutdown.is_cancelled() {
            assert!(Instant::now() < deadline, "not cancelled");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}
