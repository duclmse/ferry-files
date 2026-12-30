//! Integration tests for fs.
//!
//! Each test starts a real daemon instance (in-process, on dynamic ports) and
//! drives it through the REST API. Tests are deliberately independent: they
//! allocate unique ports and IPC paths via an atomic counter so they can run
//! in parallel without port conflicts.
//!
//! A global semaphore (TEST_GATE) limits concurrent daemons to 1 so that the
//! heavy per-daemon work (Tantivy writer, file-watcher threads, the store,
//! REST + gRPC servers) does not overwhelm the machine when all tests fire at once.
//!
//! Run with:
//!   cargo test -p fs --test integration

use std::net::TcpListener;
use std::path::Path;
use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tempfile::TempDir;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio_util::sync::CancellationToken;

// ---------------------------------------------------------------------------
// Concurrency gate - one daemon at a time to avoid resource starvation
// ---------------------------------------------------------------------------

fn test_gate() -> Arc<Semaphore> {
    static GATE: OnceLock<Arc<Semaphore>> = OnceLock::new();
    GATE.get_or_init(|| Arc::new(Semaphore::new(1))).clone()
}

// ---------------------------------------------------------------------------
// Port / IPC allocation
// ---------------------------------------------------------------------------

static TEST_ID: AtomicU16 = AtomicU16::new(1);

fn next_id() -> u16 {
    TEST_ID.fetch_add(1, Ordering::Relaxed)
}

fn free_port() -> u16 {
    // Bind to port 0 to ask the OS for a free port, then release.
    TcpListener::bind("127.0.0.1:0")
        .expect("bind port 0")
        .local_addr()
        .unwrap()
        .port()
}

fn ipc_path_for(id: u16) -> String {
    #[cfg(windows)]
    return format!(r"\\.\pipe\fs_test_{id}");
    #[cfg(not(windows))]
    return format!("/tmp/fs_test_{id}.sock");
}

// ---------------------------------------------------------------------------
// Config generator
// ---------------------------------------------------------------------------

fn write_test_config(
    watch_dir: &Path,
    dir: &Path,
    rest_port: u16,
    grpc_port: u16,
    ipc: &str,
    extra: &str,
) -> std::path::PathBuf {
    let watch = watch_dir.to_string_lossy().replace('\\', "/");
    let data = dir.join("data").to_string_lossy().replace('\\', "/");
    let logs = dir.join("logs").to_string_lossy().replace('\\', "/");

    // IPC path in TOML: wrap in single quotes (literal string) so Windows
    // backslashes are not interpreted as escape sequences.
    let ipc_toml = format!("'{ipc}'");

    let toml = format!(
        r#"
watch_paths = ["{watch}"]
data_dir    = "{data}"
log_dir     = "{logs}"

[api]
rest_port = {rest_port}
grpc_port = {grpc_port}
ipc_path  = {ipc_toml}
# These search and read without a token; changes still need one.
auth_mode = "writes"

[indexer]
commit_interval_secs = 1
crawl_threads        = 2
content_threads      = 2

[content.extension_limits]
rs   = 524288
toml = 65536
txt  = 131072
"*"  = 32768
{extra}"#
    );

    let config_path = dir.join("config.toml");
    std::fs::write(&config_path, toml).unwrap();
    config_path
}

// ---------------------------------------------------------------------------
// TestDaemon - starts daemon, waits for /health, shuts down on drop
// ---------------------------------------------------------------------------

struct TestDaemon {
    rest_base: String,
    // Read by the gRPC tests only.
    #[cfg_attr(not(feature = "grpc"), allow(dead_code))]
    grpc_port: u16,
    config_path: std::path::PathBuf,
    ipc: String,
    shutdown: CancellationToken,
    _dir: TempDir,                 // keeps temp dir alive for duration of test
    _permit: OwnedSemaphorePermit, // released on drop, unblocks next test
}

impl TestDaemon {
    async fn start(watch_dir: &Path, dir: TempDir) -> Self {
        Self::start_with(watch_dir, dir, "").await
    }

    /// `start`, with `extra` added to the end of the config.
    async fn start_with(watch_dir: &Path, dir: TempDir, extra: &str) -> Self {
        // Serialize daemon startups: acquire before spawning threads.
        let _permit = test_gate().acquire_owned().await.unwrap();
        fs_daemon::api::open::skip_os_open();

        let id = next_id();
        let rest_port = free_port();
        let grpc_port = free_port();
        let ipc = ipc_path_for(id);

        let config_path =
            write_test_config(watch_dir, dir.path(), rest_port, grpc_port, &ipc, extra);

        let shutdown = CancellationToken::new();
        let shutdown_c = shutdown.clone();
        let config = config_path.clone();
        let daemon =
            tokio::spawn(
                async move { fs_daemon::daemon::run_with_shutdown(config, shutdown_c).await },
            );

        let rest_base = format!("http://127.0.0.1:{rest_port}");
        let client = reqwest::Client::new();

        // Poll /health until the REST server is up (max 30 s).
        let deadline = std::time::Instant::now() + Duration::from_secs(30);
        loop {
            tokio::time::sleep(Duration::from_millis(100)).await;
            if daemon.is_finished() {
                let outcome = daemon.await;
                panic!("daemon exited during startup: {outcome:?}");
            }
            assert!(
                std::time::Instant::now() < deadline,
                "daemon did not start within 30 s"
            );
            if client
                .get(format!("{rest_base}/health"))
                .send()
                .await
                .is_ok()
            {
                break;
            }
        }

        Self {
            rest_base,
            grpc_port,
            config_path,
            ipc,
            shutdown,
            _dir: dir,
            _permit,
        }
    }

    async fn wait_content(&self, word: &str, want: &[&str]) {
        wait_content(&self.rest_base, word, want).await;
    }

    /// Adds `dir` to the watch paths in the config file, by hand: the
    /// running daemon does not see it until `apply_config_file`.
    fn edit_watch_paths_by_hand(&self, dir: &Path) {
        let text = std::fs::read_to_string(&self.config_path).unwrap();
        let dir = dir.to_string_lossy().replace('\\', "/");
        let text = text.replacen("watch_paths = [", &format!("watch_paths = [\"{dir}\", "), 1);
        std::fs::write(&self.config_path, text).unwrap();
    }

    /// Sends the config file's text to the daemon as a config change.
    async fn apply_config_file(&self) -> fs_protocol::ipc_protocol::ConfigApplied {
        let text = std::fs::read_to_string(&self.config_path).unwrap();
        self.change_config(fs_protocol::ipc_protocol::ConfigChange::Replace { text })
            .await
    }

    async fn set_config(&self, key: &str, value: &str) -> fs_protocol::ipc_protocol::ConfigApplied {
        self.change_config(fs_protocol::ipc_protocol::ConfigChange::Set {
            key: key.into(),
            value: value.into(),
        })
        .await
    }

    async fn change_config(
        &self,
        change: fs_protocol::ipc_protocol::ConfigChange,
    ) -> fs_protocol::ipc_protocol::ConfigApplied {
        change_config_at(&self.ipc, change).await
    }

    fn url(&self, path: &str) -> String {
        format!("{}{path}", self.rest_base)
    }

    async fn stats(&self) -> StatsResponse {
        reqwest::get(self.url("/stats"))
            .await
            .unwrap()
            .json::<StatsResponse>()
            .await
            .unwrap()
    }

    async fn search(&self, query: &str) -> SearchResponse {
        let url = self.url(&format!("/search?q={query}&limit=200"));
        reqwest::get(url)
            .await
            .unwrap()
            .json::<SearchResponse>()
            .await
            .unwrap()
    }

