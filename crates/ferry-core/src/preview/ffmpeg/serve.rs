//! A small web server on 127.0.0.1, for ffmpeg and the player: it sends ffmpeg a file on a phone
//! or server (`/in/…`, a part at a time as ffmpeg asks, as it does for a file on the computer),
//! and sends the player ffmpeg's MP4 as ffmpeg makes it (`/out/…?t=`). The app's own `ferry://`
//! can't do either: it answers with whole responses, and ffmpeg can't read it.
//!
//! A phone's file is read a piece at a time, each from a multiple of `PIECE`, and the last
//! `PIECES` read are kept: ffprobe, then ffmpeg for the first picture, then each seek-bar
//! picture open the file again and read its start and (an MP4's index at its end) its end
//! again, which would otherwise be read from the phone each time.
//!
//! Each file gets a token of 128 random bits, and only the last `KEEP` are known, so another
//! program on the computer can't ask for anything it wasn't given. Starting a new `/out/` for a
//! file stops the one before (the player seeks by starting again), and ffmpeg is stopped when the
//! player hangs up.

use std::io::Read;
use std::path::PathBuf;
use std::process::{Child, ChildStdout, Stdio};
use std::sync::{Arc, Mutex, OnceLock};

use tiny_http::{Header, Request, Response, Server as Http, StatusCode};

use super::Plan;
use crate::device::Device;

/// How many files are known at once.
const KEEP: usize = 8;
/// Bytes read from a device at a time for ffmpeg.
const PIECE: u64 = 1 << 20;
/// How many pieces read are kept, for all files.
const PIECES: usize = 12;

/// A piece of a file: its device, path and size (so a changed file isn't taken for it), and
/// the piece's number.
type PieceKey = (usize, String, u64, u64);

/// The pieces last read, the last used at the end.
fn pieces() -> &'static Mutex<Vec<(PieceKey, Arc<Vec<u8>>)>> {
    static PIECES_READ: OnceLock<Mutex<Vec<(PieceKey, Arc<Vec<u8>>)>>> = OnceLock::new();
    PIECES_READ.get_or_init(|| Mutex::new(Vec::new()))
}

/// How many pieces past the one read are fetched ahead, when the file is read on from piece to
/// piece (playing): the next is there when ffmpeg asks, not read while it waits.
const AHEAD: u64 = 2;

/// The pieces being read now, so a read of one waits for it instead of reading it again.
static READING: Mutex<Vec<PieceKey>> = Mutex::new(Vec::new());

fn reading() -> std::sync::MutexGuard<'static, Vec<PieceKey>> {
    READING.lock().unwrap_or_else(|e| e.into_inner())
}

/// The piece kept under `key`, made the last used.
fn kept_piece(key: &PieceKey) -> Option<Arc<Vec<u8>>> {
    let mut kept = pieces().lock().unwrap_or_else(|e| e.into_inner());
    let i = kept.iter().position(|(k, _)| k == key)?;
    let hit = kept.remove(i);
    let data = hit.1.clone();
    kept.push(hit);
    Some(data)
}

/// Reads the piece `key` names and keeps it.
fn fetch(dev: &Arc<Device>, key: &PieceKey) -> std::io::Result<Arc<Vec<u8>>> {
    let (path, n) = (&key.1, key.3);
    let got = dev
        .read_range(path, n * PIECE, PIECE)
        .map_err(|e| std::io::Error::other(e.to_string()));
    let data = got.map(Arc::new);
    if let Ok(data) = &data {
        let mut kept = pieces().lock().unwrap_or_else(|e| e.into_inner());
        if !kept.iter().any(|(k, _)| k == key) {
            kept.push((key.clone(), data.clone()));
            if kept.len() > PIECES {
                kept.remove(0);
            }
        }
    }
    data
}

