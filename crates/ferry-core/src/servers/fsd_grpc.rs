//! fsd on another computer over its gRPC API (`api.grpc_port`, 7701 unless changed): its files
//! listed, read and changed, and its index searched, as on this computer. fsd's own rules apply:
//! a change needs its token or an administrator's sign-in, and never touches its config or
//! extensions. Every write still goes through `Device::write`, which keeps a backup first.
//!
//! With https in its address the connection is TLS, checked as https and FTPS are
//! (`servers::tls`): an unknown certificate is taken only when the user said to trust it, and is
//! then pinned. The calls run on a small runtime of the connection's own, as the rest of the app
//! calls a transport from plain threads.
//!
//! Paths are the app's, as `fsd_remote`'s are.

use super::fsd_remote::{
    Drive, FIND_MAX, Login, app_path_of, entry, is_drive, native, places_of, search_query, under,
};
use crate::device::{Result, Space, Transport, basename, dirname, err};
use crate::files::web;
use crate::*;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::{Context, Poll};
use std::time::Duration;
use tonic::{Code, Status};

mod pb {
    tonic::include_proto!("fs");
}
use pb::file_search_client::FileSearchClient;

/// The port fsd's gRPC API listens on unless its `api.grpc_port` says otherwise.
pub const DEFAULT_PORT: u16 = 7701;
/// How much of a file goes in one message: fsd sends its reads in pieces this size too.
const CHUNK: usize = 256 << 10;

/// The connection's stream: TCP, or TLS over it.
trait Io: tokio::io::AsyncRead + tokio::io::AsyncWrite + Send + Unpin {}
impl<T: tokio::io::AsyncRead + tokio::io::AsyncWrite + Send + Unpin> Io for T {}

/// "https://nas:7701" from what was typed ("nas", "nas:9000", "https://nas"): https or not, the
/// server and its port.
fn parse_server(server: &str) -> std::result::Result<(bool, String, u16), String> {
    let s = server.trim().trim_end_matches('/');
    let (tls, rest) = match s.split_once("://") {
        Some(("https", rest)) => (true, rest),
        Some(("http", rest)) => (false, rest),
        Some(_) => return Err("A Ferry server's address starts with http:// or https://.".into()),
        None => (false, s),
    };
    if rest.contains('/') {
        return Err("Ferry's gRPC API has no folder in its address: leave it out.".into());
    }
    let (host, port) = match rest.rsplit_once(':') {
        Some((h, p)) if !h.ends_with(':') && !h.is_empty() => match p.parse::<u16>() {
            Ok(p) if p > 0 => (h, p),
            _ => return Err("The port is a number from 1 to 65535.".into()),
        },
        _ => (rest, DEFAULT_PORT),
    };
    let host = host.trim_start_matches('[').trim_end_matches(']');
    if host.is_empty() {
        return Err("Type the address of a computer running Ferry.".into());
    }
    Ok((tls, host.to_string(), port))
}

pub struct FsdGrpc {
    /// "https://nas:7701", as it's named in messages.
    base: String,
    /// Dropped without waiting (`Drop`): a runtime can't be dropped inside another's task.
    rt: Option<tokio::runtime::Runtime>,
    client: FileSearchClient<tonic::transport::Channel>,
    /// The Authorization header, when there's a login.
    auth: Option<tonic::metadata::MetadataValue<tonic::metadata::Ascii>>,
    /// Basic: a user name and password, rather than a token.
    account: bool,
    /// Why the certificate was refused, when it was.
    why: Option<super::tls::Why>,
    /// The places shown under it in the sidebar: Windows' drives, then the folders fsd indexes.
    places: Mutex<Vec<(String, String)>>,
    /// Windows' drives, with their space.
    drives: Mutex<Vec<pb::Drive>>,
    /// Whether it runs on Windows: it has drives.
    windows: bool,
    /// It answered that it can't fetch files from another fsd (`FetchFile`): older.
    no_fetch: AtomicBool,
    /// It answered that it makes no thumbnails (`Thumbnail`): older.
    no_thumbnails: AtomicBool,
    /// It answered that it hashes no pictures (`PictureHashes`): older.
    no_hashes: AtomicBool,
    /// It said it downloads from web addresses for this sign-in.
    web: AtomicBool,
}

impl Drop for FsdGrpc {
    fn drop(&mut self) {
        if let Some(rt) = self.rt.take() {
            rt.shutdown_background();
        }
    }
}