    /// Poll /stats until `predicate` returns true or the timeout elapses.
    async fn wait_until(&self, timeout: Duration, predicate: impl Fn(&StatsResponse) -> bool) {
        let deadline = std::time::Instant::now() + timeout;
        loop {
            let s = self.stats().await;
            if predicate(&s) {
                return;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "timed out waiting for stats condition"
            );
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    }
}

/// Waits until the files whose text holds `word` are those named `want`, as
/// the daemon at `rest_base` tells.
async fn wait_content(rest_base: &str, word: &str, want: &[&str]) {
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    loop {
        // Not answering yet, when it has only just started.
        let url = format!("{rest_base}/search?q=content:{word}&limit=200");
        let found = match reqwest::get(url).await {
            Ok(answer) => Some(answer.json::<SearchResponse>().await.unwrap()),
            Err(_) => None,
        };
        let names = found.map(|f| {
            let mut names: Vec<String> = f.result.into_iter().map(|h| h.name).collect();
            names.sort();
            names
        });
        if names.as_ref().is_some_and(|names| names == want) {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "content:{word} still finds {names:?}, not {want:?}"
        );
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

/// fsd run as a program, so that it lets go of its files as it stops.
struct Fsd(std::process::Child);

impl Fsd {
    fn start(config_path: &Path) -> Self {
        let child = std::process::Command::new(env!("CARGO_BIN_EXE_fsd"))
            .arg("--config")
            .arg(config_path)
            .arg("daemon")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        Self(child)
    }

    /// `fsd stop`, so it saves its index.
    fn stop(mut self, config_path: &Path) {
        let stopped = std::process::Command::new(env!("CARGO_BIN_EXE_fsd"))
            .arg("--config")
            .arg(config_path)
            .arg("stop")
            .status()
            .unwrap();
        assert!(stopped.success());
        self.0.wait().unwrap();
    }
}

impl Drop for Fsd {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Sends a config change to the daemon listening on `ipc`.
async fn change_config_at(
    ipc: &str,
    change: fs_protocol::ipc_protocol::ConfigChange,
) -> fs_protocol::ipc_protocol::ConfigApplied {
    use fs_protocol::ipc_protocol::{IpcRequest, IpcResponse};
    let mut client = fs_protocol::ipc_client::IpcClient::connect(Path::new(ipc))
        .await
        .unwrap();

    match client
        .request(IpcRequest::ConfigChange { change })
        .await
        .unwrap()
    {
        IpcResponse::ConfigApplied(a) => a,
        other => panic!("unexpected {other:?}"),
    }
}

impl Drop for TestDaemon {
    fn drop(&mut self) {
        self.shutdown.cancel();
        // _permit is dropped here, releasing the gate for the next test.
    }
}

// ---------------------------------------------------------------------------
// REST response shapes
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
struct StatsResponse {
    total_files: u64,
    #[allow(dead_code)]
    total_dirs: u64,
    content_indexed: u64,
    archive_entries_indexed: u64,
    #[allow(dead_code)]
    archives_crawled: u64,
    events_processed: u64,
    #[allow(dead_code)]
    last_crawl_secs: u64,
}

#[derive(Debug, Deserialize)]
struct SearchResponse {
    result: Vec<SearchHit>,
    total: usize,
    #[allow(dead_code)]
    took_ms: u64,
    #[allow(dead_code)]
    mode: String,
}

#[derive(Debug, Deserialize)]
struct SearchHit {
    path: String,
    name: String,
    #[allow(dead_code)]
    archive_path: Option<String>,
    archive_entry: Option<String>,
}

#[derive(Debug, Serialize)]
struct OpenBody {
    path: String,
}

#[derive(Debug, Deserialize)]
struct OpenResponse {
    #[allow(dead_code)]
    opened: bool,
    temp_path: Option<String>,
}

// ---------------------------------------------------------------------------
// Helper: create a small ZIP with named entries
// ---------------------------------------------------------------------------

fn make_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    ferry_zip::write(entries.iter().map(|(name, data)| (*name, *data, false))).unwrap()
}

// ---------------------------------------------------------------------------
// Integration tests
// ---------------------------------------------------------------------------

/// Full crawl: 10 files created before daemon starts → all appear in index.
#[tokio::test]
async fn test_full_crawl_and_search() {
    let dir = TempDir::new().unwrap();
    let watch_dir = TempDir::new().unwrap();

    // Create 6 .rs and 4 .toml files.
    for i in 0..6 {
        std::fs::write(
            watch_dir.path().join(format!("main{i}.rs")),
            b"fn main() {}",
        )
        .unwrap();
    }
    for i in 0..4 {
        std::fs::write(
            watch_dir.path().join(format!("config{i}.toml")),
            b"key = \"val\"",
        )
        .unwrap();
    }

    let daemon = TestDaemon::start(watch_dir.path(), dir).await;

    // Wait for the crawl to index all 10 files (max 30 s).
    daemon
        .wait_until(Duration::from_secs(30), |s| s.total_files >= 10)
        .await;

    // ── query: *.rs → 6 results ──────────────────────────────────────────
    let resp = daemon.search("*.rs").await;
    assert_eq!(
        resp.result.len(),
        6,
        "expected 6 .rs files, got {}",
        resp.result.len()
    );
    assert!(resp.result.iter().all(|h| h.path.ends_with(".rs")));

    // ── query: *.toml → 4 results ────────────────────────────────────────
    let resp = daemon.search("*.toml").await;
    assert_eq!(resp.result.len(), 4);

    // ── query: dm:today → all 10 files created today ─────────────────────
    let resp = daemon.search("dm:today").await;
    assert!(resp.total >= 10, "dm:today should return all files");

    // ── query: size:tiny → all 10 files are < 100 KB ─────────────────────
    let resp = daemon.search("size:tiny").await;
    assert!(resp.total >= 10);
}

/// Incremental update: new file → appears; deleted → disappears.
#[tokio::test]
async fn test_incremental_update() {
    let dir = TempDir::new().unwrap();
    let watch_dir = TempDir::new().unwrap();

    // Start with an empty watch dir.
    let daemon = TestDaemon::start(watch_dir.path(), dir).await;

    // ── create a file ─────────────────────────────────────────────────────
    let new_file = watch_dir.path().join("new_file.rs");
    let ev0 = daemon.stats().await.events_processed;
    std::fs::write(&new_file, b"fn hello() {}").unwrap();

    // Snapshot-then-wait: capture events_processed before the action, then
    // wait until it increases. This avoids counting errors when one action
    // (e.g. rename) produces more than one watcher event.
    daemon
        .wait_until(Duration::from_secs(10), |s| s.events_processed > ev0)
        .await;

    let resp = daemon.search("new_file.rs").await;
    assert_eq!(resp.result.len(), 1, "new file must appear in search");

    // ── rename the file ───────────────────────────────────────────────────
    let renamed_file = watch_dir.path().join("renamed_file.rs");
    let ev1 = daemon.stats().await.events_processed;
    std::fs::rename(&new_file, &renamed_file).unwrap();

    daemon
        .wait_until(Duration::from_secs(10), |s| s.events_processed > ev1)
        .await;

    let resp = daemon.search("new_file.rs").await;
    assert_eq!(
        resp.result.len(),
        0,
        "old name must not appear after rename"
    );

    let resp = daemon.search("renamed_file.rs").await;
    assert_eq!(resp.result.len(), 1, "new name must appear after rename");

    // ── delete the renamed file ───────────────────────────────────────────
    let ev2 = daemon.stats().await.events_processed;
    std::fs::remove_file(&renamed_file).unwrap();

    daemon
        .wait_until(Duration::from_secs(10), |s| s.events_processed > ev2)
        .await;

    let resp = daemon.search("renamed_file.rs").await;
    assert_eq!(
        resp.result.len(),
        0,
        "deleted file must disappear from search"
    );
}

/// A folder added to watch_paths while the daemon runs is crawled, and
/// then watched. An edit of the file alone does nothing until it is sent
/// as a config change.
#[tokio::test]
async fn test_watch_path_added_while_running() {
    let dir = TempDir::new().unwrap();
    let watch_dir = TempDir::new().unwrap();
    let added = TempDir::new().unwrap();
    std::fs::write(added.path().join("was_there.txt"), b"x").unwrap();

    let daemon = TestDaemon::start(watch_dir.path(), dir).await;
    daemon
        .wait_until(Duration::from_secs(30), |s| s.last_crawl_secs > 0)
        .await;
    assert_eq!(daemon.search("was_there.txt").await.total, 0);

    daemon.edit_watch_paths_by_hand(added.path());
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert_eq!(
        daemon.search("was_there.txt").await.total,
        0,
        "not followed"
    );
    let applied = daemon.apply_config_file().await;
    assert!(applied.restart.is_empty(), "{applied:?}");
    wait_for_hits(&daemon, "was_there.txt", 30, |p| p.len() == 1).await;

    std::fs::write(added.path().join("came_later.txt"), b"y").unwrap();
    wait_for_hits(&daemon, "came_later.txt", 15, |p| p.len() == 1).await;
}

/// The REST server follows its settings: turned off it lets go of its port
/// and ends the event streams it sends, and turned on again it listens on the
/// port it is given, with no restart.
#[tokio::test]
async fn rest_turns_off_and_on_without_a_restart() {
    let watch = TempDir::new().unwrap();
    let daemon = TestDaemon::start(watch.path(), TempDir::new().unwrap()).await;
    let client = reqwest::Client::new();
    let health = |base: &str| client.get(format!("{base}/health")).send();

    let mut events = client.get(daemon.url("/events")).send().await.unwrap();
    assert!(events.status().is_success());

    let applied = daemon.set_config("api.rest_enabled", "false").await;
    assert!(applied.restart.is_empty(), "{applied:?}");
    assert!(applied.problems.is_empty(), "{applied:?}");
    let ended = tokio::time::timeout(Duration::from_secs(10), async {
        while let Ok(Some(_)) = events.chunk().await {}
    })
    .await;
    assert!(ended.is_ok(), "the event stream did not end");
    assert!(health(&daemon.rest_base).await.is_err(), "still listening");

    let port = free_port();
    daemon.set_config("api.rest_port", &port.to_string()).await;
    let applied = daemon.set_config("api.rest_enabled", "true").await;
    assert!(applied.restart.is_empty(), "{applied:?}");
    assert!(applied.problems.is_empty(), "{applied:?}");
    let moved = format!("http://127.0.0.1:{port}");
    assert!(health(&moved).await.unwrap().status().is_success());

    // The same address again: the stopped server's port is taken back.
    let applied = daemon
        .set_config("api.rest_cors_origins", "[\"http://localhost:5173\"]")
        .await;
    assert!(applied.problems.is_empty(), "{applied:?}");
    let answer = client
        .get(format!("{moved}/health"))
        .header("Origin", "http://localhost:5173")
        .send()
        .await
        .unwrap();
    assert_eq!(
        answer.headers()["access-control-allow-origin"],
        "http://localhost:5173"
    );

    // A port in use is reported, and fsd runs on without REST.
    let taken = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let taken_port = taken.local_addr().unwrap().port();
    let applied = daemon
        .set_config("api.rest_port", &taken_port.to_string())
        .await;
    assert_eq!(applied.problems.len(), 1, "{applied:?}");
    assert!(applied.problems[0].contains("REST"), "{applied:?}");
}

/// gRPC follows api.grpc_enabled and api.grpc_port while fsd runs.
#[cfg(feature = "grpc")]
#[tokio::test]
async fn grpc_turns_off_and_on_without_a_restart() {
    let watch = TempDir::new().unwrap();
    let daemon = TestDaemon::start(watch.path(), TempDir::new().unwrap()).await;
    let listening = |port: u16| async move {
        tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .is_ok()
    };
    assert!(listening(daemon.grpc_port).await);

    let applied = daemon.set_config("api.grpc_enabled", "false").await;
    assert!(applied.restart.is_empty(), "{applied:?}");
    assert!(applied.problems.is_empty(), "{applied:?}");
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while listening(daemon.grpc_port).await {
        assert!(std::time::Instant::now() < deadline, "still listening");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    let port = free_port();
    daemon.set_config("api.grpc_port", &port.to_string()).await;
    let applied = daemon.set_config("api.grpc_enabled", "true").await;
    assert!(applied.problems.is_empty(), "{applied:?}");
    assert!(listening(port).await);

    let taken = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let taken_port = taken.local_addr().unwrap().port();
    let applied = daemon
        .set_config("api.grpc_port", &taken_port.to_string())
        .await;
    assert_eq!(applied.problems.len(), 1, "{applied:?}");
    assert!(applied.problems[0].contains("gRPC"), "{applied:?}");
}

/// IPC follows api.ipc_path and api.ipc_enabled while fsd runs, and the
/// request that moves or stops it is still answered.
#[cfg(all(feature = "ipc", unix))]
#[tokio::test]
async fn ipc_moves_and_stops_without_a_restart() {
    use fs_protocol::ipc_protocol::{ConfigChange, IpcRequest, IpcResponse};

    let watch = TempDir::new().unwrap();
    let daemon = TestDaemon::start(watch.path(), TempDir::new().unwrap()).await;
    let mut held = fs_protocol::ipc_client::IpcClient::connect(Path::new(&daemon.ipc))
        .await
        .unwrap();
    assert!(matches!(
        held.request(IpcRequest::Stats).await.unwrap(),
        IpcResponse::Stats(_)
    ));

    let moved = ipc_path_for(next_id());
    let applied = daemon.set_config("api.ipc_path", &moved).await;
    assert!(applied.restart.is_empty(), "{applied:?}");
    assert!(applied.problems.is_empty(), "{applied:?}");
    assert!(!Path::new(&daemon.ipc).exists(), "the old socket is left");
    // A connection to the stopped server is closed.
    assert!(held.request(IpcRequest::Stats).await.is_err());

    let applied = change_config_at(
        &moved,
        ConfigChange::Set {
            key: "api.ipc_enabled".into(),
            value: "false".into(),
        },
    )
    .await;
    assert!(applied.problems.is_empty(), "{applied:?}");
    assert!(!Path::new(&moved).exists(), "still listening");
    // REST still answers.
    daemon.stats().await;
}

/// A folder's size from the index, the folders whose contents the
/// exclusions leave out named for the client to measure.
#[tokio::test]
async fn test_folder_size_over_ipc() {
    use fs_protocol::ipc_client::IpcClient;
    use fs_protocol::ipc_protocol::{IpcRequest, IpcResponse};

    let dir = TempDir::new().unwrap();
    let watch_dir = TempDir::new().unwrap();
    // The index holds real paths: `/private/var`, not `/var`, on a Mac.
    #[cfg(unix)]
    let real = watch_dir.path().canonicalize().unwrap();
    #[cfg(not(unix))]
    let real = watch_dir.path().to_path_buf();
    let w = real.as_path();
    std::fs::create_dir_all(w.join("a/b")).unwrap();
    std::fs::create_dir_all(w.join("a/target/debug")).unwrap();
    std::fs::create_dir_all(w.join("a/empty")).unwrap();
    std::fs::write(w.join("a/one.txt"), vec![0u8; 10]).unwrap();
    std::fs::write(w.join("a/b/two.txt"), vec![0u8; 32]).unwrap();
    std::fs::write(w.join("a/target/debug/big"), vec![0u8; 1000]).unwrap();

    let daemon = TestDaemon::start_with(
        w,
        dir,
        "\n[exclusions]\npath_patterns = [\"**/target/**\"]\n",
    )
    .await;
    daemon
        .wait_until(Duration::from_secs(30), |s| s.last_crawl_secs > 0)
        .await;
    let mut client = IpcClient::connect(Path::new(&daemon.ipc)).await.unwrap();
    let mut ask = async |p: &Path| {
        let path = p.to_string_lossy().into_owned();
        match client
            .request(IpcRequest::FolderSize { path })
            .await
            .unwrap()
        {
            IpcResponse::FolderSize(r) => r,
            other => panic!("unexpected {other:?}"),
        }
    };
    let a = ask(&w.join("a")).await;
    assert!(a.indexed);
    assert_eq!((a.files, a.bytes), (2, 42), "{a:?}");
    assert_eq!(a.folders, 3, "b, target and empty: {a:?}");
    let target = w.join("a/target").to_string_lossy().into_owned();
    assert_eq!(a.skipped, vec![target.clone()]);
    let inside = ask(&w.join("a/target/debug")).await;
    assert_eq!((inside.files, inside.skipped.len()), (0, 1), "{inside:?}");
    assert!(!ask(&w.join("nowhere")).await.indexed);
}

/// A folder a client opens is compared with the index, and what differs is
/// indexed. A polled watch path has no watcher, so nothing else tells fsd.
#[tokio::test]
async fn test_check_folder_over_ipc() {
    use fs_protocol::ipc_client::IpcClient;
    use fs_protocol::ipc_protocol::{IpcRequest, IpcResponse};

    let dir = TempDir::new().unwrap();
    let watch_dir = TempDir::new().unwrap();
    #[cfg(unix)]
    let real = watch_dir.path().canonicalize().unwrap();
    #[cfg(not(unix))]
    let real = watch_dir.path().to_path_buf();
    let w = real.as_path();
    let polled = w.join("polled");
    std::fs::create_dir_all(polled.join("a")).unwrap();
    std::fs::create_dir_all(w.join("watched")).unwrap();
    std::fs::write(polled.join("a/before.txt"), b"x").unwrap();

    let extra = format!(
        "\n[[watch]]\npath = \"{}\"\nmode = \"poll\"\npoll_secs = 3600\n",
        polled.to_string_lossy().replace('\\', "/")
    );
    let daemon = TestDaemon::start_with(&w.join("watched"), dir, &extra).await;
    daemon
        .wait_until(Duration::from_secs(30), |s| s.last_crawl_secs > 0)
        .await;
    wait_for_hits(&daemon, "before.txt", 30, |p| p.len() == 1).await;
    std::fs::remove_file(polled.join("a/before.txt")).unwrap();
    std::fs::write(polled.join("a/missed.txt"), b"y").unwrap();

    let mut client = IpcClient::connect(Path::new(&daemon.ipc)).await.unwrap();
    let mut check = async |p: &Path| {
        let path = p.to_string_lossy().into_owned();
        match client
            .request(IpcRequest::CheckFolder { path })
            .await
            .unwrap()
        {
            IpcResponse::FolderChecked { differences } => differences,
            other => panic!("unexpected {other:?}"),
        }
    };
    assert!(check(&polled.join("a")).await >= 2);
    wait_for_hits(&daemon, "missed.txt", 30, |p| p.len() == 1).await;
    wait_for_hits(&daemon, "before.txt", 30, |p| p.is_empty()).await;
    assert_eq!(check(&polled.join("a")).await, 0, "nothing differs now");
    assert_eq!(
        check(std::env::temp_dir().as_path()).await,
        0,
        "not watched"
    );
}

/// A code folder is added, asked about and removed over IPC, and the config file keeps its
/// comments.
#[tokio::test]
async fn test_code_index_over_ipc() {
    use fs_protocol::code::{CodeAnswer, CodeState};
    use fs_protocol::ipc_client::{IpcClient, IpcClientError};
    use fs_protocol::ipc_protocol::{IpcRequest, IpcResponse};

    let dir = TempDir::new().unwrap();
    let watch_dir = TempDir::new().unwrap();
    let outside = TempDir::new().unwrap();
    #[cfg(unix)]
    let w = watch_dir.path().canonicalize().unwrap();
    #[cfg(not(unix))]
    let w = watch_dir.path().to_path_buf();
    let project = w.join("project");
    std::fs::create_dir_all(project.join("src")).unwrap();
    std::fs::write(project.join("src/has.rs"), b"fn needle() {}").unwrap();
    std::fs::write(project.join("src/lacks.rs"), b"fn hay() {}").unwrap();

    let daemon = TestDaemon::start_with(&w, dir, "\n# a comment to keep\n").await;
    let mut client = IpcClient::connect(Path::new(&daemon.ipc)).await.unwrap();
    let code_of = |e: IpcClientError| match e {
        IpcClientError::DaemonError { code, .. } => code,
        other => panic!("unexpected {other:?}"),
    };
    let text = |p: &Path| p.to_string_lossy().into_owned();

    let refused = client
        .request(IpcRequest::CodeAdd {
            path: text(outside.path()),
        })
        .await
        .unwrap_err();
    assert_eq!(code_of(refused), "NOT_WATCHED");

    let added = client
        .request(IpcRequest::CodeAdd {
            path: text(&project),
        })
        .await
        .unwrap();
    let IpcResponse::CodeFolders(folders) = added else {
        panic!("unexpected {added:?}");
    };
    assert_eq!(folders.len(), 1);
    let config = std::fs::read_to_string(&daemon.config_path).unwrap();
    assert!(config.contains("# a comment to keep"), "{config}");
    assert!(config.contains("[code]"), "{config}");

    let pieces: Vec<String> = ["nee", "eed", "edl", "dle"].map(String::from).into();
    let deadline = std::time::Instant::now() + Duration::from_secs(40);
    let answer = loop {
        let answer: CodeAnswer = client
            .code_files(text(&project), pieces.clone(), Vec::new(), false)
            .await
            .unwrap();
        // Until then every file is named to be read, never left out.
        if answer.state == CodeState::Ready && answer.unread.is_empty() {
            break answer;
        }
        assert!(
            answer.state != CodeState::Ready
                || answer.files.contains(&"src/has.rs".to_string())
                || answer.unread.contains(&"src/has.rs".to_string()),
            "{answer:?}"
        );
        assert!(std::time::Instant::now() < deadline, "{answer:?}");
        tokio::time::sleep(Duration::from_millis(200)).await;
    };
    assert_eq!(answer.files, ["src/has.rs"]);

    let refused = client
        .code_files(text(&project), vec!["ab".into()], Vec::new(), false)
        .await
        .unwrap_err();
    assert_eq!(code_of(refused), "INVALID_QUERY");
    let refused = client
        .request(IpcRequest::CodeFilesMore { from: 0 })
        .await
        .unwrap_err();
    assert_eq!(code_of(refused), "NO_ANSWER");

    let listed = client.request(IpcRequest::CodeFolders).await.unwrap();
    let IpcResponse::CodeFolders(folders) = listed else {
        panic!("unexpected {listed:?}");
    };
    assert_eq!(folders[0].state, CodeState::Ready);
    assert_eq!(folders[0].files, 2);
    assert!(folders[0].disk_bytes > 0);

    let removed = client
        .request(IpcRequest::CodeRemove {
            path: text(&project),
        })
        .await
        .unwrap();
    assert!(matches!(removed, IpcResponse::CodeFolders(ref f) if f.is_empty()));
    let gone = client
        .code_files(text(&project), pieces, Vec::new(), false)
        .await
        .unwrap();
    assert_eq!(gone.state, CodeState::NotIndexed);
    let config = std::fs::read_to_string(&daemon.config_path).unwrap();
    assert!(config.contains("# a comment to keep"), "{config}");
    assert!(project.join("src/has.rs").exists());
}

/// Watch paths change over IPC (the `fs watch` commands) and REST, and the
/// change reaches the config file.
#[tokio::test]
async fn test_watch_paths_change_over_the_apis() {
    use fs_protocol::ipc_client::IpcClient;
    use fs_protocol::ipc_protocol::{IpcRequest, IpcResponse, RootState};

    let dir = TempDir::new().unwrap();
    let watch_dir = TempDir::new().unwrap();
    let added = TempDir::new().unwrap();
    std::fs::write(added.path().join("over_ipc.txt"), b"x").unwrap();

    let daemon = TestDaemon::start(watch_dir.path(), dir).await;
    daemon
        .wait_until(Duration::from_secs(30), |s| s.last_crawl_secs > 0)
        .await;

    let mut client = IpcClient::connect(Path::new(&daemon.ipc)).await.unwrap();
    let path = added.path().to_string_lossy().into_owned();
    let r = match client
        .request(IpcRequest::WatchAdd { path: path.clone() })
        .await
        .unwrap()
    {
        IpcResponse::Roots(r) => r,
        other => panic!("unexpected {other:?}"),
    };
    assert_eq!(r.roots.len(), 2, "{:?}", r.roots);
    assert_eq!(r.status[0].state, RootState::Ready);
    assert_ne!(r.status[1].state, RootState::Ready, "not crawled yet");
    wait_for_hits(&daemon, "over_ipc.txt", 30, |p| p.len() == 1).await;
    // Ready once its crawl ends: the root folder and its file.
    let deadline = std::time::Instant::now() + Duration::from_secs(15);
    loop {
        let r = match client.request(IpcRequest::Roots).await.unwrap() {
            IpcResponse::Roots(r) => r,
            other => panic!("unexpected {other:?}"),
        };
        if r.status[1].state == RootState::Ready {
            assert_eq!(r.status[1].entries, 2);
            break;
        }
        assert!(std::time::Instant::now() < deadline, "{:?}", r.status);
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let file = fs_daemon::config::load(&daemon.config_path).unwrap();
    assert_eq!(file.watch_paths.len(), 2);

    let listed: serde_json::Value = reqwest::get(daemon.url("/watch_paths"))
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(listed["watch_paths"].as_array().unwrap().len(), 2);
    assert_eq!(listed["roots"][1]["state"], "ready");
    assert_eq!(listed["roots"][1]["entries"], 2);

    // No token is configured, so REST refuses the change.
    let refused = reqwest::Client::new()
        .post(daemon.url("/watch_paths"))
        .json(&serde_json::json!({ "path": path }))
        .send()
        .await
        .unwrap();
    assert_eq!(refused.status(), reqwest::StatusCode::FORBIDDEN);
    let refused = reqwest::get(daemon.url("/config")).await.unwrap();
    assert_eq!(refused.status(), reqwest::StatusCode::FORBIDDEN);

    // The config over IPC: a key's value, and a change the daemon runs with.
    use fs_protocol::ipc_protocol::ConfigChange;
    let key = |k: &str| IpcRequest::ConfigGet {
        key: Some(k.into()),
    };
    match client
        .request(key("indexer.commit_interval_secs"))
        .await
        .unwrap()
    {
        IpcResponse::Config(v) => assert_eq!((v.text.as_str(), v.from_file), ("1", true)),
        other => panic!("unexpected {other:?}"),
    }
    let change = ConfigChange::Set {
        key: "search.default_limit".into(),
        value: "3".into(),
    };
    match client
        .request(IpcRequest::ConfigChange { change })
        .await
        .unwrap()
    {
        IpcResponse::ConfigApplied(a) => assert!(a.restart.is_empty(), "{a:?}"),
        other => panic!("unexpected {other:?}"),
    }
    match client.request(key("search.default_limit")).await.unwrap() {
        IpcResponse::Config(v) => assert_eq!((v.text.as_str(), v.from_file), ("3", true)),
        other => panic!("unexpected {other:?}"),
    }

    let roots = match client
        .request(IpcRequest::WatchRemove {
            path,
            forget: false,
        })
        .await
        .unwrap()
    {
        IpcResponse::Roots(r) => r.roots,
        other => panic!("unexpected {other:?}"),
    };
    assert_eq!(roots.len(), 1, "{roots:?}");
    let file = fs_daemon::config::load(&daemon.config_path).unwrap();
    assert_eq!(file.watch_paths.len(), 1);
    assert!(
        client
            .request(IpcRequest::WatchAdd {
                path: "relative".into()
            })
            .await
            .is_err()
    );
}

/// A watch path holding the daemon's own data and log folders: they are not
/// indexed, so their writes do not come back as events and the daemon goes
/// idle.
#[tokio::test]
async fn test_own_folders_under_a_watch_path_are_ignored() {
    let dir = TempDir::new().unwrap();
    let watch = dir.path().to_path_buf();
    std::fs::write(watch.join("mine.txt"), b"x").unwrap();
    let daemon = TestDaemon::start(&watch, dir).await;
    daemon
        .wait_until(Duration::from_secs(30), |s| s.last_crawl_secs > 0)
        .await;
    wait_for_hits(&daemon, "mine.txt", 15, |p| p.len() == 1).await;
    // A few commit intervals (1 s here) and snapshot-free idle time.
    tokio::time::sleep(Duration::from_secs(2)).await;
    let before = daemon.stats().await.events_processed;
    tokio::time::sleep(Duration::from_secs(4)).await;
    assert_eq!(daemon.stats().await.events_processed, before);
    assert_eq!(daemon.search("index.fsid").await.total, 0);
}

/// A watch path removed with `forget` leaves the index; one removed without
/// it stays searchable.
#[tokio::test]
async fn test_a_forgotten_watch_path_leaves_the_index() {
    use fs_protocol::ipc_client::IpcClient;
    use fs_protocol::ipc_protocol::IpcRequest;

    let dir = TempDir::new().unwrap();
    let watch_dir = TempDir::new().unwrap();
    let kept = TempDir::new().unwrap();
    let forgotten = TempDir::new().unwrap();
    std::fs::write(kept.path().join("stays_listed.txt"), b"x").unwrap();
    std::fs::create_dir(forgotten.path().join("sub")).unwrap();
    std::fs::write(forgotten.path().join("sub").join("goes_away.txt"), b"x").unwrap();

    let daemon = TestDaemon::start(watch_dir.path(), dir).await;
    daemon
        .wait_until(Duration::from_secs(30), |s| s.last_crawl_secs > 0)
        .await;
    let mut client = IpcClient::connect(Path::new(&daemon.ipc)).await.unwrap();
    for d in [&kept, &forgotten] {
        client
            .request(IpcRequest::WatchAdd {
                path: d.path().to_string_lossy().into_owned(),
            })
            .await
            .unwrap();
    }
    wait_for_hits(&daemon, "stays_listed.txt", 30, |p| p.len() == 1).await;
    wait_for_hits(&daemon, "goes_away.txt", 30, |p| p.len() == 1).await;
    let before = daemon.stats().await.total_files;

    for (d, forget) in [(&kept, false), (&forgotten, true)] {
        client
            .request(IpcRequest::WatchRemove {
                path: d.path().to_string_lossy().into_owned(),
                forget,
            })
            .await
            .unwrap();
    }
    wait_for_hits(&daemon, "goes_away.txt", 15, |p| p.is_empty()).await;
    wait_for_hits(&daemon, "sub", 15, |p| p.is_empty()).await;
    assert_eq!(daemon.search("stays_listed.txt").await.total, 1);
    daemon
        .wait_until(Duration::from_secs(10), |s| s.total_files < before)
        .await;
}

/// Adding the parent of a watch path replaces it: one watch path, crawled
/// once, that still covers the child's files and follows its changes.
#[tokio::test]
async fn test_an_added_parent_takes_in_its_child_watch_path() {
    use fs_protocol::ipc_client::IpcClient;
    use fs_protocol::ipc_protocol::{IpcRequest, IpcResponse};

    let dir = TempDir::new().unwrap();
    let watch_dir = TempDir::new().unwrap();
    let outer = TempDir::new().unwrap();
    let child = outer.path().join("child");
    std::fs::create_dir(&child).unwrap();
    std::fs::write(child.join("in_child.txt"), b"x").unwrap();
    std::fs::write(outer.path().join("in_outer.txt"), b"x").unwrap();

    let daemon = TestDaemon::start(watch_dir.path(), dir).await;
    daemon
        .wait_until(Duration::from_secs(30), |s| s.last_crawl_secs > 0)
        .await;
    let mut client = IpcClient::connect(Path::new(&daemon.ipc)).await.unwrap();
    let mut add = async |p: &Path| match client
        .request(IpcRequest::WatchAdd {
            path: p.to_string_lossy().into_owned(),
        })
        .await
        .unwrap()
    {
        IpcResponse::Roots(r) => r.roots,
        other => panic!("unexpected {other:?}"),
    };
    assert_eq!(add(&child).await.len(), 2);
    wait_for_hits(&daemon, "in_child.txt", 30, |p| p.len() == 1).await;
    assert_eq!(add(outer.path()).await.len(), 2, "the child is replaced");
    wait_for_hits(&daemon, "in_outer.txt", 30, |p| p.len() == 1).await;
    assert_eq!(daemon.search("in_child.txt").await.total, 1);

    std::fs::write(child.join("later.txt"), b"y").unwrap();
    wait_for_hits(&daemon, "later.txt", 15, |p| p.len() == 1).await;
    let file = fs_daemon::config::load(&daemon.config_path).unwrap();
    assert_eq!(file.watch_paths.len(), 2);
}

/// A watch path that disappears is offline: its entries stay, and nothing
/// else is crawled. When it comes back, what changed meanwhile is found.
#[tokio::test]
async fn test_a_watch_path_that_goes_offline_and_comes_back() {
    use fs_protocol::ipc_client::IpcClient;
    use fs_protocol::ipc_protocol::{IpcRequest, IpcResponse, RootsResponse};

    let dir = TempDir::new().unwrap();
    let watch_dir = TempDir::new().unwrap();
    let holder = TempDir::new().unwrap();
    let root = holder.path().join("drive");
    let away = holder.path().join("unplugged");
    std::fs::create_dir(&root).unwrap();
    std::fs::write(root.join("before.txt"), b"x").unwrap();

    let daemon = TestDaemon::start(watch_dir.path(), dir).await;
    daemon
        .wait_until(Duration::from_secs(30), |s| s.last_crawl_secs > 0)
        .await;
    let mut client = IpcClient::connect(Path::new(&daemon.ipc)).await.unwrap();
    client
        .request(IpcRequest::WatchAdd {
            path: root.to_string_lossy().into_owned(),
        })
        .await
        .unwrap();
    wait_for_hits(&daemon, "before.txt", 30, |p| p.len() == 1).await;

    async fn roots(client: &mut IpcClient) -> RootsResponse {
        match client.request(IpcRequest::Roots).await.unwrap() {
            IpcResponse::Roots(r) => r,
            other => panic!("unexpected {other:?}"),
        }
    }
    async fn wait_state(client: &mut IpcClient, i: usize, state: &str) {
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        loop {
            let r = roots(client).await;
            if r.status[i].state.label() == state {
                return;
            }
            assert!(std::time::Instant::now() < deadline, "{:?}", r.status);
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }
    wait_state(&mut client, 1, "ready").await;
    let listed: serde_json::Value = reqwest::get(daemon.url("/watch_paths"))
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let first_crawl_done = listed["roots"][0]["finished"].clone();

    std::fs::rename(&root, &away).unwrap();
    wait_state(&mut client, 1, "offline").await;
    assert_eq!(daemon.search("before.txt").await.total, 1, "entries stay");

    std::fs::write(away.join("meanwhile.txt"), b"y").unwrap();
    std::fs::rename(&away, &root).unwrap();
    wait_for_hits(&daemon, "meanwhile.txt", 30, |p| p.len() == 1).await;
    wait_state(&mut client, 1, "ready").await;
    assert_eq!(daemon.search("before.txt").await.total, 1);

    let listed: serde_json::Value = reqwest::get(daemon.url("/watch_paths"))
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        listed["roots"][0]["finished"], first_crawl_done,
        "not crawled again"
    );
}

/// A subscriber hears about watch-path changes, crawls and applied changes,
/// over IPC and as server-sent events.
#[tokio::test]
async fn test_subscribers_hear_what_changes() {
    use fs_protocol::ipc_client::IpcClient;
    use fs_protocol::ipc_protocol::{IpcRequest, IpcResponse, Notice, RootState};

    let dir = TempDir::new().unwrap();
    let watch_dir = TempDir::new().unwrap();
    let added = TempDir::new().unwrap();
    let daemon = TestDaemon::start(watch_dir.path(), dir).await;
    daemon
        .wait_until(Duration::from_secs(30), |s| s.last_crawl_secs > 0)
        .await;

    let mut sub = IpcClient::connect(Path::new(&daemon.ipc)).await.unwrap();
    assert!(matches!(
        sub.request(IpcRequest::Subscribe { kinds: vec![] })
            .await
            .unwrap(),
        IpcResponse::Subscribed
    ));
    let mut sse = reqwest::get(daemon.url("/events?kinds=root"))
        .await
        .unwrap();
    assert_eq!(sse.status(), reqwest::StatusCode::OK);

    let path = added.path().to_string_lossy().into_owned();
    let mut client = IpcClient::connect(Path::new(&daemon.ipc)).await.unwrap();
    client
        .request(IpcRequest::WatchAdd { path: path.clone() })
        .await
        .unwrap();
    let next = async |sub: &mut IpcClient| {
        tokio::time::timeout(Duration::from_secs(20), sub.next_notice())
            .await
            .expect("a notice in time")
            .unwrap()
    };
    let mut heard_paths = false;
    loop {
        match next(&mut sub).await {
            Notice::WatchPaths { roots } => heard_paths = roots.len() == 2,
            Notice::Root {
                root,
                state: RootState::Ready,
                ..
            } => {
                let r = fs_daemon::config::load(&daemon.config_path).unwrap();
                assert!(r.watch_paths.iter().any(|p| p.to_string_lossy() == root));
                break;
            }
            _ => {}
        }
    }
    assert!(heard_paths, "the watch-path change came first");

    std::fs::write(added.path().join("heard.txt"), b"x").unwrap();
    loop {
        if let Notice::Applied { events, folders } = next(&mut sub).await {
            assert!(events >= 1);
            assert!(folders.iter().any(|f| {
                f.ends_with(added.path().file_name().unwrap().to_string_lossy().as_ref())
            }));
            break;
        }
    }

    let mut text = String::new();
    while !text.contains("\"ready\"") {
        let chunk = tokio::time::timeout(Duration::from_secs(10), sse.chunk())
            .await
            .expect("an event in time")
            .unwrap()
            .expect("the stream stays open");
        text.push_str(&String::from_utf8_lossy(&chunk));
    }
    assert!(text.contains("\"kind\":\"root\""), "{text}");
    assert!(!text.contains("applied"), "{text}");
}

/// A `[[watch]]` table added to the config: a polled watch path, with no
/// full text and an exclusion of its own, found by its scans.
#[tokio::test]
async fn test_a_polled_watch_path_with_its_own_settings() {
    let dir = TempDir::new().unwrap();
    let watch_dir = TempDir::new().unwrap();
    let share = TempDir::new().unwrap();
    std::fs::write(share.path().join("on_share.txt"), b"zebrapoll").unwrap();
    std::fs::create_dir(share.path().join("@eaDir")).unwrap();
    std::fs::write(share.path().join("@eaDir").join("thumb.txt"), b"x").unwrap();
    std::fs::write(watch_dir.path().join("local.txt"), b"zebrapoll").unwrap();

    let daemon = TestDaemon::start(watch_dir.path(), dir).await;
    daemon
        .wait_until(Duration::from_secs(30), |s| s.last_crawl_secs > 0)
        .await;
    let share_path = share.path().to_string_lossy().replace('\\', "/");
    let mut text = std::fs::read_to_string(&daemon.config_path).unwrap();
    text.push_str(&format!(
        "\n[[watch]]\npath = \"{share_path}\"\nmode = \"poll\"\npoll_secs = 1\n\
         content = false\nexclude = [\"**/@eaDir/**\"]\n"
    ));
    std::fs::write(&daemon.config_path, text).unwrap();
    daemon.apply_config_file().await;

    wait_for_hits(&daemon, "on_share.txt", 30, |p| p.len() == 1).await;
    std::fs::write(share.path().join("polled_in.txt"), b"y").unwrap();
    wait_for_hits(&daemon, "polled_in.txt", 15, |p| p.len() == 1).await;
    assert_eq!(
        daemon.search("thumb.txt").await.total,
        0,
        "its own exclusion"
    );
    // Commits run every second here; the share's text is never indexed.
    wait_for_hits(&daemon, "content:zebrapoll", 15, |p| p.len() == 1).await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    let hits = wait_for_hits(&daemon, "content:zebrapoll", 5, |p| p.len() == 1).await;
    assert!(hits[0].ends_with("local.txt"), "{hits:?}");
}

/// Polls `query` until `ok` holds for its hits, or panics after `secs`.
async fn wait_for_hits(
    daemon: &TestDaemon,
    query: &str,
    secs: u64,
    ok: impl Fn(&[String]) -> bool,
) -> Vec<String> {
    let deadline = std::time::Instant::now() + Duration::from_secs(secs);
    loop {
        let paths: Vec<String> = daemon
            .search(query)
            .await
            .result
            .into_iter()
            .map(|h| h.path)
            .collect();
        if ok(&paths) {
            return paths;
        }
        if std::time::Instant::now() > deadline {
            panic!("{query}: still {paths:?} after {secs}s");
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

/// A renamed folder's contents, and their text, move with it; a folder
/// moved in from outside the watched tree brings its contents along.
#[tokio::test]
async fn test_directory_rename_and_move_in() {
    let dir = TempDir::new().unwrap();
    let watch_dir = TempDir::new().unwrap();
    let outside = TempDir::new().unwrap();

    let old = watch_dir.path().join("olddir");
    std::fs::create_dir_all(old.join("sub")).unwrap();
    std::fs::write(old.join("notes.txt"), b"zebraquartz inside").unwrap();
    std::fs::write(old.join("sub").join("deep.rs"), b"fn x() {}").unwrap();

    let daemon = TestDaemon::start(watch_dir.path(), dir).await;
    daemon
        .wait_until(Duration::from_secs(30), |s| s.content_indexed >= 2)
        .await;
    wait_for_hits(&daemon, "content:zebraquartz", 10, |p| p.len() == 1).await;

    let new = watch_dir.path().join("newdir");
    std::fs::rename(&old, &new).unwrap();

    wait_for_hits(&daemon, "deep.rs", 15, |p| {
        p.len() == 1 && p[0].contains("newdir")
    })
    .await;
    wait_for_hits(&daemon, "content:zebraquartz", 15, |p| {
        p.len() == 1 && p[0].contains("newdir")
    })
    .await;
    wait_for_hits(&daemon, "olddir", 15, |p| p.is_empty()).await;

    let parcel = outside.path().join("parcel");
    std::fs::create_dir_all(parcel.join("inner")).unwrap();
    std::fs::write(parcel.join("inner").join("cargo.md"), b"# hi").unwrap();
    // Same volume, so this is a rename into the tree, not a copy.
    if std::fs::rename(&parcel, watch_dir.path().join("parcel")).is_ok() {
        wait_for_hits(&daemon, "cargo.md", 15, |p| {
            p.len() == 1 && p[0].contains("parcel")
        })
        .await;
    }
}

/// A dupe search pages like any other: a later page holds the next groups' files.
#[tokio::test]
async fn test_dupe_search_pages() {
    let dir = TempDir::new().unwrap();
    let watch_dir = TempDir::new().unwrap();
    for (i, body) in ["a", "b", "cc", "dd", "eee", "fff"].iter().enumerate() {
        std::fs::write(watch_dir.path().join(format!("f{i}.txt")), body).unwrap();
    }
    let daemon = TestDaemon::start(watch_dir.path(), dir).await;
    daemon
        .wait_until(Duration::from_secs(30), |s| s.total_files >= 6)
        .await;
    let page = |offset: usize| {
        let url = daemon.url(&format!(
            "/search?q=sizedupe:%20file:&limit=2&offset={offset}"
        ));
        async move {
            let r: SearchResponse = reqwest::get(url).await.unwrap().json().await.unwrap();
            r.result.into_iter().map(|h| h.path).collect::<Vec<_>>()
        }
    };
    let mut seen = Vec::new();
    for offset in [0, 2, 4] {
        let hits = page(offset).await;
        assert_eq!(hits.len(), 2, "page at {offset}: {hits:?}");
        seen.extend(hits);
    }
    seen.sort();
    seen.dedup();
    assert_eq!(seen.len(), 6, "{seen:?}");
    assert!(page(6).await.is_empty());
}

/// Content search: file containing "TODO: fix this" → returned by content:TODO.
#[tokio::test]
async fn test_content_search() {
    let dir = TempDir::new().unwrap();
    let watch_dir = TempDir::new().unwrap();

    std::fs::write(
        watch_dir.path().join("task.rs"),
        b"// TODO: fix this\nfn foo() {}",
    )
    .unwrap();

    let daemon = TestDaemon::start(watch_dir.path(), dir).await;

    // Wait for content indexing (may take slightly longer than metadata).
    daemon
        .wait_until(Duration::from_secs(30), |s| s.content_indexed >= 1)
        .await;

    // Commit tantivy (commit_interval_secs = 1 in test config, so wait a bit).
    tokio::time::sleep(Duration::from_secs(2)).await;

    let resp = daemon.search("content:TODO").await;
    assert!(
        resp.result.iter().any(|h| h.path.ends_with("task.rs")),
        "task.rs must appear in content:TODO search, got {:?}",
        resp.result.iter().map(|h| &h.path).collect::<Vec<_>>()
    );
}

/// A content search pages like any other: a later page holds the next files.
#[tokio::test]
async fn test_content_search_pages() {
    let dir = TempDir::new().unwrap();
    let watch_dir = TempDir::new().unwrap();
    for i in 0..5 {
        std::fs::write(watch_dir.path().join(format!("n{i}.txt")), "zebrapage here").unwrap();
    }
    let daemon = TestDaemon::start(watch_dir.path(), dir).await;
    daemon
        .wait_until(Duration::from_secs(30), |s| s.content_indexed >= 5)
        .await;
    wait_for_hits(&daemon, "content:zebrapage", 10, |p| p.len() == 5).await;
    let page = |offset: usize| {
        let url = daemon.url(&format!(
            "/search?q=content:zebrapage&limit=2&offset={offset}"
        ));
        async move {
            let r: SearchResponse = reqwest::get(url).await.unwrap().json().await.unwrap();
            r.result.into_iter().map(|h| h.path).collect::<Vec<_>>()
        }
    };
    let mut seen = Vec::new();
    for (offset, n) in [(0, 2), (2, 2), (4, 1)] {
        let hits = page(offset).await;
        assert_eq!(hits.len(), n, "page at {offset}: {hits:?}");
        seen.extend(hits);
    }
    seen.sort();
    seen.dedup();
    assert_eq!(seen.len(), 5, "{seen:?}");
}

/// ZIP inner-file indexing: archive entries are searchable.
#[tokio::test]
async fn test_zip_inner_file_search() {
    let dir = TempDir::new().unwrap();
    let watch_dir = TempDir::new().unwrap();

    // Create a ZIP with 3 .rs files and 1 .png.
    // main.rs contains "TODO" so step 6 (archive content search) can find it.
    let zip_bytes = make_zip(&[
        ("src/main.rs", b"// TODO: implement\nfn main() {}"),
        ("src/lib.rs", b"pub mod foo;"),
        ("src/foo.rs", b"pub fn foo() {}"),
        ("assets/img.png", b"\x89PNG\r\n\x1a\n"),
    ]);
    let zip_path = watch_dir.path().join("project.zip");
    std::fs::write(&zip_path, &zip_bytes).unwrap();

    let daemon = TestDaemon::start(watch_dir.path(), dir).await;

    // Wait for the zip + its 4 inner entries to be indexed.
    // total_files = 1 (the zip) + 4 (inner entries)
    daemon
        .wait_until(Duration::from_secs(30), |s| s.archive_entries_indexed >= 3)
        .await;

    // ── archive: *.rs → 3 inner .rs files ───────────────────────────────
    let resp = daemon.search("archive: *.rs").await;
    assert_eq!(
        resp.result.len(),
        3,
        "expected 3 inner .rs entries, got {} - hits: {:?}",
        resp.result.len(),
        resp.result.iter().map(|h| &h.path).collect::<Vec<_>>()
    );
    assert!(
        resp.result.iter().all(|h| h.archive_entry.is_some()),
        "all hits must have archive_entry set"
    );

    // ── noarchive: *.rs → 0 (no real .rs files on disk) ─────────────────
    let resp = daemon.search("noarchive: *.rs").await;
    assert_eq!(
        resp.result.len(),
        0,
        "noarchive: *.rs must return 0 results"
    );

    // ── step 6: archive: content:TODO → main.rs inner entry ──────────────
    daemon
        .wait_until(Duration::from_secs(15), |s| s.content_indexed >= 1)
        .await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    let resp = daemon.search("archive: content:TODO").await;
    assert!(
        resp.result.iter().any(|h| h.path.ends_with("main.rs")),
        "archive content:TODO must find main.rs inside ZIP, got: {:?}",
        resp.result.iter().map(|h| &h.path).collect::<Vec<_>>()
    );

    // ── step 7: POST /open on inner ZIP entry ────────────────────────────
    let inner_hit = daemon
        .search("archive: *.rs")
        .await
        .result
        .into_iter()
        .find(|h| h.path.ends_with("main.rs"))
        .expect("main.rs inner entry must exist");
    let client = reqwest::Client::new();
    let open_resp = client
        .post(daemon.url("/open"))
        .json(&OpenBody {
            path: inner_hit.path.clone(),
        })
        .send()
        .await
        .unwrap();
    assert!(
        open_resp.status().is_success(),
        "POST /open returned HTTP {} for inner entry {:?}",
        open_resp.status(),
        inner_hit.path
    );
    let open_body = open_resp.json::<OpenResponse>().await.unwrap();
    let temp_path = open_body
        .temp_path
        .expect("temp_path must be set when opening an inner-archive entry");
    let extracted = std::fs::read(&temp_path).unwrap();
    // The daemon's own 30 s cleanup dies with it, before the test ends.
    std::fs::remove_file(&temp_path).unwrap();
    assert_eq!(extracted, b"// TODO: implement\nfn main() {}");

    // ── step 8: delete ZIP → inner entries disappear ─────────────────────
    let events_before = daemon.stats().await.events_processed;
    std::fs::remove_file(&zip_path).unwrap();
    daemon
        .wait_until(Duration::from_secs(10), |s| {
            s.events_processed > events_before
        })
        .await;
    // Give the indexer a moment to process the removal of inner entries.
    tokio::time::sleep(Duration::from_secs(1)).await;
    let resp = daemon.search("archive: *.rs").await;
    assert_eq!(
        resp.result.len(),
        0,
        "after ZIP deletion all inner entries must be removed from search: {:?}",
        resp.result.iter().map(|h| &h.path).collect::<Vec<_>>()
    );
}

/// Query acceptance: all spec §5 query forms parse without error.
#[tokio::test]
async fn test_everything_query_acceptance() {
    let dir = TempDir::new().unwrap();
    let watch_dir = TempDir::new().unwrap();

    let daemon = TestDaemon::start(watch_dir.path(), dir).await;
    // Wait for crawl (empty dir - very fast).
    daemon
        .wait_until(Duration::from_secs(10), |s| s.total_files == 0)
        .await;

    // These must all return HTTP 200 (no parse error), even if result is empty.
    let queries = [
        "*.rs",
        "ext:rs",
        "dm:today",
        "dm:thisweek",
        "dm:last7days",
        "size:tiny",
        "size:small",
        "size:>1mb",
        "size:1kb..10mb",
        "dir:src",
        "fuzzy:main",
        "archive: *.rs",
        "noarchive: *.toml",
        "type:audio",
        "type:document",
        "main.rs AND ext:rs",
        "*.rs OR *.toml",
        "NOT hidden: *.rs",
    ];

    for q in queries {
        let url = daemon.url(&format!("/search?q={q}&limit=10"));
        let status = reqwest::get(&url).await.unwrap().status();
        assert!(status.is_success(), "query {q:?} returned HTTP {status}");
    }
}

/// A `[[watch]]` table turning content off for `dir`, added to a config's text.
fn without_content(mut config: String, dir: &Path) -> String {
    let dir = dir.display();
    config.push_str(&format!("\n[[watch]]\npath = '{dir}'\ncontent = false\n"));
    config
}

/// Two files with the same word, one in a folder of its own, and a zip there
/// with a third. The folder holding them all is resolved, as fsd resolves it.
fn words_to_find() -> (TempDir, std::path::PathBuf, std::path::PathBuf) {
    let watch = TempDir::new().unwrap();
    let root = std::fs::canonicalize(watch.path()).unwrap();
    let private = root.join("private");
    std::fs::create_dir(&private).unwrap();
    std::fs::write(root.join("open.txt"), "plumquartz").unwrap();
    std::fs::write(private.join("secret.txt"), "plumquartz").unwrap();
    let zip = make_zip(&[("zipped.txt", b"plumquartz")]);
    std::fs::write(private.join("box.zip"), zip).unwrap();
    (watch, root, private)
}

const INSIDE_ZIPS: &str =
    "\n[archive_index]\nenabled = true\n[archive_index.inner_extension_limits]\ntxt = 65536\n";
const ALL: [&str; 3] = ["open.txt", "secret.txt", "zipped.txt"];

/// Turning content off takes the kept text away, and turning it on reads it
/// again: for a folder, a watch path and everything, while fsd runs.
#[tokio::test]
async fn content_turned_off_is_forgotten_and_read_again_when_on() {
    let (_watch, root, private) = words_to_find();
    let daemon = TestDaemon::start_with(&root, TempDir::new().unwrap(), INSIDE_ZIPS).await;
    daemon.wait_content("plumquartz", &ALL).await;
    let on = std::fs::read_to_string(&daemon.config_path).unwrap();
    let off = [(&private, &["open.txt"][..]), (&root, &[][..])];
    for (dir, left) in off {
        std::fs::write(&daemon.config_path, without_content(on.clone(), dir)).unwrap();
        daemon.apply_config_file().await;
        daemon.wait_content("plumquartz", left).await;
        std::fs::write(&daemon.config_path, &on).unwrap();
        daemon.apply_config_file().await;
        daemon.wait_content("plumquartz", &ALL).await;
    }
    // All of `[content]`; what is inside zips has its own limits.
    daemon.set_config("content.extension_limits", "{}").await;
    daemon.wait_content("plumquartz", &["zipped.txt"]).await;
    std::fs::write(&daemon.config_path, &on).unwrap();
    daemon.apply_config_file().await;
    daemon.wait_content("plumquartz", &ALL).await;
}

/// The same for a config edited by hand while fsd was stopped.
#[tokio::test]
async fn content_settings_edited_by_hand_apply_at_the_next_start() {
    let _permit = test_gate().acquire_owned().await.unwrap();
    let (_watch, root, private) = words_to_find();
    let dir = TempDir::new().unwrap();
    let port = free_port();
    let ipc = ipc_path_for(next_id());
    let config = write_test_config(&root, dir.path(), port, free_port(), &ipc, INSIDE_ZIPS);
    let rest = format!("http://127.0.0.1:{port}");
    let on = std::fs::read_to_string(&config).unwrap();
    let off = without_content(on.clone(), &private);
    for (text, found) in [(&on, &ALL[..]), (&off, &["open.txt"]), (&on, &ALL)] {
        std::fs::write(&config, text).unwrap();
        let fsd = Fsd::start(&config);
        wait_content(&rest, "plumquartz", found).await;
        fsd.stop(&config);
    }
}