/// The piece `n` of the file `path` (`size` bytes) on `dev`: kept from before, else read. When
/// the piece before it was read too, the next `AHEAD` are fetched in the background.
fn piece(dev: &Arc<Device>, path: &str, size: u64, n: u64) -> std::io::Result<Arc<Vec<u8>>> {
    let key_of = |n: u64| (Arc::as_ptr(dev) as usize, path.to_string(), size, n);
    let key = key_of(n);
    let on_from_before = n > 0 && {
        let kept = pieces().lock().unwrap_or_else(|e| e.into_inner());
        kept.iter().any(|(k, _)| *k == key_of(n - 1))
    };
    if on_from_before {
        for m in n + 1..=n + AHEAD {
            let next = key_of(m);
            if m * PIECE >= size || kept_has(&next) {
                continue;
            }
            {
                let mut r = reading();
                if r.contains(&next) {
                    continue;
                }
                r.push(next.clone());
            }
            let dev = dev.clone();
            let spawned = std::thread::Builder::new()
                .name("ffmpeg-ahead".into())
                .spawn({
                    let next = next.clone();
                    move || {
                        let _ = fetch(&dev, &next);
                        reading().retain(|k| *k != next);
                    }
                });
            if spawned.is_err() {
                reading().retain(|k| *k != next);
            }
        }
    }
    // Read without the lock held: another file's reads go on meanwhile. One being read ahead is
    // waited for (a few seconds at most) rather than read twice.
    let waited = std::time::Instant::now();
    loop {
        if let Some(data) = kept_piece(&key) {
            return Ok(data);
        }
        let busy = reading().contains(&key);
        if !busy || waited.elapsed() > std::time::Duration::from_secs(5) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    fetch(dev, &key)
}

fn kept_has(key: &PieceKey) -> bool {
    let kept = pieces().lock().unwrap_or_else(|e| e.into_inner());
    kept.iter().any(|(k, _)| k == key)
}

/// Where ffmpeg reads the file from.
pub enum Input {
    /// On the computer: ffmpeg opens it itself.
    File(PathBuf),
    /// On a phone or server, `size` bytes: through `/in/`.
    Device(Arc<Device>, String, u64),
    /// `len` bytes from `at` of a file on any device (one stored in a ZIP), through `/in/`.
    Part(Arc<Device>, String, u64, u64),
}

/// The ffmpeg sending a file now, stopped when another starts.
type Running = Arc<Mutex<Option<Child>>>;

struct Entry {
    token: String,
    input: Arc<Input>,
    plan: Option<Plan>,
    running: Running,
}

pub struct Server {
    port: u16,
    files: Mutex<Vec<Entry>>,
}

/// The server, started the first time it's needed.
pub fn server() -> Result<&'static Server, String> {
    static SERVER: OnceLock<Result<Server, String>> = OnceLock::new();
    SERVER
        .get_or_init(|| {
            let http = Http::http("127.0.0.1:0")
                .map_err(|e| format!("Can't start the player's server: {e}"))?;
            let port = http
                .server_addr()
                .to_ip()
                .map(|a| a.port())
                .ok_or("The player's server has no port.")?;
            std::thread::Builder::new()
                .name("ffmpeg-serve".into())
                .spawn(move || {
                    for req in http.incoming_requests() {
                        std::thread::spawn(move || handle(req));
                    }
                })
                .map_err(|e| format!("Can't start the player's server: {e}"))?;
            Ok(Server {
                port,
                files: Mutex::new(vec![]),
            })
        })
        .as_ref()
        .map_err(Clone::clone)
}

fn token() -> String {
    let mut b = [0u8; 16];
    // Without randomness (it doesn't happen), the time still makes it hard to guess.
    if getrandom::fill(&mut b).is_err() {
        let t = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        b = t.to_le_bytes();
    }
    b.iter().map(|x| format!("{x:02x}")).collect()
}

