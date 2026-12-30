//! A real fsd for the ignored tests: built from the workspace and run on a scratch folder, at a
//! socket or pipe of its own, which FERRY_FSD_IPC names for Ferry's client.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// One at a time: FERRY_FSD_IPC is the process's.
static ONE: Mutex<()> = Mutex::new(());

/// A running fsd, stopped and its folder removed when dropped.
pub(crate) struct Scratch {
    child: Child,
    pub exe: PathBuf,
    pub config: PathBuf,
    /// Its only watch path, `files` in `dir`, resolved.
    pub root: PathBuf,
    pub dir: tempfile::TempDir,
    _one: MutexGuard<'static, ()>,
}

/// The workspace's fsd (built as the bundle does, in `target/ferry-fsd`), or FERRY_FSD_EXE (the
/// bundle's, say).
fn program() -> PathBuf {
    if let Some(exe) = std::env::var_os("FERRY_FSD_EXE") {
        return exe.into();
    }
    let ws = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    let built = Command::new(cargo)
        .current_dir(&ws)
        .args(["build", "--locked", "--quiet", "-p", "fs-daemon"])
        .args(["--bin", "fsd", "--no-default-features", "--features", "ipc"])
        .arg("--target-dir")
        .arg(ws.join("target/ferry-fsd"))
        .status()
        .expect("cargo");
    assert!(built.success(), "fsd didn't build");
    ws.join("target/ferry-fsd/debug")
        .join(format!("fsd{}", std::env::consts::EXE_SUFFIX))
}

impl Scratch {
    /// Starts it on an empty folder, after `fill` has put files there.
    pub(crate) fn start(fill: impl FnOnce(&Path)) -> Scratch {
        let one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        let exe = program();
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("files");
        std::fs::create_dir_all(&root).unwrap();
        let root = root.canonicalize().unwrap();
        fill(&root);

        #[cfg(windows)]
        let ipc = PathBuf::from(format!(r"\\.\pipe\ferry-test-{}", std::process::id()));
        #[cfg(not(windows))]
        let ipc = dir.path().join("fsd.sock");
        // TOML literal strings: Windows paths keep their backslashes.
        let lit = |p: &Path| format!("'{}'", p.display());
        let config = dir.path().join("config.toml");
        std::fs::write(
            &config,
            format!(
                "watch_paths = [{root}]\ndata_dir = {data}\nlog_dir = {logs}\n\n\
                 [exclusions]\npath_patterns = []\n\n[archive_index]\nenabled = false\n\n\
                 [api]\nrest_enabled = false\ngrpc_enabled = false\nipc_path = {ipc}\n",
                root = lit(&root),
                data = lit(&dir.path().join("index")),
                logs = lit(&dir.path().join("logs")),
                ipc = lit(&ipc),
            ),
        )
        .unwrap();
        // SAFETY: the tests that use this are ignored, named to run, and hold `ONE`.
        unsafe { std::env::set_var("FERRY_FSD_IPC", &ipc) };
        let log = std::fs::File::create(dir.path().join("fsd-out.txt")).unwrap();
        let child = Command::new(&exe)
            .arg("-c")
            .arg(&config)
            .arg("daemon")
            .stdout(Stdio::from(log.try_clone().unwrap()))
            .stderr(Stdio::from(log))
            .spawn()
            .expect("fsd");
        Scratch {
            child,
            exe,
            config,
            root,
            dir,
            _one: one,
        }
    }

    /// Waits up to a minute for `done`.
    pub(crate) fn wait(&self, what: &str, done: &dyn Fn() -> bool) {
        let start = Instant::now();
        while !done() {
            assert!(
                start.elapsed() < Duration::from_secs(60),
                "fsd didn't {what} in a minute; its output: {}",
                std::fs::read_to_string(self.dir.path().join("fsd-out.txt")).unwrap_or_default()
            );
            std::thread::sleep(Duration::from_millis(200));
        }
    }

    /// Waits for it to have ended by itself, well.
    pub(crate) fn ended(&mut self) {
        assert!(self.child.wait().unwrap().success());
    }
}

impl Drop for Scratch {
    /// Stops it cleanly first, as it saves its index.
    fn drop(&mut self) {
        let _ = Command::new(&self.exe)
            .arg("-c")
            .arg(&self.config)
            .args(["stop", "--wait", "20"])
            .status();
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