impl FsdGrpc {
    /// Connects to the fsd at `server`: it must answer. `login` goes with every call.
    pub fn open(server: &str, login: &Login, trust: bool) -> std::result::Result<Self, String> {
        let (tls, host, port) = parse_server(server)?;
        let base = format!("{}://{host}:{port}", if tls { "https" } else { "http" });
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("ferry-grpc")
            .enable_all()
            .build()
            .map_err(|e| format!("Can't start the connection to Ferry at {base}: {e}"))?;
        let (cfg, why) = if tls {
            let (cfg, why) = super::tls::tls_config(trust, &host, port, super::tls::pin_file())?;
            let mut cfg = (*cfg).clone();
            // gRPC is HTTP/2, which a TLS server agrees to through ALPN.
            cfg.alpn_protocols = vec![b"h2".to_vec()];
            (Some(Arc::new(cfg)), Some(why))
        } else {
            (None, None)
        };
        let auth = match login.header() {
            None => None,
            Some(h) => Some(h.parse().map_err(|_| {
                "The token or password has characters that can't be sent. Type it again in \
                 Settings > Connections."
                    .to_string()
            })?),
        };
        // The address only names the server to tonic: the connector below makes the connection.
        let endpoint = tonic::transport::Endpoint::from_shared(format!("http://{host}:{port}"))
            .map_err(|e| format!("{base} isn't an address: {e}"))?
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(60))
            .tcp_nodelay(true);
        let connector = tower::service_fn(move |_: tonic::transport::Uri| {
            let (host, cfg) = (host.clone(), cfg.clone());
            async move {
                let tcp = tokio::net::TcpStream::connect((host.as_str(), port)).await?;
                tcp.set_nodelay(true)?;
                let io: Box<dyn Io> = match cfg {
                    None => Box::new(tcp),
                    Some(cfg) => {
                        let name = tokio_rustls::rustls::pki_types::ServerName::try_from(host)
                            .map_err(|e| {
                                std::io::Error::new(std::io::ErrorKind::InvalidInput, e)
                            })?;
                        let tls = tokio_rustls::TlsConnector::from(cfg);
                        Box::new(tls.connect(name, tcp).await?)
                    }
                };
                Ok::<_, std::io::Error>(hyper_util::rt::TokioIo::new(io))
            }
        });
        let channel = match rt.block_on(endpoint.connect_with_connector(connector)) {
            Ok(c) => c,
            Err(e) => {
                rt.shutdown_background();
                return Err(unreachable(&base, why.as_ref(), &format!("{e:?}")));
            }
        };
        let mut fsd = FsdGrpc {
            base,
            client: FileSearchClient::new(channel),
            rt: Some(rt),
            auth,
            account: matches!(login, Login::Account(..)),
            why,
            places: Mutex::new(vec![]),
            drives: Mutex::new(vec![]),
            windows: false,
            no_fetch: AtomicBool::new(false),
            no_thumbnails: AtomicBool::new(false),
            no_hashes: AtomicBool::new(false),
            web: AtomicBool::new(false),
        };
        let places = fsd.find_places()?;
        fsd.windows = places.iter().any(|(_, p)| is_drive(p));
        *fsd.places.lock().unwrap_or_else(|e| e.into_inner()) = places;
        fsd.find_web();
        Ok(fsd)
    }

    /// Asks whether it downloads from web addresses. An older one's answer doesn't have it.
    fn find_web(&self) {
        let stats = self.run(self.client().get_stats(self.req(pb::StatsRequest {})));
        if let Ok(s) = stats {
            self.web
                .store(s.into_inner().web_downloads, Ordering::Relaxed);
        }
    }

    pub fn base(&self) -> &str {
        &self.base
    }

    /// Runs `f` on the connection's runtime and waits for it. From inside another runtime, as a
    /// test's, it waits on a thread of its own, as `block_on` can't be called there.
    fn run<F>(&self, f: F) -> F::Output
    where
        F: Future + Send,
        F::Output: Send,
    {
        let Some(rt) = &self.rt else {
            unreachable!("the runtime is only taken when it's dropped")
        };
        if tokio::runtime::Handle::try_current().is_ok() {
            std::thread::scope(|s| {
                s.spawn(|| rt.block_on(f))
                    .join()
                    .unwrap_or_else(|p| std::panic::resume_unwind(p))
            })
        } else {
            rt.block_on(f)
        }
    }

    /// `message`, with the login.
    fn req<T>(&self, message: T) -> tonic::Request<T> {
        let mut r = tonic::Request::new(message);
        if let Some(a) = &self.auth {
            r.metadata_mut().insert("authorization", a.clone());
        }
        r
    }

    fn client(&self) -> FileSearchClient<tonic::transport::Channel> {
        self.client.clone()
    }

    /// What went wrong, in words that say what to do. `path` is the file it was about.
    fn failed(&self, s: Status, path: &str) -> DevError {
        let base = &self.base;
        let why = s.message().trim_end_matches('.');
        let with_why = |what: String| match why {
            "" => what,
            why => format!("{what} It says: {why}."),
        };
        DevError::Msg(match s.code() {
            Code::Unauthenticated => with_why(match (&self.auth, self.account) {
                (Some(_), true) => format!(
                    "Ferry at {base} didn't take the user name and password. Check them in \
                     Settings > Connections, and that its api.os_login is on."
                ),
                (Some(_), false) => format!(
                    "Ferry at {base} didn't take the token. Check it in Settings > Connections: \
                     a new token made there replaces the old one."
                ),
                (None, _) => format!(
                    "Ferry at {base} wants you to sign in. Choose how in Settings > Connections."
                ),
            }),
            Code::PermissionDenied => with_why(format!("Ferry at {base} doesn't allow that.")),
            Code::NotFound => format!("{path} isn't there any more."),
            Code::AlreadyExists => format!("{path} is there already."),
            Code::Unimplemented => format!(
                "Ferry at {base} can't do that: it's older, or built without it. Update it."
            ),
            Code::InvalidArgument | Code::FailedPrecondition => {
                with_why(format!("Ferry at {base} refused it."))
            }
            // The connection itself failed, as a plain one to a TLS server does on its first call:
            // Unavailable, or Cancelled when the server hangs up mid-call (Ferry cancels none of
            // its calls; a stopped read ends in its own callback).
            Code::Unavailable | Code::Cancelled => {
                unreachable(base, self.why.as_ref(), &format!("{s:?}"))
            }
            Code::Unknown if s.message().contains("transport error") => {
                unreachable(base, self.why.as_ref(), &format!("{s:?}"))
            }
            Code::DeadlineExceeded => format!("Ferry at {base} took too long to answer."),
            _ => with_why(format!("Ferry at {base} couldn't do it.")),
        })
    }

    fn find_places(&self) -> std::result::Result<Vec<(String, String)>, String> {
        let msg = |e: DevError| e.to_string();
        let drives = self
            .run(
                self.client()
                    .list_drives(self.req(pb::ListDrivesRequest {})),
            )
            .map_err(|s| msg(self.failed(s, "/")))?
            .into_inner()
            .drives;
        let roots = self
            .run(
                self.client()
                    .list_watch_paths(self.req(pb::ListWatchPathsRequest {})),
            )
            .map_err(|s| msg(self.failed(s, "/")))?
            .into_inner()
            .watch_paths;
        let letters = drives
            .iter()
            .map(|d| Drive {
                letter: d.letter.clone(),
            })
            .collect();
        *self.drives.lock().unwrap_or_else(|e| e.into_inner()) = drives;
        Ok(places_of(letters, &roots))
    }

    fn places(&self) -> Vec<(String, String)> {
        self.places
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    fn path(path: &str) -> pb::PathRequest {
        pb::PathRequest { path: native(path) }
    }

    fn info_entry(i: pb::FileInfo) -> Entry {
        let path = app_path_of(&i.path);
        entry(i.name, path, i.is_dir, i.size, i.mtime_secs)
    }

    /// `ReadFile` from `offset`, `length` bytes (0: to the end), each piece given to `each`;
    /// false from it stops.
    fn read_pieces(
        &self,
        path: &str,
        offset: u64,
        length: u64,
        each: &mut dyn FnMut(Vec<u8>) -> Result<bool>,
    ) -> Result<()> {
        let req = self.req(pb::ReadFileRequest {
            path: native(path),
            offset,
            length,
        });
        let mut stream = self
            .run(self.client().read_file(req))
            .map_err(|s| self.failed(s, path))?
            .into_inner();
        while let Some(chunk) = self
            .run(stream.message())
            .map_err(|s| self.failed(s, path))?
        {
            if !each(chunk.data)? {
                break;
            }
        }
        Ok(())
    }

    /// Sends a file, its pieces from `pieces`, and gives its version.
    fn write(&self, path: &str, replace: bool, pieces: Pieces) -> Result<String> {
        let first = pb::WriteChunk {
            path: native(path),
            replace,
            data: vec![],
        };
        let req = self.req(Sent {
            first: Some(first),
            pieces,
        });
        let info = self
            .run(self.client().write_file(req))
            .map_err(|s| self.failed(s, path))?
            .into_inner();
        Ok(format!("{}:{}", info.size, info.mtime_secs))
    }

    fn move_path(&self, from: &str, to: &str) -> Result<()> {
        let req = self.req(pb::MoveRequest {
            from: native(from),
            to: native(to),
            replace: false,
        });
        self.run(self.client().move_path(req))
            .map_err(|s| self.failed(s, from))?;
        Ok(())
    }

    fn delete_path(&self, path: &str, trash: bool) -> Result<()> {
        let req = self.req(pb::DeleteRequest {
            path: native(path),
            trash,
        });
        self.run(self.client().delete_path(req))
            .map_err(|s| self.failed(s, path))?;
        Ok(())
    }
}