impl Server {
    fn base(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    fn files(&self) -> std::sync::MutexGuard<'_, Vec<Entry>> {
        self.files.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Makes `input` known, and gives its token and what ffmpeg is to read.
    pub fn add_input(&self, input: Input) -> (String, String) {
        let token = token();
        let what = match &input {
            Input::File(p) => p.to_string_lossy().into_owned(),
            Input::Device(..) | Input::Part(..) => format!("{}/in/{token}", self.base()),
        };
        let mut files = self.files();
        if files.len() >= KEEP {
            let gone = files.remove(0);
            stop(&gone.running);
        }
        files.push(Entry {
            token: token.clone(),
            input: Arc::new(input),
            plan: None,
            running: Arc::new(Mutex::new(None)),
        });
        (token, what)
    }

    /// Sets how the file with `token` is played, and gives the player's address for it.
    pub fn add_output(&self, token: &str, plan: Plan) -> String {
        if let Some(e) = self.files().iter_mut().find(|e| e.token == token) {
            e.plan = Some(plan);
        }
        format!("{}/out/{token}", self.base())
    }

    /// The phone's or server's file behind an address `add_input` gave, for a reader in this
    /// program (`libav`) to read without going through the server. None for a file on the
    /// computer, whose address is its path.
    #[cfg_attr(not(feature = "libav"), allow(dead_code))]
    pub(super) fn input_at(&self, url: &str) -> Option<Arc<Input>> {
        let token = url.strip_prefix(&format!("{}/in/", self.base()))?;
        self.files()
            .iter()
            .find(|e| e.token == token)
            .map(|e| e.input.clone())
    }

    fn get(&self, token: &str) -> Option<(Arc<Input>, Option<Plan>, Running)> {
        self.files()
            .iter()
            .find(|e| e.token == token)
            .map(|e| (e.input.clone(), e.plan.clone(), e.running.clone()))
    }
}

fn stop(running: &Mutex<Option<Child>>) {
    if let Some(mut c) = running.lock().unwrap_or_else(|e| e.into_inner()).take() {
        let _ = c.kill();
        let _ = c.wait();
    }
}

fn header(k: &str, v: &str) -> Header {
    Header::from_bytes(k.as_bytes(), v.as_bytes()).expect("a plain header")
}

fn plain(req: Request, code: u16, text: &str) {
    let r = Response::from_string(text)
        .with_status_code(StatusCode(code))
        .with_header(header("Content-Type", "text/plain; charset=utf-8"))
        .with_header(header("Access-Control-Allow-Origin", "*"));
    let _ = req.respond(r);
}

fn handle(req: Request) {
    let url = req.url().to_string();
    let (path, query) = url.split_once('?').unwrap_or((&url, ""));
    let Ok(server) = server() else { return };
    let (kind, token) = match path.strip_prefix("/in/") {
        Some(t) => ("in", t),
        None => match path.strip_prefix("/out/") {
            Some(t) => ("out", t),
            None => return plain(req, 404, "Not here."),
        },
    };
    let Some((input, plan, running)) = server.get(token) else {
        return plain(req, 404, "This file isn't open any more. Open it again.");
    };
    match kind {
        "in" => send_input(req, &input),
        _ => {
            let Some(plan) = plan else {
                return plain(req, 404, "Not ready yet.");
            };
            let at = query
                .split('&')
                .find_map(|kv| kv.strip_prefix("t="))
                .and_then(|t| t.parse::<f64>().ok())
                .filter(|t| t.is_finite() && *t >= 0.0)
                .unwrap_or(0.0);
            send_output(req, &input, &plan, at, &running, server);
        }
    }
}

/// `bytes=a-b` or `bytes=a-` of a file of `size` bytes, as (start, end inclusive).
fn range(h: &str, size: u64) -> Option<(u64, u64)> {
    let (a, b) = h.trim().strip_prefix("bytes=")?.split_once('-')?;
    let start: u64 = a.trim().parse().ok()?;
    let end = match b.trim() {
        "" => size.checked_sub(1)?,
        b => b.parse::<u64>().ok()?.min(size.checked_sub(1)?),
    };
    (start <= end).then_some((start, end))
}

/// A file on a device (`size` bytes), sent from `at` to `end`, a piece at a time.
struct DeviceReader {
    dev: Arc<Device>,
    path: String,
    size: u64,
    at: u64,
    end: u64,
}

impl Read for DeviceReader {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        if self.at >= self.end || out.is_empty() {
            return Ok(0);
        }
        let n = self.at / PIECE;
        let data = piece(&self.dev, &self.path, self.size, n)?;
        let from = (self.at - n * PIECE) as usize;
        if from >= data.len() {
            return Ok(0);
        }
        let len = out
            .len()
            .min(data.len() - from)
            .min((self.end - self.at) as usize);
        out[..len].copy_from_slice(&data[from..from + len]);
        self.at += len as u64;
        Ok(len)
    }
}

impl Input {
    /// How many bytes it has: a part's own length. None for a file on the computer.
    #[cfg_attr(not(feature = "libav"), allow(dead_code))]
    pub(super) fn len(&self) -> Option<u64> {
        match self {
            Input::File(_) => None,
            Input::Device(_, _, size) => Some(*size),
            Input::Part(_, _, _, len) => Some(*len),
        }
    }

    /// Up to `out.len()` of its bytes from `at`, through the pieces kept (as `/in/` reads them).
    #[cfg_attr(not(feature = "libav"), allow(dead_code))]
    pub(super) fn read_at(&self, at: u64, out: &mut [u8]) -> std::io::Result<usize> {
        let (dev, path, base, len, whole) = match self {
            Input::Device(dev, path, size) => (dev, path, 0, *size, *size),
            Input::Part(dev, path, from, len) => (dev, path, *from, *len, from + len),
            Input::File(_) => return Err(std::io::Error::other("a file on the computer")),
        };
        if at >= len {
            return Ok(0);
        }
        DeviceReader {
            dev: dev.clone(),
            path: path.clone(),
            size: whole,
            at: base + at,
            end: base + len,
        }
        .read(out)
    }
}

