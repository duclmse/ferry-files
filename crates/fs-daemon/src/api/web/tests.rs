//! Downloads from a server on this computer, which only `Net::for_tests` lets through.

use std::io::{BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};

use tokio_stream::StreamExt as _;

use super::*;

const BODY: &[u8] = b"hello from the web";

fn sha(data: &[u8]) -> String {
    let hash = sha2::Sha256::digest(data);
    hash.iter().map(|b| format!("{b:02x}")).collect()
}

fn answer(to: &mut TcpStream, head: &str, body: &[u8]) {
    let _ = to.write_all(format!("HTTP/1.1 {head}\r\nConnection: close\r\n\r\n").as_bytes());
    let _ = to.write_all(body);
}

fn serve_one(mut s: TcpStream) {
    let mut lines = BufReader::new(s.try_clone().unwrap()).lines();
    let Some(Ok(first)) = lines.next() else {
        return;
    };
    let headers: Vec<String> = lines
        .map_while(|l| l.ok())
        .take_while(|l| !l.is_empty())
        .collect();
    let whole = format!("Content-Length: {}", BODY.len());
    let path = first.split(' ').nth(1).unwrap_or_default();
    let path = path.split('?').next().unwrap_or_default();
    if let Some(n) = path.strip_prefix("/again/") {
        let n: u32 = n.parse().unwrap();
        let to = match n {
            0 => "/file.zip".into(),
            n => format!("/again/{}", n - 1),
        };
        return answer(&mut s, &format!("302 Found\r\nLocation: {to}"), b"");
    }
    match path {
        "/file.zip" => answer(&mut s, &format!("200 OK\r\n{whole}"), BODY),
        "/unsized" => answer(&mut s, "200 OK", BODY),
        "/named" => answer(
            &mut s,
            &format!("200 OK\r\n{whole}\r\nContent-Disposition: attachment; filename=\"../../x\""),
            BODY,
        ),
        "/headers" => answer(&mut s, "200 OK", headers.join("\n").as_bytes()),
        "/private" => answer(&mut s, "302 Found\r\nLocation: http://10.0.0.1/", b""),
        "/loopback" => answer(&mut s, "302 Found\r\nLocation: http://127.0.0.1:1/", b""),
        "/file" => answer(&mut s, "302 Found\r\nLocation: file:///etc/passwd", b""),
        "/missing" => answer(&mut s, "404 Not Found", b""),
        "/short" => answer(&mut s, "200 OK\r\nContent-Length: 1000", BODY),
        "/long" => answer(&mut s, "200 OK\r\nContent-Length: 5", BODY),
        "/huge" => answer(&mut s, "200 OK\r\nContent-Length: 2000000000", BODY),
        "/enormous" => answer(&mut s, "200 OK\r\nContent-Length: 900000000000000000", BODY),
        "/silent" => std::thread::sleep(Duration::from_secs(20)),
        "/stalls" => {
            answer(&mut s, "200 OK\r\nContent-Length: 1000", BODY);
            std::thread::sleep(Duration::from_secs(20));
        }
        "/slow" => {
            answer(&mut s, "200 OK", b"");
            while s.write_all(&[7; 1000]).is_ok() {
                std::thread::sleep(Duration::from_millis(10));
            }
        }
        _ => answer(&mut s, "500 Oops", b""),
    }
}

struct Web {
    dir: tempfile::TempDir,
    downloads: Arc<Downloads>,
    port: u16,
}

/// `web.test` leads to the server here, `inside.test` to a private address, `both.test` to a
/// private address and to the server, and other names nowhere.
fn web_with(byte_within: Duration) -> Web {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let at = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        for s in listener.incoming().flatten() {
            std::thread::spawn(move || serve_one(s));
        }
    });
    let net = get::Net::for_tests(vec![at], byte_within, move |host, port| match host {
        "web.test" => vec![at],
        "inside.test" => vec![SocketAddr::from(([10, 0, 0, 1], port))],
        "both.test" => vec![SocketAddr::from(([192, 168, 0, 1], port)), at],
        _ => vec![],
    });
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("to")).unwrap();
    let data = dir.path().join("data").display().to_string();
    let text = format!("data_dir = {data:?}\nlog_dir = {data:?}\n");
    let file = dir.path().join("config.toml");
    std::fs::write(&file, text).unwrap();
    let mut config = crate::config::load(&file).unwrap();
    config.api.web_downloads = true;
    let config = Arc::new(RwLock::new(config));
    Web {
        downloads: Downloads::with_net(config, CancellationToken::new(), net),
        dir,
        port: at.port(),
    }
}

fn web() -> Web {
    web_with(Duration::from_secs(10))
}

impl Web {
    fn to(&self) -> PathBuf {
        self.dir.path().join("to")
    }