fn web_download(d: pb::Download) -> web::Download {
    use pb::download::State;
    let state = match d.state() {
        State::Waiting => web::State::Waiting,
        State::Running => web::State::Running,
        State::Finished => web::State::Finished,
        State::Failed => web::State::Failed(d.error.clone()),
        State::Cancelled => web::State::Cancelled,
    };
    web::Download {
        path: app_path_of(&d.path),
        id: d.id,
        host: d.host,
        done: d.done,
        total: d.total,
        state,
    }
}

/// When `base` can't be reached: its certificate refused (`why`), or no answer. `detail` is the
/// error, for telling a server that doesn't speak TLS.
fn unreachable(base: &str, why: Option<&super::tls::Why>, detail: &str) -> String {
    let refused = why.and_then(|w| w.lock().unwrap_or_else(|e| e.into_inner()).clone());
    if let Some(why) = refused {
        return format!("Can't make a secure connection to {base}: {why}");
    }
    let low = detail.to_lowercase();
    if low.contains("corrupt message") || low.contains("invalidcontenttype") {
        return format!(
            "Can't make a secure connection to {base}: it doesn't speak TLS on that port. Check \
             the port, or use http:// in its address."
        );
    }
    format!(
        "Can't reach Ferry at {base}. Its gRPC API is on when api.grpc_enabled is, and answers \
         other computers only when api.grpc_bind lets it. If it uses TLS, its address starts \
         with https://."
    )
}

/// Where a write's pieces come from.
enum Pieces {
    /// Already in memory.
    Held(std::vec::IntoIter<Vec<u8>>),
    /// Read from a file on this computer by a thread of their own.
    Read(tokio::sync::mpsc::Receiver<std::io::Result<Vec<u8>>>),
}

/// `WriteFile`'s messages: the one naming the file, then its pieces.
struct Sent {
    first: Option<pb::WriteChunk>,
    pieces: Pieces,
}

impl futures_core::Stream for Sent {
    type Item = pb::WriteChunk;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<pb::WriteChunk>> {
        let data = |data| pb::WriteChunk {
            data,
            ..Default::default()
        };
        if let Some(first) = self.first.take() {
            return Poll::Ready(Some(first));
        }
        match &mut self.pieces {
            Pieces::Held(it) => Poll::Ready(it.next().map(data)),
            // A file that can't be read ends the stream early, which fsd takes as the whole file:
            // the reader's error is what the write gives (`replace_from`).
            Pieces::Read(rx) => match rx.poll_recv(cx) {
                Poll::Ready(Some(Ok(d))) => Poll::Ready(Some(data(d))),
                Poll::Ready(Some(Err(_)) | None) => Poll::Ready(None),
                Poll::Pending => Poll::Pending,
            },
        }
    }
}