fn send_input(req: Request, input: &Input) {
    // Where the bytes served start in the file, and how many there are.
    // The file's own size too, for the pieces kept: a part's is only known to be past its end.
    let (dev, path, base, size, whole) = match input {
        Input::Device(dev, path, size) => (dev, path, 0, *size, *size),
        Input::Part(dev, path, at, len) => (dev, path, *at, *len, at + len),
        Input::File(_) => return plain(req, 404, "Not here."),
    };
    let asked = req
        .headers()
        .iter()
        .find(|h| h.field.equiv("Range"))
        .map(|h| h.value.as_str().to_string());
    let (start, end, code) = match asked.as_deref().map(|h| range(h, size)) {
        Some(Some((s, e))) => (s, e, 206),
        Some(None) => {
            let r = Response::empty(StatusCode(416))
                .with_header(header("Content-Range", &format!("bytes */{size}")));
            let _ = req.respond(r);
            return;
        }
        None => (0, size.saturating_sub(1), 200),
    };
    let len = if size == 0 { 0 } else { end - start + 1 };
    let body = DeviceReader {
        dev: dev.clone(),
        path: path.clone(),
        size: whole,
        at: base + start,
        end: base + start + len,
    };
    let mut r = Response::new(
        StatusCode(code),
        vec![
            header("Content-Type", "application/octet-stream"),
            header("Accept-Ranges", "bytes"),
        ],
        body,
        Some(len as usize),
        None,
    );
    if code == 206 {
        r.add_header(header(
            "Content-Range",
            &format!("bytes {start}-{end}/{size}"),
        ));
    }
    let _ = req.respond(r);
}

/// ffmpeg's output; ffmpeg is stopped when it's let go of (the player hung up, or a new start).
struct Output {
    out: ChildStdout,
    running: Running,
    pid: u32,
}

impl Read for Output {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.out.read(buf)
    }
}

impl Drop for Output {
    fn drop(&mut self) {
        let mut r = self.running.lock().unwrap_or_else(|e| e.into_inner());
        // Only this one's ffmpeg: a newer start has its own.
        if r.as_ref().is_some_and(|c| c.id() == self.pid) {
            if let Some(mut c) = r.take() {
                let _ = c.kill();
                let _ = c.wait();
            }
        }
    }
}

fn send_output(
    req: Request,
    input: &Input,
    plan: &Plan,
    at: f64,
    running: &Running,
    server: &Server,
) {
    let Some(tools) = super::tools() else {
        return plain(req, 500, super::NO_FFMPEG);
    };
    let what = match input {
        Input::File(p) => p.to_string_lossy().into_owned(),
        Input::Device(..) | Input::Part(..) => {
            let token = req.url().trim_start_matches("/out/");
            let token = token.split('?').next().unwrap_or_default();
            format!("{}/in/{token}", server.base())
        }
    };
    stop(running);
    let start = super::start_of(plan, &what, at);
    let spawned = crate::platform::command(&tools.ffmpeg)
        .args(super::args(plan, &what, at))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn();
    let mut child = match spawned {
        Ok(c) => c,
        Err(e) => return plain(req, 500, &format!("Couldn't run ffmpeg: {e}")),
    };
    let (Some(out), Some(mut err)) = (child.stdout.take(), child.stderr.take()) else {
        let _ = child.kill();
        return plain(req, 500, "Couldn't read ffmpeg's output.");
    };
    // What ffmpeg says goes to the app's log; read, so ffmpeg never waits on it.
    std::thread::spawn(move || {
        let mut s = String::new();
        let _ = err.read_to_string(&mut s);
        for line in s.lines().filter(|l| !l.trim().is_empty()).take(20) {
            eprintln!("ffmpeg: {line}");
        }
    });
    let pid = child.id();
    *running.lock().unwrap_or_else(|e| e.into_inner()) = Some(child);
    let body = Output {
        out,
        running: running.clone(),
        pid,
    };
    let r = Response::new(
        StatusCode(200),
        vec![
            header("Content-Type", "video/mp4"),
            header("Cache-Control", "no-store"),
            header("Access-Control-Allow-Origin", "*"),
            header("Access-Control-Expose-Headers", "X-Start"),
            header("X-Start", &format!("{start:.6}")),
        ],
        body,
        None,
        None,
    );
    let _ = req.respond(r);
}

#[cfg(test)]
mod tests {
    use super::range;

    #[test]
    fn ranges_as_ffmpeg_asks() {
        assert_eq!(range("bytes=0-", 100), Some((0, 99)));
        assert_eq!(range("bytes=10-19", 100), Some((10, 19)));
        assert_eq!(range("bytes=90-200", 100), Some((90, 99)));
        assert_eq!(range("bytes=100-", 100), None);
        assert_eq!(range("bytes=5-", 0), None);
        assert_eq!(range("items=0-", 100), None);
    }