    fn asks(&self, url: &str) -> DownloadRequest {
        DownloadRequest {
            url: url.replace("PORT", &self.port.to_string()),
            folder: self.to().display().to_string(),
            ..Default::default()
        }
    }

    async fn start(&self, req: DownloadRequest) -> Download {
        self.downloads.start(req, None).await.unwrap()
    }

    /// `id` once `is` says so.
    async fn until(&self, id: &str, is: impl Fn(&Download) -> bool) -> Download {
        let mut all = self.downloads.watch(None, CancellationToken::new());
        let found = async {
            loop {
                let d = all.next().await.unwrap().unwrap();
                if d.id == id && is(&d) {
                    return d;
                }
            }
        };
        tokio::time::timeout(Duration::from_secs(15), found)
            .await
            .expect("the download never got there")
    }

    async fn gets(&self, req: DownloadRequest) -> Download {
        let d = self.start(req).await;
        self.until(&d.id, ended).await
    }

    async fn get(&self, path: &str) -> Download {
        self.gets(self.asks(&format!("http://web.test:PORT{path}")))
            .await
    }

    /// The names in the folder, unfinished files too.
    fn names(&self) -> Vec<String> {
        let mut names: Vec<_> = std::fs::read_dir(self.to())
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    fn records(&self) -> usize {
        std::fs::read_dir(records(&self.dir.path().join("data"))).map_or(0, |d| d.count())
    }

    async fn fails(&self, path: &str) -> String {
        let d = self.get(path).await;
        assert_eq!(d.state(), State::Failed, "{path}");
        assert_eq!(self.names(), Vec::<String>::new(), "{path}");
        assert_eq!(self.records(), 0, "{path}");
        d.error
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_is_saved_and_a_taken_name_numbered() {
    let w = web();
    let d = w.get("/file.zip?key=secret").await;
    assert_eq!((d.state(), &*d.error), (State::Finished, ""));
    assert_eq!((d.done, d.total), (BODY.len() as u64, BODY.len() as u64));
    assert_eq!(d.host, "web.test");
    assert!(!format!("{d:?}").contains("secret"));
    let d = w.get("/again/4").await;
    assert_eq!(d.state(), State::Finished, "{}", d.error);
    assert!(d.path.ends_with("file (2).zip"), "{}", d.path);
    assert_eq!(w.names(), ["file (2).zip", "file.zip"]);
    assert_eq!(std::fs::read(w.to().join("file.zip")).unwrap(), BODY);
    assert_eq!(w.records(), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_name_is_the_one_asked_for_else_the_servers_cleaned() {
    let w = web();
    assert_eq!(w.get("/named").await.state(), State::Finished);
    assert_eq!(w.get("/unsized").await.total, BODY.len() as u64);
    let mut req = w.asks("http://web.test:PORT/named");
    req.name = "mine.txt".into();
    w.gets(req.clone()).await;
    assert_eq!(w.names(), ["mine.txt", "unsized", "x"]);
    assert!(!w.dir.path().join("x").exists());
    for name in ["../up", "a/b", "..", ".hidden", "a\\b", "nul"] {
        req.name = name.into();
        let e = w.downloads.start(req.clone(), None).await.unwrap_err();
        assert_eq!(e.code(), tonic::Code::InvalidArgument, "{name}");
    }
}

#[cfg(target_os = "macos")]
#[tokio::test(flavor = "multi_thread")]
async fn a_file_is_marked_as_downloaded() {
    let w = web();
    w.get("/file.zip").await;
    let out = std::process::Command::new("/usr/bin/xattr")
        .arg(w.to().join("file.zip"))
        .output()
        .unwrap();
    assert!(String::from_utf8_lossy(&out.stdout).contains("com.apple.quarantine"));
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_of_this_computers_is_sent() {
    let w = web();
    let d = w.get("/headers").await;
    let sent = std::fs::read_to_string(d.path).unwrap().to_lowercase();
    assert!(sent.contains("accept-encoding: identity"), "{sent}");
    for never in ["cookie", "authorization", "referer"] {
        assert!(!sent.contains(never), "{sent}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn addresses_inside_the_network_are_refused_alike() {
    let w = web();
    for url in [
        "http://127.0.0.1:PORT/file.zip",
        "http://127.0.0.1.:PORT/file.zip",
        "http://2130706433:PORT/file.zip",
        "http://[::ffff:127.0.0.1]:PORT/file.zip",
        "http://192.168.1.1/",
    ] {
        let e = w.downloads.start(w.asks(url), None).await.unwrap_err();
        assert_eq!(e.message(), address::REFUSED, "{url}");
    }
    for url in ["http://inside.test/", "http://nowhere.test/"] {
        let d = w.gets(w.asks(url)).await;
        assert_eq!(d.error, address::REFUSED, "{url}");
    }
    for path in ["/private", "/loopback"] {
        assert_eq!(w.fails(path).await, address::REFUSED);
    }
    assert!(w.fails("/file").await.contains("http and https"));
    assert!(w.fails("/again/5").await.contains("more than 5 times"));
    // Only the address that passed is connected to.
    let d = w.gets(w.asks("http://both.test:PORT/file.zip")).await;
    assert_eq!(d.state(), State::Finished, "{}", d.error);
}

/// A name that leads somewhere public when it's checked and inside the next time it's looked up
/// is connected to where it was checked, as nothing looks it up a second time.
#[tokio::test(flavor = "multi_thread")]
async fn a_name_is_looked_up_once_for_each_request() {
    let w = web();
    let at = SocketAddr::from(([127, 0, 0, 1], w.port));
    let looked = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let count = Arc::clone(&looked);
    let net = get::Net::for_tests(vec![at], Duration::from_secs(5), move |_, port| match count
        .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
    {
        0 => vec![at],
        _ => vec![SocketAddr::from(([169, 254, 169, 254], port))],
    });
    let (port, looks) = (w.port, Arc::clone(&looked));
    tokio::task::spawn_blocking(move || {
        let url = |p: &str| address::parse(&format!("http://web.test:{port}{p}")).unwrap();
        let mut got = Vec::new();
        let mut coming = get::open(url("/file.zip"), &net).unwrap();
        coming.body.read_to_end(&mut got).unwrap();
        assert_eq!(got, BODY);
        assert_eq!(looks.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert_eq!(
            get::open(url("/file.zip"), &net).err().as_deref(),
            Some(address::REFUSED)
        );
    })
    .await
    .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_download_that_goes_wrong_leaves_nothing() {
    let w = web_with(Duration::from_secs(1));
    assert!(w.fails("/missing").await.contains("404"));
    assert!(w.fails("/short").await.contains("broke off"));
    assert!(w.fails("/silent").await.contains("too long"));
    assert!(w.fails("/stalls").await.contains("stopped sending"));
    let mut req = w.asks("http://web.test:PORT/file.zip");
    req.sha256 = sha(b"another file");
    let d = w.gets(req.clone()).await;
    assert!(d.error.contains(&sha(BODY)), "{}", d.error);
    assert_eq!(w.names(), Vec::<String>::new());
    req.sha256 = sha(BODY).to_uppercase();
    assert_eq!(w.gets(req.clone()).await.state(), State::Finished);
    req.sha256 = "abc".into();
    assert!(w.downloads.start(req, None).await.is_err());
    // What comes past the length told isn't the file's.
    let d = w.get("/long").await;
    assert_eq!((d.state(), d.done), (State::Finished, 5));
}

#[tokio::test(flavor = "multi_thread")]
async fn files_too_large_for_the_limit_or_the_disk_are_refused() {
    let w = web();
    w.downloads.config.write().await.api.web_download_max_gb = 1;
    assert!(w.fails("/huge").await.contains("larger than 1 GB"));
    w.downloads.config.write().await.api.web_download_max_gb = 1_000_000_000;
    assert!(w.fails("/enormous").await.contains("not enough room"));
    assert_eq!(kept_free(4 * GB), GB);
    assert_eq!(kept_free(1000 * GB), 50 * GB);
}

/// A server that says nothing of the size is held to the limit by what comes.
#[tokio::test(flavor = "multi_thread")]
async fn bytes_past_the_limit_stop_a_download() {
    let w = web();
    w.downloads.config.write().await.api.web_download_max_gb = 0;
    assert!(w.fails("/unsized").await.contains("larger than"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cancelled_download_leaves_nothing() {
    let w = web();
    let d = w.start(w.asks("http://web.test:PORT/slow")).await;
    let d = w.until(&d.id, |d| d.done > 0).await;
    assert_eq!((d.state(), d.total), (State::Running, 0));
    assert_eq!((w.names().len(), w.records()), (1, 1));
    assert!(w.names()[0].contains(super::super::grpc_files::PART));
    w.downloads.cancel(&d.id, &None).unwrap();
    assert_eq!(w.until(&d.id, ended).await.state(), State::Cancelled);
    assert_eq!((w.names().len(), w.records()), (0, 0));
    // Nothing happens to one that has ended.
    w.downloads.cancel(&d.id, &None).unwrap();
    // Before its server has answered too.
    let d = w.start(w.asks("http://web.test:PORT/silent")).await;
    w.until(&d.id, |d| d.state() == State::Running).await;
    w.downloads.cancel(&d.id, &None).unwrap();
    assert_eq!(w.until(&d.id, ended).await.state(), State::Cancelled);
}

#[tokio::test(flavor = "multi_thread")]
async fn turned_off_nothing_starts_and_what_runs_stops() {
    let w = web();
    let d = w.start(w.asks("http://web.test:PORT/slow")).await;
    w.until(&d.id, |d| d.done > 0).await;
    w.downloads.config.write().await.api.web_downloads = false;
    let d = w.until(&d.id, ended).await;
    assert_eq!((d.state(), &*d.error), (State::Failed, OFF));
    assert_eq!(w.names().len(), 0);
    let e = w.downloads.start(w.asks("http://web.test/"), None).await;
    assert_eq!(e.unwrap_err().code(), tonic::Code::FailedPrecondition);
}

#[tokio::test(flavor = "multi_thread")]
async fn three_run_at_once_and_a_hundred_wait() {
    let w = web();
    let mut ids = Vec::new();
    for _ in 0..AT_ONCE {
        let d = w.start(w.asks("http://web.test:PORT/slow")).await;
        w.until(&d.id, |d| d.state() == State::Running).await;
        ids.push(d.id);
    }
    for _ in 0..WAITING {
        w.start(w.asks("http://web.test:PORT/file.zip")).await;
    }
    let e = w.downloads.start(w.asks("http://web.test/"), None).await;
    assert_eq!(e.unwrap_err().code(), tonic::Code::ResourceExhausted);
    let running = |w: &Web| {
        let list = w.downloads.list();
        let of = |s| list.iter().filter(|e| e.download.state() == s).count();
        (of(State::Running), of(State::Waiting))
    };
    assert_eq!(running(&w), (AT_ONCE, WAITING));
    // Those waiting take the place of one that ends.
    w.downloads.cancel(&ids[0], &None).unwrap();
    let last = w.downloads.list().last().unwrap().download.id.clone();
    let d = w.until(&last, ended).await;
    assert_eq!(d.state(), State::Finished, "{}", d.error);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_sign_in_sees_and_cancels_its_own() {
    let w = web();
    let ann = Some("ann".to_string());
    let bob = Some("bob".to_string());
    let req = w.asks("http://web.test:PORT/slow");
    let d = w.downloads.start(req, ann.clone()).await.unwrap();
    assert_eq!(
        w.downloads.cancel(&d.id, &bob).unwrap_err().code(),
        tonic::Code::NotFound
    );
    let mut bobs = w.downloads.watch(bob, CancellationToken::new());
    let told = tokio::time::timeout(Duration::from_millis(700), bobs.next()).await;
    assert!(told.is_err(), "bob is told of ann's: {told:?}");
    let mut anns = w.downloads.watch(ann.clone(), CancellationToken::new());
    assert_eq!(anns.next().await.unwrap().unwrap().id, d.id);
    w.downloads.cancel(&d.id, &ann).unwrap();
    // The server's end is the stream's.
    let stop = CancellationToken::new();
    let mut all = w.downloads.watch(None, stop.clone());
    all.next().await.unwrap().unwrap();
    stop.cancel();
    let over = async { while all.next().await.is_some() {} };
    tokio::time::timeout(Duration::from_secs(5), over)
        .await
        .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_folder_must_be_there_and_unprotected() {
    let w = web();
    let mut req = w.asks("http://web.test:PORT/file.zip");
    req.folder = w.to().join("none").display().to_string();
    let e = w.downloads.start(req.clone(), None).await.unwrap_err();
    assert_eq!(e.code(), tonic::Code::NotFound);
    assert!(!w.to().join("none").exists());
    let extensions = w.dir.path().join("extensions");
    std::fs::create_dir_all(&extensions).unwrap();
    w.downloads.config.write().await.extensions_dir = Some(extensions.clone());
    req.folder = extensions.display().to_string();
    let e = w.downloads.start(req, None).await.unwrap_err();
    assert_eq!(e.code(), tonic::Code::PermissionDenied);
}

#[test]
fn what_a_killed_fsd_left_is_removed_and_nothing_else() {
    let dir = tempfile::tempdir().unwrap();
    let at = |n: &str| dir.path().join(n);
    std::fs::create_dir_all(records(dir.path())).unwrap();
    for n in [".a.zip.fsd-part-1-2", "letter.txt", ".b.fsd-part-1-3"] {
        std::fs::write(at(n), "x").unwrap();
    }
    let record = |id: &str, part: PathBuf| {
        std::fs::write(records(dir.path()).join(id), part.to_str().unwrap()).unwrap();
    };
    record("1", at(".a.zip.fsd-part-1-2"));
    record("2", at("letter.txt"));
    record("3", at("gone.fsd-part-1-1"));
    record("4", at("no disk/c.fsd-part-1-1"));
    clear_unfinished(dir.path());
    assert!(!at(".a.zip.fsd-part-1-2").exists());
    assert!(at("letter.txt").exists());
    assert!(at(".b.fsd-part-1-3").exists());
    let left: Vec<_> = std::fs::read_dir(records(dir.path()))
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(left, ["4"], "one on a disk that's away waits for it");
}