impl Transport for FsdGrpc {
    fn kind(&self) -> &'static str {
        "fsd"
    }

    fn label(&self) -> String {
        self.base
            .trim_start_matches("http://")
            .trim_start_matches("https://")
            .trim_end_matches(&format!(":{DEFAULT_PORT}"))
            .to_string()
    }

    fn default_dir(&self) -> String {
        self.places()
            .into_iter()
            .find(|(_, p)| !is_drive(p))
            .or_else(|| self.places().into_iter().next())
            .map(|(_, p)| p)
            .unwrap_or_else(|| "/".into())
    }

    fn quick_dirs(&self) -> Vec<(String, String)> {
        self.places()
    }

    fn listdir(&self, path: &str) -> Result<Vec<Entry>> {
        if path == "/" && self.windows {
            return Ok(self
                .places()
                .into_iter()
                .filter(|(_, p)| is_drive(p))
                .map(|(name, path)| entry(name, path, true, 0, 0))
                .collect());
        }
        let listed = self
            .run(self.client().list_dir(self.req(Self::path(path))))
            .map_err(|s| self.failed(s, path))?
            .into_inner()
            .entries;
        let dir = path.trim_end_matches('/');
        Ok(listed
            .into_iter()
            .map(|i| {
                let p = format!("{dir}/{}", i.name);
                entry(i.name, p, i.is_dir, i.size, i.mtime_secs)
            })
            .collect())
    }

    fn stat(&self, path: &str) -> Result<Option<Entry>> {
        if path == "/" || is_drive(path) {
            let name = basename(path).to_string();
            return Ok(Some(entry(name, path.to_string(), true, 0, 0)));
        }
        match self.run(self.client().stat(self.req(Self::path(path)))) {
            Ok(r) => {
                let mut e = Self::info_entry(r.into_inner());
                // Named as asked, as other transports do.
                e.path = path.to_string();
                Ok(Some(e))
            }
            Err(s) if s.code() == Code::NotFound => Ok(None),
            Err(s) => Err(self.failed(s, path)),
        }
    }

    fn read(&self, path: &str) -> Result<(Vec<u8>, String)> {
        // The version first, so a change while it's read shows as a different one next time.
        let version = self.version(path)?;
        let mut data = vec![];
        self.read_pieces(path, 0, 0, &mut |piece| {
            data.extend_from_slice(&piece);
            Ok(true)
        })?;
        let version = version.unwrap_or_else(|| format!("{}:0", data.len()));
        Ok((data, version))
    }

    fn thumbnail(&self, path: &str, side: u32) -> Option<crate::device::SmallPicture> {
        if self.no_thumbnails.load(Ordering::Relaxed) {
            return None;
        }
        let req = self.req(pb::ThumbnailRequest {
            path: native(path),
            size: side,
        });
        match self.run(self.client().thumbnail(req)) {
            Ok(r) => {
                let t = r.into_inner();
                Some(crate::device::SmallPicture {
                    png: t.mime == "image/png",
                    bytes: t.data,
                    width: t.width,
                    height: t.height,
                })
            }
            Err(s) => {
                if s.code() == Code::Unimplemented {
                    self.no_thumbnails.store(true, Ordering::Relaxed);
                }
                // Not a picture fsd decodes, or not readable: the file is read instead, which
                // says why if that fails too.
                None
            }
        }
    }

    fn picture_hashes(
        &self,
        paths: &[String],
        model: Option<fs_protocol::pictures::Model>,
        got: &mut dyn FnMut(crate::device::PictureHash) -> bool,
    ) -> bool {
        use fs_protocol::pictures::{HOW, Hashed};
        if self.no_hashes.load(Ordering::Relaxed) {
            return false;
        }
        // Answers name the path as fsd was sent it.
        let ours: std::collections::HashMap<String, &String> =
            paths.iter().map(|p| (native(p), p)).collect();
        let req = self.req(pb::PictureHashesRequest {
            paths: ours.keys().cloned().collect(),
            model: model.map_or("", |m| m.key()).to_string(),
        });
        let mut stream = match self.run(self.client().picture_hashes(req)) {
            Ok(r) => r.into_inner(),
            Err(s) => {
                if s.code() == Code::Unimplemented {
                    self.no_hashes.store(true, Ordering::Relaxed);
                }
                return false;
            }
        };
        // A stream that breaks off leaves the rest unanswered: they're read instead.
        while let Ok(Some(h)) = self.run(stream.message()) {
            let Some(path) = ours.get(&h.path) else {
                continue;
            };
            let hashed = (h.error.is_empty() && h.how == HOW)
                .then(|| <[u64; 4]>::try_from(h.detail.as_slice()).ok())
                .flatten()
                .map(|detail| Hashed {
                    phash: h.phash,
                    detail,
                    width: h.width,
                    height: h.height,
                });
            // Without one (`vector_error`: no model there), the picture is read and its vector
            // made here.
            let vector = model
                .filter(|m| h.vector_how == m.how() && h.vector.len() == 2 * m.dim())
                .map(|_| h.vector);
            let answer = crate::device::PictureHash {
                path: (*path).clone(),
                size: h.size,
                mtime: h.mtime_secs,
                hashed,
                vector,
            };
            if !got(answer) {
                break;
            }
        }
        true
    }

    fn read_range(&self, path: &str, start: u64, len: u64) -> Result<Vec<u8>> {
        if len == 0 {
            return Ok(vec![]);
        }
        let mut data = Vec::with_capacity(len.min(CHUNK as u64 * 4) as usize);
        self.read_pieces(path, start, len, &mut |piece| {
            data.extend_from_slice(&piece);
            Ok((data.len() as u64) < len)
        })?;
        data.truncate(len as usize);
        Ok(data)
    }

    fn version(&self, path: &str) -> Result<Option<String>> {
        Ok(self
            .stat(path)?
            .filter(|e| !e.dir)
            .map(|e| format!("{}:{}", e.size, e.mtime)))
    }

    fn read_into(
        &self,
        path: &str,
        out: &mut dyn std::io::Write,
        read: &mut dyn FnMut(u64),
        stop: &AtomicBool,
    ) -> Result<String> {
        let Some(version) = self.version(path)? else {
            return err(format!("No such file: {path}"));
        };
        self.read_pieces(path, 0, 0, &mut |piece| {
            if stop.load(Ordering::Relaxed) {
                return err("Cancelled.");
            }
            out.write_all(&piece).map_err(crate::device::wrote)?;
            read(piece.len() as u64);
            Ok(true)
        })?;
        Ok(version)
    }

    fn replace(&self, path: &str, data: &[u8], exists: bool) -> Result<String> {
        let pieces: Vec<Vec<u8>> = data.chunks(CHUNK).map(<[u8]>::to_vec).collect();
        self.write(path, exists, Pieces::Held(pieces.into_iter()))
    }

    /// Sent a piece at a time, so a big file isn't held in memory.
    fn replace_from(&self, path: &str, from: &std::path::Path, exists: bool) -> Result<String> {
        use std::io::Read;
        let mut file = std::fs::File::open(from)
            .map_err(|e| DevError::Msg(format!("Can't read {}: {e}", from.display())))?;
        let (tx, rx) = tokio::sync::mpsc::channel(4);
        let reader = std::thread::spawn(move || -> std::io::Result<()> {
            loop {
                let mut buf = vec![0u8; CHUNK];
                let n = file.read(&mut buf)?;
                if n == 0 {
                    return Ok(());
                }
                buf.truncate(n);
                if tx.blocking_send(Ok(buf)).is_err() {
                    // The write ended: its error says why.
                    return Ok(());
                }
            }
        });
        let written = self.write(path, exists, Pieces::Read(rx));
        match reader.join() {
            Ok(Ok(())) => written,
            // fsd took what came before as the whole file: it's taken away again.
            Ok(Err(e)) => {
                if written.is_ok() {
                    let _ = self.delete_path(path, false);
                }
                err(format!("Can't read {}: {e}", from.display()))
            }
            Err(_) => err(format!("Can't read {}.", from.display())),
        }
    }

    /// Read here and sent from another thread, which `write` waits on.
    fn replace_reader(
        &self,
        path: &str,
        from: &mut dyn std::io::Read,
        size: u64,
        exists: bool,
    ) -> Result<String> {
        let (tx, rx) = tokio::sync::mpsc::channel(4);
        let (written, read) = std::thread::scope(|sc| {
            let writer = sc.spawn(|| self.write(path, exists, Pieces::Read(rx)));
            let mut at = 0u64;
            let read = loop {
                let mut buf = vec![0u8; CHUNK];
                let n = match from.read(&mut buf) {
                    Ok(n) => n,
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(e) => break Err(e.to_string()),
                };
                if n == 0 {
                    break if at == size {
                        Ok(())
                    } else {
                        Err(format!("Got {at} bytes of {size}."))
                    };
                }
                at += n as u64;
                buf.truncate(n);
                if tx.blocking_send(Ok(buf)).is_err() {
                    // The write ended: its error says why.
                    break Ok(());
                }
            };
            drop(tx);
            let written = writer
                .join()
                .unwrap_or_else(|_| err(format!("Couldn't write {path}.")));
            (written, read)
        });
        match read {
            Ok(()) => written,
            // fsd took what came before as the whole file: it's taken away again.
            Err(e) => {
                if written.is_ok() {
                    let _ = self.delete_path(path, false);
                }
                err(e)
            }
        }
    }

    fn streams(&self) -> bool {
        true
    }

    fn reach(&self) -> Option<crate::device::Reach> {
        // An account's password isn't handed to another server, only a token made for fsd.
        if self.account {
            return None;
        }
        let tls = self.base.starts_with("https://");
        let certificate = if tls {
            Some(super::tls::seen(self.base.split_once("://")?.1)?)
        } else {
            None
        };
        Some(crate::device::Reach::Fsd {
            server: self.base.clone(),
            authorization: match &self.auth {
                Some(a) => Some(a.to_str().ok()?.to_string()),
                None => None,
            },
            certificate,
        })
    }

    fn fetches(&self, from: &crate::device::Reach) -> bool {
        matches!(from, crate::device::Reach::Fsd { server, .. } if *server != self.base)
            && !self.no_fetch.load(Ordering::Relaxed)
    }

    fn fetch(
        &self,
        path: &str,
        from: &crate::device::Reach,
        from_path: &str,
        size: u64,
        exists: bool,
    ) -> Result<Option<String>> {
        let crate::device::Reach::Fsd {
            server,
            authorization,
            certificate,
        } = from
        else {
            return Ok(None);
        };
        if !self.fetches(from) {
            return Ok(None);
        }
        let req = self.req(pb::FetchRequest {
            from_server: server.clone(),
            from_authorization: authorization.clone().unwrap_or_default(),
            from_certificate: certificate.clone().unwrap_or_default(),
            from_path: native(from_path),
            path: native(path),
            replace: exists,
            size,
        });
        match self.run(self.client().fetch_file(req)) {
            Ok(info) => {
                let info = info.into_inner();
                Ok(Some(format!("{}:{}", info.size, info.mtime_secs)))
            }
            Err(s) if s.code() == Code::Unimplemented => {
                self.no_fetch.store(true, Ordering::Relaxed);
                Ok(None)
            }
            Err(s) => Err(self.failed(s, path)),
        }
    }

    fn delete(&self, path: &str, _is_dir: bool) -> Result<()> {
        self.delete_path(path, false)
    }

    fn to_trash(&self, path: &str) -> Result<bool> {
        self.delete_path(path, true).map(|()| true)
    }

    fn make_dir(&self, path: &str) -> Result<()> {
        self.run(self.client().make_dir(self.req(Self::path(path))))
            .map_err(|s| self.failed(s, path))?;
        Ok(())
    }

    fn move_to(&self, from: &str, to: &str) -> Result<bool> {
        self.move_path(from, to).map(|()| true)
    }

    fn rename(&self, path: &str, new_name: &str) -> Result<()> {
        let to = match dirname(path).as_str() {
            "/" => format!("/{new_name}"),
            dir => format!("{dir}/{new_name}"),
        };
        self.move_path(path, &to)
    }

    /// Its disks. An fsd from before `ListVolumes` gives Windows' drives only.
    fn space(&self) -> Vec<Space> {
        let volumes = match self.run(
            self.client()
                .list_volumes(self.req(pb::ListVolumesRequest {})),
        ) {
            Ok(v) => v.into_inner().volumes,
            Err(s) if s.code() == Code::Unimplemented => {
                return self
                    .drives
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .iter()
                    .filter(|d| d.total_bytes > 0)
                    .map(|d| {
                        let letter = d.letter.trim_end_matches(['\\', '/']).to_string();
                        Space {
                            name: match d.label.as_str() {
                                "" => letter.clone(),
                                l => format!("{l} ({letter})"),
                            },
                            free: d.free_bytes,
                            total: d.total_bytes,
                            path: format!("/{letter}"),
                        }
                    })
                    .collect();
            }
            Err(_) => return vec![],
        };
        volumes
            .into_iter()
            .filter(|v| v.total_bytes > 0)
            .map(|v| Space {
                name: v.name,
                free: v.free_bytes,
                total: v.total_bytes,
                path: app_path_of(&v.path),
            })
            .collect()
    }

    fn refresh(&self) {
        if let Ok(p) = self.find_places() {
            *self.places.lock().unwrap_or_else(|e| e.into_inner()) = p;
        }
        self.find_web();
    }

    fn web_downloads(&self) -> bool {
        self.web.load(Ordering::Relaxed)
    }

    fn download_from_web(&self, ask: &web::Ask) -> Result<web::Download> {
        let req = self.req(pb::DownloadRequest {
            url: ask.url.clone(),
            folder: native(&ask.folder),
            name: ask.name.clone(),
            sha256: ask.sha256.clone(),
        });
        self.run(self.client().start_download(req))
            .map(|d| web_download(d.into_inner()))
            .map_err(|s| self.failed(s, &ask.folder))
    }

    fn watch_web_downloads(
        &self,
        got: &mut dyn FnMut(Option<web::Download>) -> bool,
    ) -> Result<()> {
        let what = "The list of downloads";
        let req = self.req(pb::WatchDownloadsRequest {});
        let mut stream = self
            .run(self.client().watch_downloads(req))
            .map_err(|s| self.failed(s, what))?
            .into_inner();
        loop {
            let next = self.run(async { tokio::time::timeout(web::QUIET, stream.message()).await });
            let d = match next {
                Err(_) => None,
                Ok(Ok(Some(d))) => Some(web_download(d)),
                // Ended by the server, which is stopping.
                Ok(Ok(None)) => return err(unreachable(&self.base, None, "")),
                Ok(Err(s)) => return Err(self.failed(s, what)),
            };
            if !got(d) {
                return Ok(());
            }
        }
    }

    fn cancel_web_download(&self, id: &str) -> Result<()> {
        let req = self.req(pb::DownloadId { id: id.into() });
        match self.run(self.client().cancel_download(req)) {
            Ok(_) => Ok(()),
            // Gone already.
            Err(s) if s.code() == Code::NotFound => Ok(()),
            Err(s) => Err(self.failed(s, "The download")),
        }
    }

    fn search(
        &self,
        dir: &str,
        text: &str,
        regex: bool,
        case: bool,
        typed: bool,
        max: usize,
    ) -> Option<Result<(Vec<Entry>, bool)>> {
        let max = max.min(FIND_MAX);
        let query = search_query(dir, text, regex, case, typed, self.windows);
        let req = self.req(pb::SearchRequest {
            query,
            limit: max as i32,
            offset: 0,
        });
        let found = match self.run(self.client().search(req)) {
            Ok(r) => r.into_inner().results,
            Err(s) => return Some(Err(self.failed(s, dir))),
        };
        let all = found.len() < max;
        let under = under(dir);
        Some(Ok((
            found
                .into_iter()
                .filter(|h| h.archive_path.is_empty())
                .map(|h| {
                    let path = app_path_of(&h.path);
                    entry(h.name, path, h.is_dir, h.size_bytes.max(0) as u64, h.mtime)
                })
                .filter(|e| e.path.starts_with(&under))
                .collect(),
            all,
        )))
    }
}