    /// A part of a file is served as a file of its own: its length, its ranges counted from its
    /// start, and nothing past its end.
    #[test]
    fn a_part_is_served_as_a_file_of_its_own() {
        use std::io::Read;
        let dir = std::env::temp_dir().join(format!("ferry-serve-part-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("a.bin");
        let d: Vec<u8> = (0..10_000).map(|i| (i % 251) as u8).collect();
        std::fs::write(&f, &d).unwrap();
        let dev = std::sync::Arc::new(crate::Device::new(Box::new(crate::local::Local)));
        let p = crate::platform::app_path(&f);
        let (_, url) = super::server()
            .unwrap()
            .add_input(super::Input::Part(dev, p, 1000, 5000));
        let get = |range: Option<&str>| {
            let mut r = ureq::get(&url);
            if let Some(h) = range {
                r = r.header("Range", h);
            }
            let res = r.call().unwrap();
            let status = res.status().as_u16();
            let mut body = vec![];
            res.into_body()
                .into_reader()
                .read_to_end(&mut body)
                .unwrap();
            (status, body)
        };
        assert_eq!(get(None), (200, d[1000..6000].to_vec()));
        assert_eq!(get(Some("bytes=10-19")), (206, d[1010..1020].to_vec()));
        assert_eq!(get(Some("bytes=4990-")), (206, d[5990..6000].to_vec()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A file of several pieces is sent whole and in ranges across pieces, the second time from
    /// the pieces kept.
    /// Read on from piece to piece, the next ones are fetched ahead; a piece read alone isn't
    /// followed by any.
    #[test]
    fn pieces_read_in_order_are_fetched_ahead() {
        use crate::device::Device;
        use std::sync::Arc;
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("v.bin");
        let size = 5 * super::PIECE;
        std::fs::write(&f, vec![7u8; size as usize]).unwrap();
        let dev = Arc::new(Device::new(Box::new(crate::local::Local)));
        let path = crate::platform::app_path(&f);
        let key = |n| (Arc::as_ptr(&dev) as usize, path.clone(), size, n);
        super::piece(&dev, &path, size, 3).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(200));
        assert!(!super::kept_has(&key(4)), "a piece alone");
        super::piece(&dev, &path, size, 0).unwrap();
        super::piece(&dev, &path, size, 1).unwrap();
        let waited = std::time::Instant::now();
        while !super::kept_has(&key(2)) && waited.elapsed().as_secs() < 5 {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(super::kept_has(&key(2)));
        assert_eq!(
            super::piece(&dev, &path, size, 2).unwrap().len(),
            super::PIECE as usize
        );
    }

    #[test]
    fn pieces_are_sent_and_kept() {
        use std::io::Read;
        let dir = std::env::temp_dir().join(format!("ferry-serve-pieces-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("b.bin");
        let n = (super::PIECE * 2 + 1234) as usize;
        let d: Vec<u8> = (0..n).map(|i| (i % 253) as u8).collect();
        std::fs::write(&f, &d).unwrap();
        let dev = std::sync::Arc::new(crate::Device::new(Box::new(crate::local::Local)));
        let p = crate::platform::app_path(&f);
        let (_, url) = super::server()
            .unwrap()
            .add_input(super::Input::Device(dev, p, n as u64));
        let get = |range: &str| {
            let res = ureq::get(&url).header("Range", range).call().unwrap();
            let mut body = vec![];
            res.into_body()
                .into_reader()
                .read_to_end(&mut body)
                .unwrap();
            body
        };
        let p1 = super::PIECE as usize;
        for _ in 0..2 {
            assert!(get("bytes=0-") == d);
            assert!(get(&format!("bytes={}-{}", p1 - 10, p1 + 9)) == d[p1 - 10..p1 + 10]);
            assert!(get(&format!("bytes={}-", n - 5)) == d[n - 5..]);
        }
        // The file changed (its size with it): read again, not taken from what's kept.
        let d2: Vec<u8> = (0..n + 1).map(|i| (i % 7) as u8).collect();
        std::fs::write(&f, &d2).unwrap();
        let dev = std::sync::Arc::new(crate::Device::new(Box::new(crate::local::Local)));
        let p = crate::platform::app_path(&f);
        let (_, url) =
            super::server()
                .unwrap()
                .add_input(super::Input::Device(dev, p, (n + 1) as u64));
        let res = ureq::get(&url).call().unwrap();
        let mut body = vec![];
        res.into_body()
            .into_reader()
            .read_to_end(&mut body)
            .unwrap();
        assert!(body == d2);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