/// Connects the fsd at `server` over gRPC as a drive, with the password of `user` there, or its
/// token, kept as `secret`. Slow: it asks the server.
pub fn connect(
    st: &crate::state::AppState,
    server: &str,
    user: Option<String>,
    secret: Option<String>,
    trust: bool,
) -> std::result::Result<crate::devices::connect::Info, String> {
    let login = super::fsd_remote::login(user, secret)?;
    let fsd = FsdGrpc::open(server, &login, trust)?;
    let (usb, taken) = (
        format!("fsd-grpc:{}", fsd.base()),
        format!("Ferry at {} is already added.", fsd.base()),
    );
    crate::servers::add_new(st, Device::new(Box::new(fsd)), usb, taken)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses() {
        let p = parse_server;
        assert_eq!(p("pc").unwrap(), (false, "pc".into(), 7701));
        assert_eq!(p(" pc:9000/ ").unwrap(), (false, "pc".into(), 9000));
        assert_eq!(p("https://nas").unwrap(), (true, "nas".into(), 7701));
        assert_eq!(p("http://[::1]:7701").unwrap(), (false, "::1".into(), 7701));
        assert!(p("").is_err());
        assert!(p("nas/fsd").is_err());
        assert!(p("ftp://pc").is_err());
        assert!(p("pc:0").is_err());
    }

    /// Nothing listening: the message says where to look, quickly.
    #[test]
    fn a_server_not_there_says_so() {
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let e = FsdGrpc::open(&format!("127.0.0.1:{port}"), &Login::None, false)
            .err()
            .unwrap();
        assert!(
            e.starts_with("Can't reach Ferry at http://127.0.0.1:"),
            "{e}"
        );
    }

    /// Against a scratch fsd's gRPC API: FERRY_FSD_GRPC is its address ("https://…" for TLS,
    /// trusted on first use), FERRY_FSD_TOKEN its token, FERRY_FSD_DIR a scratch folder it may
    /// change. Everything made in that folder is removed again.
    #[test]
    #[ignore]
    fn reads_and_changes_a_live_fsd() {
        let at = std::env::var("FERRY_FSD_GRPC").unwrap();
        let token = std::env::var("FERRY_FSD_TOKEN").unwrap_or_default();
        let dir = std::env::var("FERRY_FSD_DIR").unwrap();
        let refused = FsdGrpc::open(&at, &Login::Token("wrong".into()), true)
            .err()
            .unwrap();
        assert!(refused.contains("didn't take the token"), "{refused}");
        if let Some(plain) = at.strip_prefix("https://") {
            let e = FsdGrpc::open(plain, &Login::Token(token.clone()), true)
                .err()
                .unwrap();
            assert!(e.starts_with("Can't"), "{e}");
            eprintln!("plain client to a TLS server: {e}");
        }
        let fsd = FsdGrpc::open(&at, &Login::Token(token), true).unwrap();
        assert!(
            fsd.quick_dirs().iter().any(|(_, p)| *p == dir),
            "{:?}",
            fsd.quick_dirs()
        );
        let file = format!("{dir}/ferry-grpc-test.txt");
        let v = fsd.replace(&file, b"hello over grpc", false).unwrap();
        assert!(v.starts_with("15:"), "{v}");
        assert!(fsd.replace(&file, b"again", false).is_err());
        assert_eq!(fsd.read(&file).unwrap().0, b"hello over grpc");
        assert_eq!(fsd.read_range(&file, 6, 4).unwrap(), b"over");
        assert!(fsd.listdir(&dir).unwrap().iter().any(|e| e.path == file));
        fsd.rename(&file, "moved.txt").unwrap();
        let moved = format!("{dir}/moved.txt");
        assert!(fsd.stat(&file).unwrap().is_none());
        assert_eq!(fsd.stat(&moved).unwrap().unwrap().size, 15);
        fsd.make_dir(&format!("{dir}/sub")).unwrap();
        // A file of several pieces, sent and read back a piece at a time.
        let scratch = std::env::temp_dir().join(format!("ferry-grpc-big-{}", std::process::id()));
        let big: Vec<u8> = (0..CHUNK * 3 + 5).map(|i| (i % 251) as u8).collect();
        std::fs::write(&scratch, &big).unwrap();
        let far = format!("{dir}/sub/big.bin");
        fsd.replace_from(&far, &scratch, false).unwrap();
        let mut got = 0u64;
        let back = scratch.with_extension("back");
        let stop = AtomicBool::new(false);
        fsd.read_to(&far, &back, &mut |n| got += n, &stop).unwrap();
        assert_eq!(got, big.len() as u64);
        assert!(std::fs::read(&back).unwrap() == big, "read back differs");
        let _ = std::fs::remove_file(&scratch);
        let _ = std::fs::remove_file(&back);
        // Moved in one step, into a folder.
        assert!(
            fsd.move_to(&moved, &format!("{dir}/sub/moved.txt"))
                .unwrap()
        );
        fsd.move_to(&format!("{dir}/sub/moved.txt"), &moved)
            .unwrap();
        // Found by fsd's index once it has seen the file, under the folder searched only.
        let mut found = vec![];
        for _ in 0..50 {
            found = fsd
                .search(&dir, "big.bin", false, false, false, 10)
                .unwrap()
                .unwrap()
                .0;
            if !found.is_empty() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        assert!(
            found
                .iter()
                .any(|e| e.path == far && e.size == big.len() as u64),
            "{found:?}"
        );
        // The disk holding the folder comes with its space.
        let space = fsd.space();
        assert!(
            space
                .iter()
                .any(|s| dir == s.path
                    || dir.starts_with(&format!("{}/", s.path.trim_end_matches('/')))),
            "{dir} isn't on any of {:?}",
            space.iter().map(|s| &s.path).collect::<Vec<_>>()
        );
        fsd.delete(&far, false).unwrap();
        fsd.delete(&format!("{dir}/sub"), true).unwrap();
        fsd.delete(&moved, false).unwrap();
        assert!(fsd.stat(&moved).unwrap().is_none());
    }

    /// The same live fsd, with `web_downloads = true` in its config, downloads a small page from
    /// the web itself, refuses an address inside its network, and stops one that's cancelled.
    /// FERRY_WEB_URL is another file to download (a large one shows its progress).
    #[test]
    #[ignore]
    fn a_live_fsd_downloads_from_the_web() {
        let at = std::env::var("FERRY_FSD_GRPC").unwrap();
        let token = std::env::var("FERRY_FSD_TOKEN").unwrap_or_default();
        let dir = std::env::var("FERRY_FSD_DIR").unwrap();
        let open = || FsdGrpc::open(&at, &Login::Token(token.clone()), true).unwrap();
        // For taking away what was downloaded, with no backup kept of it.
        let raw = open();
        let dev = Device::new(Box::new(open()));
        assert!(dev.web_downloads(), "api.web_downloads is off there");
        let url = std::env::var("FERRY_WEB_URL").unwrap_or("https://example.com/".into());
        let ask = |url: &str, name: &str| web::Ask {
            url: url.into(),
            folder: dir.clone(),
            name: name.into(),
            sha256: String::new(),
        };
        for inside in ["http://127.0.0.1:7701/", "http://169.254.169.254/latest"] {
            let e = dev.download_from_web(&ask(inside, "")).unwrap_err();
            eprintln!("{inside}: {e}");
        }
        let follow = web::Follow::default();
        let d = dev.download_from_web(&ask(&url, "ferry-web-test")).unwrap();
        let mut ends: Vec<web::End> = follow.started(d).into_iter().collect();
        follow.run(&dev, &mut |t| {
            match t {
                web::Told::Changed => {
                    for d in follow.live().0 {
                        eprintln!("{:?} {} of {}", d.state, d.done, d.total);
                    }
                }
                web::Told::Ended(e) => ends.push(e),
            }
            true
        });
        let [web::End::Over(d)] = &ends[..] else {
            panic!("{ends:?}");
        };
        assert_eq!(d.state, web::State::Finished, "{d:?}");
        assert_eq!(dev.stat(&d.path).unwrap().unwrap().size, d.done);
        raw.delete(&d.path, false).unwrap();

        let d = dev.download_from_web(&ask(&url, "ferry-web-gone")).unwrap();
        dev.cancel_web_download(&d.id).unwrap();
        ends = follow.started(d).into_iter().collect();
        follow.run(&dev, &mut |t| {
            if let web::Told::Ended(e) = t {
                ends.push(e);
            }
            true
        });
        // A small file may have come before it was cancelled.
        let [web::End::Over(d)] = &ends[..] else {
            panic!("{ends:?}");
        };
        match d.state {
            web::State::Finished => raw.delete(&d.path, false).unwrap(),
            _ => assert_eq!(d.state, web::State::Cancelled, "{d:?}"),
        }
        let left = dev.listdir(&dir).unwrap();
        assert!(
            !left.iter().any(|e| e.name.contains("ferry-web")),
            "{left:?}"
        );
    }

    /// The same live fsd hashes pictures for Find similar pictures as Ferry hashes them, with
    /// the size and modified time its listing gives (Ferry's cache key), and answers what it
    /// can't hash with a reason. FERRY_FSD_GRPC, FERRY_FSD_TOKEN and FERRY_FSD_DIR as above;
    /// what's made in the folder is removed again.
    #[test]
    #[ignore]
    fn hashes_pictures_on_a_live_fsd() {
        use fs_protocol::pictures;
        let at = std::env::var("FERRY_FSD_GRPC").unwrap();
        let token = std::env::var("FERRY_FSD_TOKEN").unwrap_or_default();
        let dir = std::env::var("FERRY_FSD_DIR").unwrap();
        let fsd = FsdGrpc::open(&at, &Login::Token(token), true).unwrap();
        let img = image::RgbImage::from_fn(300, 150, |x, y| {
            image::Rgb([(x % 256) as u8, (y * 2 % 256) as u8, ((x + y) % 256) as u8])
        });
        let mut png = vec![];
        image::DynamicImage::ImageRgb8(img)
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        let picture = format!("{dir}/ferry-grpc-hash.png");
        let text = format!("{dir}/ferry-grpc-hash.txt");
        let gone = format!("{dir}/ferry-grpc-gone.jpg");
        fsd.replace(&picture, &png, false).unwrap();
        fsd.replace(&text, b"not a picture", false).unwrap();
        let listed = fsd.stat(&picture).unwrap().unwrap();

        let asked = [picture.clone(), text.clone(), gone.clone()];
        let mut got = std::collections::HashMap::new();
        assert!(fsd.picture_hashes(&asked, None, &mut |h| {
            got.insert(h.path.clone(), h);
            true
        }));
        let _ = fsd.delete(&picture, false);
        let _ = fsd.delete(&text, false);
        assert_eq!(got.len(), 3, "{:?}", got.keys().collect::<Vec<_>>());

        let h = &got[&picture];
        assert_eq!((h.size, h.mtime), (listed.size, listed.mtime));
        let theirs = h.hashed.as_ref().expect("the PNG wasn't hashed");
        let (decoded, w, ht) = pictures::decode("png", &png, 256).unwrap();
        let ours = pictures::hashed(&decoded, w, ht);
        assert_eq!(
            (theirs.phash, theirs.detail, theirs.width, theirs.height),
            (ours.phash, ours.detail, 300, 150)
        );
        assert!(got[&text].hashed.is_none());
        assert!(got[&gone].hashed.is_none());

        // With the AI model: the hash all the same, and with FERRY_AI_MODEL (fsd built with `ai`
        // and that model in its data folder's `models`), the vector Ferry would make.
        let model_file = std::env::var_os("FERRY_AI_MODEL").map(std::path::PathBuf::from);
        let m = model_file
            .as_deref()
            .map_or(Some(pictures::Model::Small), pictures::Model::of_file)
            .expect("FERRY_AI_MODEL isn't DINOv2 small or base");
        fsd.replace(&picture, &png, false).unwrap();
        let mut with = vec![];
        assert!(
            fsd.picture_hashes(std::slice::from_ref(&picture), Some(m), &mut |h| {
                with.push(h);
                true
            })
        );
        let _ = fsd.delete(&picture, false);
        let h = &with[0];
        assert_eq!(h.hashed.as_ref().map(|x| x.phash), Some(ours.phash));
        #[cfg(feature = "ai")]
        if let Some(file) = model_file {
            use crate::similar::ai;
            let theirs = h
                .vector
                .as_deref()
                .expect("fsd sent no vector: is its model in place?");
            let theirs = ai::unpack(theirs, m.dim()).unwrap();
            let e = ai::Embedder::load_from(&file, m).unwrap();
            let mine = e.embed(&[ai::input(&decoded)]).unwrap().remove(0);
            let like: f32 = mine.iter().zip(&theirs).map(|(a, b)| a * b).sum();
            // Half floats and another GPU or CPU: close, not equal.
            assert!(like > 0.99, "fsd's vector is unlike Ferry's: {like}");
        }
        #[cfg(not(feature = "ai"))]
        let _ = model_file;

        // Told to stop after the first answer, it stops.
        let mut n = 0;
        fsd.picture_hashes(&asked, None, &mut |_| {
            n += 1;
            false
        });
        assert_eq!(n, 1);
    }
}
