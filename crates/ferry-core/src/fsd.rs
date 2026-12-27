//! Finding the computer's files by name from fsd's index (the palette's `:`), and what fsd says
//! about its index. fsd is the file-search daemon of the fs project (usually run as a service);
//! Ferry asks it over its local socket or named pipe with the fs-protocol crate's client. Built
//! with the `fsd` feature.

pub mod rows;

use crate::device::Entry;
use crate::platform::app_path;
use fs_protocol::ipc_client::{IpcClient, IpcClientError};
use fs_protocol::ipc_protocol::{
    ConfigChange, DecodeError, IpcRequest as Request, IpcResponse as Response, NOTICE_FOLDERS,
    Notice, NoticeKind, PROTOCOL_VERSION, SearchHitDto as SearchHit,
};
use std::path::Path;
use std::time::Duration;

/// How long fsd has to answer a search.
const TIME: Duration = Duration::from_secs(5);

/// A connection to fsd at the path it listens on unless its config says otherwise, whose
/// errors are Ferry's messages.
struct Client(IpcClient);

impl Client {
    async fn connect() -> Result<Client, IpcClientError> {
        IpcClient::connect(&ipc_path()).await.map(Client)
    }

    async fn request(&mut self, request: Request) -> Result<Response, String> {
        self.0.request(request).await.map_err(said)
    }
}

/// Where fsd listens: its usual socket or pipe, or FERRY_FSD_IPC (a scratch fsd in tests, the one
/// `scripts/ferry.sh run --rebuild-fsd` starts beside the installed service).
pub fn ipc_path() -> std::path::PathBuf {
    if let Some(p) = std::env::var_os("FERRY_FSD_IPC") {
        return p.into();
    }
    fs_protocol::default_ipc_path()
}

/// While the app runs: tells `changed` which of the computer's folders changed, as fsd sees them
/// (app paths; empty when fsd may have left some out, so every folder shown should be listed
/// again). Changes close together are told together, `GATHER` after the first. When fsd isn't
/// running, or stops, it's asked again every `RETRY`. `changed` runs on a thread of its own.
pub fn follow(changed: impl Fn(Vec<String>) + Send + 'static) {
    follow_as(false, changed);
}

/// `follow`, but a change after a quiet `GATHER` is told at once, and only those that come soon
/// after it are told together: for what's shown. The two halves of a move can then be told apart,
/// so what pairs them (the script rules) gathers them itself or uses `follow`.
pub fn follow_at_once(changed: impl Fn(Vec<String>) + Send + 'static) {
    follow_as(true, changed);
}

fn follow_as(at_once: bool, changed: impl Fn(Vec<String>) + Send + 'static) {
    std::thread::spawn(move || {
        let Ok(rt) = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        else {
            return;
        };
        rt.block_on(async {
            loop {
                if let Ok(fsd) = IpcClient::connect(&ipc_path()).await {
                    follow_notices(fsd, at_once, &changed).await;
                }
                tokio::time::sleep(RETRY).await;
            }
        })
    });
}

const GATHER: Duration = Duration::from_millis(500);
const RETRY: Duration = Duration::from_secs(15);

/// Until fsd stops answering, or turns the subscription down: `changed` with each gathering of
/// changed folders.
async fn follow_notices(mut fsd: IpcClient, at_once: bool, changed: impl Fn(Vec<String>)) {
    let subscribe = Request::Subscribe {
        kinds: vec![NoticeKind::Applied],
    };
    if !matches!(fsd.request(subscribe).await, Ok(Response::Subscribed)) {
        return;
    }
    // Reading a notice isn't safe to break off halfway, so one task only reads, and the
    // gathering waits on the channel.
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let reader = tokio::spawn(async move {
        while let Ok(n) = fsd.next_notice().await {
            if tx.send(n).is_err() {
                break;
            }
        }
    });
    gather_notices(rx, at_once, changed).await;
    reader.abort();
}

/// Until `rx` closes: `changed` with each gathering of its notices, `GATHER` after the first of
/// them, or `at_once` when none was told in the last `GATHER`.
async fn gather_notices(
    mut rx: tokio::sync::mpsc::UnboundedReceiver<Notice>,
    at_once: bool,
    changed: impl Fn(Vec<String>),
) {
    // Until when what comes is gathered, `at_once`: from the last telling.
    let mut busy: Option<tokio::time::Instant> = None;
    while let Some(first) = rx.recv().await {
        let mut dirs = Some(Vec::new());
        let now = tokio::time::Instant::now();
        let until = if at_once {
            busy.unwrap_or(now)
        } else {
            now + GATHER
        };
        let mut next = Some(first);
        while let Some(n) = next.take() {
            gather(&mut dirs, n);
            next = tokio::time::timeout_at(until, rx.recv())
                .await
                .ok()
                .flatten();
        }
        // Only notices that name no folder (a disk's state) came: that isn't "any folder".
        if dirs.as_ref().is_some_and(|d| d.is_empty()) {
            continue;
        }
        busy = Some(tokio::time::Instant::now() + GATHER);
        changed(dirs.unwrap_or_default());
    }
}

/// Adds what notice `n` names to `dirs`; None once it may be anything.
fn gather(dirs: &mut Option<Vec<String>>, n: Notice) {
    match n {
        // fsd names at most NOTICE_FOLDERS folders, and leaves out the rest.
        Notice::Applied { folders, .. } if folders.len() < NOTICE_FOLDERS => {
            if let Some(d) = dirs {
                for f in folders {
                    let f = app_path(Path::new(&f));
                    if !d.contains(&f) {
                        d.push(f);
                    }
                }
            }
        }
        Notice::Applied { .. } | Notice::Lagged(_) => *dirs = None,
        Notice::WatchPaths { .. } | Notice::Root { .. } => {}
    }
}

/// `e` in plain words. fsd's own errors read "Ferry Service: {message} ({code})", which
/// `plain_query_error` looks for.
fn said(e: IpcClientError) -> String {
    match e {
        IpcClientError::DaemonError { code, message } => {
            format!("Ferry Service: {message} ({code})")
        }
        IpcClientError::Decode(DecodeError::VersionMismatch(v)) => format!(
            "Ferry Service speaks protocol version {v} and Ferry Files version {PROTOCOL_VERSION}; update the older one"
        ),
        IpcClientError::Decode(DecodeError::BadMagic(_)) => {
            "Something else answered on Ferry Service's socket.".into()
        }
        IpcClientError::Decode(e) => format!("couldn't read Ferry Service's answer: {e}"),
        IpcClientError::FrameTooLarge(n) => {
            format!("Ferry Service's answer is too big ({n} bytes)")
        }
        e => format!("talking to Ferry Service: {e}"),
    }
}

/// Up to `max` files and folders anywhere fsd indexes that fit `text`, in fsd's order, from
/// fsd's `offset`th on: the palette's `:`. `text` is fsd's search syntax, as typed: words the
/// name contains in any case, `*` and `?` patterns, and fsd's modifiers and functions (`case:`, `ww:`, `regex:`, `ext:`,
/// `size:`, `dm:`, `path:`, `|`, `!`, `< >` …). Err says why there's nothing: fsd isn't
/// running, hasn't finished indexing, or can't read the search.
pub fn find(text: &str, offset: u32, max: u32) -> Result<Found, String> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    rt.block_on(async {
        match tokio::time::timeout(TIME, find_in(text, offset, max)).await {
            Ok(r) => r,
            Err(_) => Err("Ferry Service took too long to answer.".into()),
        }
    })
}

/// A page of what fsd found.
pub struct Found {
    pub entries: Vec<Entry>,
    /// The offset to ask for the next page with; None when this was the last.
    pub next: Option<u32>,
}

async fn find_in(text: &str, offset: u32, max: u32) -> Result<Found, String> {
    let mut fsd = Client::connect().await.map_err(|_| {
        "Ferry Service isn't running. Install in Settings > Search starts it again.".to_string()
    })?;
    match fsd.request(Request::Roots).await? {
        Response::Roots(r) if !r.crawled => {
            return Err("Ferry Service is still indexing. Try again in a while.".into());
        }
        Response::Roots(_) => {}
        _ => return Err("Ferry Service answered something else.".into()),
    }
    // `~` and environment variables are the user's, not those of the account fsd runs as.
    let query = fs_protocol::query_paths::expand(text.trim());
    let query = query.as_str();
    if query.is_empty() {
        return Ok(Found {
            entries: vec![],
            next: None,
        });
    }
    let (hits, _) = page(&mut fsd, query, offset, max)
        .await
        .map_err(plain_query_error)?;
    // fsd's total counts only the rows it read for this page, so a full page may have more
    // after it. Counted before files inside archives are dropped, as fsd's offsets count them.
    let next = (hits.len() as u32 >= max).then(|| offset + hits.len() as u32);
    let entries = hits
        .into_iter()
        .filter(|h| h.archive_path.is_none())
        .map(|h| Entry {
            path: app_path(Path::new(&h.path)),
            name: h.name,
            hidden: h.attrib_bitmask & fs_protocol::attrib::HIDDEN != 0,
            dir: h.is_dir,
            size: h.size_bytes,
            mtime: h.mtime,
        })
        .collect();
    Ok(Found { entries, next })
}

/// The files under `dir` (an app path on the computer) of at least `min_size` bytes that share
/// their size with another file there, from fsd's index, `max` at most: the duplicate finder's
/// first step, without walking the folder. None when fsd can't say for all of `dir` (it isn't
/// running, doesn't index all of it, is still crawling it, or can't be asked), so the caller
/// walks it, as when `dir` is in a folder its exclusions leave out. The sizes are the index's:
/// the caller checks each file again.
pub fn same_size(dir: &str, min_size: u64, max: usize) -> Option<Vec<Entry>> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .ok()?;
    rt.block_on(async {
        tokio::time::timeout(SAME_SIZE_TIME, same_size_in(dir, min_size, max))
            .await
            .ok()
            .flatten()
    })
}

/// How long fsd has to send all of a folder's same-size files.
const SAME_SIZE_TIME: Duration = Duration::from_secs(60);
/// Hits asked for at a time: fsd sends at most 10,000 unless its config says more.
const SAME_SIZE_PAGE: u32 = 10_000;

async fn same_size_in(dir: &str, min_size: u64, max: usize) -> Option<Vec<Entry>> {
    let native = crate::platform::native(dir).to_string_lossy().into_owned();
    let mut fsd = covering(&native).await?;
    let query = format!(
        "{} sizedupe: file: size:>={}",
        scope_term(&native)?,
        min_size.max(1)
    );
    let inside = format!(
        "{}{}",
        native.trim_end_matches(std::path::MAIN_SEPARATOR),
        std::path::MAIN_SEPARATOR
    );
    let mut out = Vec::new();
    let mut offset = 0;
    loop {
        let (hits, _) = page(&mut fsd, &query, offset, SAME_SIZE_PAGE).await.ok()?;
        if hits.is_empty() {
            if out.is_empty() && !has_folder(&mut fsd, &native).await? {
                return None;
            }
            return Some(out);
        }
        offset += hits.len() as u32;
        out.extend(
            hits.into_iter()
                .filter(|h| !h.is_dir && h.archive_path.is_none() && starts_with(&h.path, &inside))
                .map(|h| Entry {
                    path: app_path(Path::new(&h.path)),
                    name: h.name,
                    hidden: h.attrib_bitmask & fs_protocol::attrib::HIDDEN != 0,
                    dir: false,
                    size: h.size_bytes,
                    mtime: h.mtime,
                }),
        );
        if out.len() >= max {
            out.truncate(max);
            return Some(out);
        }
    }
}

/// A connection to fsd when it has indexed all of `native` (the computer's path): it's running,
/// speaks this protocol, has crawled once, and a watch path holding `native` is ready. None
/// otherwise, for the caller to look at the disk itself.
async fn covering(native: &str) -> Option<Client> {
    use fs_protocol::ipc_protocol::RootState;
    let mut fsd = Client::connect().await.ok()?;
    let Response::Roots(r) = fsd.request(Request::Roots).await.ok()? else {
        return None;
    };
    let ready = r
        .roots
        .iter()
        .zip(&r.status)
        .any(|(root, s)| s.state == RootState::Ready && covers(root, native));
    (r.crawled && ready).then_some(fsd)
}

/// A disk fsd indexed that isn't connected now: the watch path it was at, an app path, and
/// how many of its files and folders the index keeps.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OfflineDisk {
    pub path: String,
    pub entries: u64,
}

/// The watch paths fsd keeps entries of whose disk isn't connected, to browse from the index.
/// Empty when fsd isn't running or has none.
pub fn offline_disks() -> Vec<OfflineDisk> {
    let Ok(rt) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return vec![];
    };
    rt.block_on(async {
        tokio::time::timeout(TIME, offline_roots())
            .await
            .ok()
            .flatten()
            .unwrap_or_default()
    })
}

async fn offline_roots() -> Option<Vec<OfflineDisk>> {
    use fs_protocol::ipc_protocol::RootState;
    let mut fsd = Client::connect().await.ok()?;
    let Response::Roots(r) = fsd.request(Request::Roots).await.ok()? else {
        return None;
    };
    Some(
        r.roots
            .iter()
            .zip(&r.status)
            .filter(|(_, s)| s.state == RootState::Offline)
            .map(|(root, s)| OfflineDisk {
                path: app_path(Path::new(root)),
                entries: s.entries,
            })
            .collect(),
    )
}

/// The offline disk holding `path` (an app path on the computer), if it's under one.
pub fn offline_holding<'a>(disks: &'a [OfflineDisk], path: &str) -> Option<&'a OfflineDisk> {
    let native = crate::platform::native(path).to_string_lossy().into_owned();
    disks.iter().find(|d| {
        let root = crate::platform::native(&d.path)
            .to_string_lossy()
            .into_owned();
        covers(&root, &native)
    })
}

/// Most entries of one offline folder listed.
const OFFLINE_MAX: usize = 100_000;

/// The files and folders directly in `dir` (an app path on the computer), from fsd's index,
/// when `dir` is on a disk that isn't connected: what was there when fsd last saw it. None when
/// `dir` isn't on an offline disk, or fsd can't be asked, for the caller to say what it would.
/// With the disk it's on.
pub fn offline_folder(dir: &str) -> Option<(OfflineDisk, Vec<Entry>)> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .ok()?;
    rt.block_on(async {
        tokio::time::timeout(SAME_SIZE_TIME, offline_folder_in(dir))
            .await
            .ok()
            .flatten()
    })
}

async fn offline_folder_in(dir: &str) -> Option<(OfflineDisk, Vec<Entry>)> {
    let disks = offline_roots().await?;
    let disk = offline_holding(&disks, dir)?.clone();
    let native = crate::platform::native(dir).to_string_lossy().into_owned();
    let native = native.trim_end_matches(std::path::MAIN_SEPARATOR);
    if native.contains('"') {
        return None;
    }
    let mut fsd = Client::connect().await.ok()?;
    let query = format!("parent:\"{native}\"");
    let mut out = Vec::new();
    let mut offset = 0;
    loop {
        let (hits, _) = page(&mut fsd, &query, offset, SAME_SIZE_PAGE).await.ok()?;
        if hits.is_empty() || out.len() >= OFFLINE_MAX {
            out.truncate(OFFLINE_MAX);
            return Some((disk, out));
        }
        offset += hits.len() as u32;
        out.extend(
            hits.into_iter()
                .filter(|h| h.archive_path.is_none())
                .map(|h| Entry {
                    path: app_path(Path::new(&h.path)),
                    name: h.name,
                    hidden: h.attrib_bitmask & fs_protocol::attrib::HIDDEN != 0,
                    dir: h.is_dir,
                    size: h.size_bytes,
                    mtime: h.mtime,
                }),
        );
    }
}

/// A folder's contents as fsd's index has them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FolderSize {
    /// Files at any depth.
    pub files: u64,
    /// Their bytes.
    pub bytes: u64,
    /// Folders in it whose contents fsd leaves out (its exclusions: `target`, `.git` …), the
    /// computer's paths: not counted, for the caller to measure.
    pub skipped: Vec<std::path::PathBuf>,
}

/// How long fsd has to sum a folder.
const FOLDER_SIZE_TIME: Duration = Duration::from_secs(30);

/// How many files `dir` (an app path on the computer) holds at any depth, and their bytes, from
/// fsd's index, without walking it. None when fsd can't say for all of `dir` (it isn't running,
/// is older, doesn't index it, is still crawling it, or won't show it), so the caller walks it.
pub fn folder_size(dir: &str) -> Option<FolderSize> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .ok()?;
    rt.block_on(async {
        tokio::time::timeout(FOLDER_SIZE_TIME, folder_size_in(dir))
            .await
            .ok()
            .flatten()
    })
}

async fn folder_size_in(dir: &str) -> Option<FolderSize> {
    let native = crate::platform::native(dir).to_string_lossy().into_owned();
    let mut fsd = covering(&native).await?;
    let Response::FolderSize(r) = fsd
        .request(Request::FolderSize { path: native })
        .await
        .ok()?
    else {
        return None;
    };
    (r.indexed || !r.skipped.is_empty()).then(|| FolderSize {
        files: r.files,
        bytes: r.bytes,
        skipped: r.skipped.into_iter().map(Into::into).collect(),
    })
}

/// Has fsd compare folders with its index as they're shown, so a search finds what's in them now:
/// changes it missed, or looks for only now and then (`watcher.scan_secs`). It says nothing when
/// fsd isn't running or is of another version: the listing itself doesn't come from fsd.
#[derive(Clone)]
pub struct Checker(std::sync::mpsc::Sender<Vec<String>>);

/// A folder that keeps changing is asked about no more often than this.
const CHECK_GAP: Duration = Duration::from_millis(300);

impl Checker {
    /// Its thread ends with the last copy of it.
    pub fn start() -> Checker {
        let (tx, rx) = std::sync::mpsc::channel::<Vec<String>>();
        let run = move || {
            while let Ok(mut dirs) = rx.recv() {
                dirs.extend(rx.try_iter().flatten());
                let mut seen = std::collections::HashSet::new();
                dirs.retain(|d| seen.insert(d.clone()));
                let _ = check_folders(&dirs);
                std::thread::sleep(CHECK_GAP);
            }
        };
        if let Err(e) = std::thread::Builder::new()
            .name("fsd-check".into())
            .spawn(run)
        {
            eprintln!("Can't start checking folders with Ferry Service: {e}");
        }
        Checker(tx)
    }

    /// Asks about `dirs`, app paths on the computer.
    pub fn check(&self, dirs: Vec<String>) {
        if !dirs.is_empty() {
            let _ = self.0.send(dirs);
        }
    }
}

/// Asks a running fsd to bring its index up to date with what's in `dirs` (app paths on the
/// computer; what's in their folders isn't looked at): how many of their entries differed. None
/// when it isn't running.
pub fn check_folders(dirs: &[String]) -> Result<Option<u64>, String> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    rt.block_on(async {
        let ask = async {
            let Ok(mut fsd) = Client::connect().await else {
                return Ok(None);
            };
            let mut differed = 0;
            for dir in dirs {
                let path = crate::platform::native(dir).to_string_lossy().into_owned();
                match fsd.request(Request::CheckFolder { path }).await {
                    Ok(Response::FolderChecked { differences }) => differed += differences as u64,
                    Ok(_) => return Err("Ferry Service answered something else.".to_string()),
                    // One folder it won't show or can't read; the others are still asked about.
                    Err(e) if e.starts_with("Ferry Service: ") => {}
                    Err(e) => return Err(e),
                }
            }
            Ok(Some(differed))
        };
        match tokio::time::timeout(FOLDER_SIZE_TIME, ask).await {
            Ok(r) => r,
            Err(_) => Err("Ferry Service took too long to answer.".into()),
        }
    })
}

pub use fs_protocol::ipc_protocol::ChangeKind;

/// A change fsd saw in a folder (`changes`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FolderChange {
    /// Unix seconds.
    pub secs: i64,
    pub kind: ChangeKind,
    /// App paths; `to` is where a renamed item went.
    pub path: String,
    pub to: Option<String>,
}

/// The changes fsd saw in `dir` (an app path on the computer) and under it since it started,
/// newest first, at most `max`: files added, saved, deleted and renamed. An error says why there
/// are none to show (fsd isn't running or doesn't watch `dir`).
pub fn changes(dir: &str, max: u32) -> Result<Vec<FolderChange>, String> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    rt.block_on(async {
        tokio::time::timeout(FOLDER_SIZE_TIME, changes_in(dir, max))
            .await
            .map_err(|_| "Ferry Service didn't answer in time.".to_string())?
    })
}

async fn changes_in(dir: &str, max: u32) -> Result<Vec<FolderChange>, String> {
    let native = crate::platform::native(dir).to_string_lossy().into_owned();
    let Some(mut fsd) = covering(&native).await else {
        return Err(format!(
            "Ferry Service doesn't watch {} (or isn't running), so it has no changes to show \
             there. Add the folder in Settings > Search.",
            crate::platform::shown(dir)
        ));
    };
    let r = fsd
        .request(Request::Changes {
            path: native,
            limit: max,
        })
        .await?;
    let Response::Changes(got) = r else {
        return Err("Ferry Service gave another answer than the changes asked for.".into());
    };
    let app = |p: String| app_path(Path::new(&p));
    Ok(got
        .into_iter()
        .map(|c| FolderChange {
            secs: c.secs as i64,
            kind: c.kind,
            path: app(c.path),
            to: c.to.map(app),
        })
        .collect())
}

/// What fsd found under a folder (`find_under`).
pub struct Under {
    pub entries: Vec<Entry>,
    /// False when there were more than asked for, or time ran out.
    pub complete: bool,
}

/// Hits asked for at a time by `find_under`, most of which `keep` may drop.
const UNDER_PAGE: u32 = 2_000;

/// Up to `max` of the files and folders under `dir` (an app path on the computer) that fsd finds
/// for `text` (its syntax) and `keep` takes, from fsd's index: a pane's search of its folder,
/// without walking it. Hidden items, and everything in a hidden folder, are left out unless
/// `hidden`, as a walk leaves them. `text` only narrows what fsd sends; `keep` decides. None
/// when fsd can't say for all of `dir` (see `folder_size`), can't read `text`, or `dir` is in a
/// folder fsd's exclusions leave out, so the caller walks it. fsd leaves out its exclusions'
/// folders' contents (`target`, `.git` …) where a walk would look.
pub fn find_under(
    dir: &str,
    text: &str,
    hidden: bool,
    keep: impl Fn(&Entry) -> bool,
    max: usize,
    time: Duration,
) -> Option<Under> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .ok()?;
    let start = std::time::Instant::now();
    rt.block_on(async {
        tokio::time::timeout(
            time,
            find_under_in(dir, text, hidden, &keep, max, start, time),
        )
        .await
        .ok()
        .flatten()
    })
}

async fn find_under_in(
    dir: &str,
    text: &str,
    hidden: bool,
    keep: &dyn Fn(&Entry) -> bool,
    max: usize,
    start: std::time::Instant,
    time: Duration,
) -> Option<Under> {
    let native = crate::platform::native(dir).to_string_lossy().into_owned();
    let mut fsd = covering(&native).await?;
    let text = fs_protocol::query_paths::expand(text.trim());
    let query = format!("{} {}", scope_term(&native)?, text)
        .trim()
        .to_string();
    let inside = format!(
        "{}{}",
        native.trim_end_matches(std::path::MAIN_SEPARATOR),
        std::path::MAIN_SEPARATOR
    );
    let mut seen_hidden = std::collections::HashMap::new();
    let mut out = Vec::new();
    let mut offset = 0;
    loop {
        // The page's time is left for the next: a slow one ends with what was found.
        if start.elapsed() >= time.saturating_sub(Duration::from_secs(1)) {
            return Some(Under {
                entries: out,
                complete: false,
            });
        }
        let (hits, _) = page(&mut fsd, &query, offset, UNDER_PAGE).await.ok()?;
        let full = hits.len() as u32 >= UNDER_PAGE;
        offset += hits.len() as u32;
        for h in hits {
            if h.archive_path.is_some() || !starts_with(&h.path, &inside) {
                continue;
            }
            let e = Entry {
                path: app_path(Path::new(&h.path)),
                name: h.name,
                hidden: h.attrib_bitmask & fs_protocol::attrib::HIDDEN != 0,
                dir: h.is_dir,
                size: h.size_bytes,
                mtime: h.mtime,
            };
            if !keep(&e) || (!hidden && hidden_below(&native, &h.path, &mut seen_hidden)) {
                continue;
            }
            if out.len() >= max {
                return Some(Under {
                    entries: out,
                    complete: false,
                });
            }
            out.push(e);
        }
        if !full {
            break;
        }
    }
    if out.is_empty() && !has_folder(&mut fsd, &native).await? {
        return None;
    }
    Some(Under {
        entries: out,
        complete: true,
    })
}

/// Whether fsd's index has the folder `native` (the computer's path) and what's in it. Nothing
/// found there isn't an answer when it hasn't: `native` is in a folder whose contents fsd's
/// exclusions leave out (`target`, the system's temporary files), or one fsd never reached (a
/// link to a folder, as macOS's `/var` is). None when fsd doesn't answer.
async fn has_folder(fsd: &mut Client, native: &str) -> Option<bool> {
    let Response::FolderSize(r) = fsd
        .request(Request::FolderSize {
            path: native.to_string(),
        })
        .await
        .ok()?
    else {
        return None;
    };
    let native = native.trim_end_matches(std::path::MAIN_SEPARATOR);
    Some(
        r.indexed
            && !r
                .skipped
                .iter()
                .any(|s| s.trim_end_matches(std::path::MAIN_SEPARATOR) == native),
    )
}

/// Whether `path`, or a folder between `dir` and it, is hidden (`local::hidden_on_disk`), as a
/// walk of `dir` that skips hidden items would never reach it. Folders already looked at are in
/// `seen`.
fn hidden_below(
    dir: &str,
    path: &str,
    seen: &mut std::collections::HashMap<std::path::PathBuf, bool>,
) -> bool {
    let dir = Path::new(dir);
    let mut at = Some(Path::new(path));
    while let Some(p) = at.filter(|p| *p != dir && p.starts_with(dir)) {
        let hidden = match seen.get(p) {
            Some(&h) => h,
            None => {
                let h = crate::local::hidden_on_disk(p);
                seen.insert(p.to_path_buf(), h);
                h
            }
        };
        if hidden {
            return true;
        }
        at = p.parent();
    }
    false
}

/// How far fsd's index is, for Settings > Search.
pub struct Index {
    /// False until fsd has crawled its folders once.
    pub crawled: bool,
    /// The folders it indexes, app paths.
    pub roots: Vec<String>,
    /// Files and folders in the index.
    pub entries: u64,
    /// Whether fsd can look inside the folders the system keeps it out of until it's let in
    /// (`platform::protected_dirs`): true when it has found something in one, or indexes none
    /// of them; false when it has crawled them and found nothing; None while it's still
    /// crawling and hasn't found anything yet.
    pub sees_protected: Option<bool>,
}

/// What fsd says about its index; None when it isn't running.
pub fn index() -> Result<Option<Index>, String> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    rt.block_on(async {
        let ask = async {
            let Ok(mut fsd) = Client::connect().await else {
                return Ok(None);
            };
            let r = match fsd.request(Request::Roots).await? {
                Response::Roots(r) => r,
                _ => return Err("Ferry Service answered something else.".to_string()),
            };
            let seen = sees_inside(&mut fsd, &r.roots).await?;
            Ok(Some(Index {
                crawled: r.crawled,
                roots: r.roots.iter().map(|p| app_path(Path::new(p))).collect(),
                entries: r.status.iter().map(|s| s.entries).sum(),
                sees_protected: if seen || r.crawled { Some(seen) } else { None },
            }))
        };
        match tokio::time::timeout(Duration::from_secs(3), ask).await {
            Ok(r) => r,
            Err(_) => Err("Ferry Service took too long to answer.".into()),
        }
    })
}

/// Whether fsd has anything inside one of the protected folders it indexes (under `roots`),
/// or indexes none of them.
async fn sees_inside(fsd: &mut Client, roots: &[String]) -> Result<bool, String> {
    let sep = std::path::MAIN_SEPARATOR;
    let mut covered = 0;
    for dir in crate::platform::protected_dirs() {
        let dir = dir.to_string_lossy().into_owned();
        if !roots.iter().any(|r| covers(r, &dir)) {
            continue;
        }
        covered += 1;
        let Some(scope) = scope_term(&dir) else {
            continue;
        };
        let inside = format!("{dir}{sep}");
        let (hits, _) = page(fsd, &scope, 0, 20).await?;
        if hits.iter().any(|h| starts_with(&h.path, &inside)) {
            return Ok(true);
        }
    }
    Ok(covered == 0)
}

/// When fsd last finished crawling its folders, in seconds since 1970: 0 before its first. None
/// when it isn't running or doesn't answer.
pub fn last_crawl() -> Option<u64> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .ok()?;
    rt.block_on(async {
        let ask = async {
            let mut fsd = Client::connect().await.ok()?;
            match fsd.request(Request::Stats).await.ok()? {
                Response::Stats(s) => Some(s.last_crawl_secs),
                _ => None,
            }
        };
        tokio::time::timeout(Duration::from_secs(3), ask)
            .await
            .ok()
            .flatten()
    })
}

/// Which fsd answers: its process, version and files (`fs info`). None when it isn't running.
pub fn about() -> Result<Option<fs_protocol::ipc_protocol::DaemonInfo>, String> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    rt.block_on(async {
        let ask = async {
            let Ok(mut fsd) = Client::connect().await else {
                return Ok(None);
            };
            match fsd.request(Request::Info).await? {
                Response::Info(i) => Ok(Some(i)),
                _ => Err("Ferry Service answered something else.".to_string()),
            }
        };
        match tokio::time::timeout(Duration::from_secs(3), ask).await {
            Ok(r) => r,
            Err(_) => Err("Ferry Service took too long to answer.".into()),
        }
    })
}

/// Asks fsd's extension `name` to do `command`, and gives what it answered. None when fsd isn't
/// running. fsd gives an extension a minute to answer.
pub fn extension(name: &str, command: &str) -> Result<Option<String>, String> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    rt.block_on(async {
        let ask = async {
            let Ok(mut fsd) = Client::connect().await else {
                return Ok(None);
            };
            let request = Request::Extension {
                name: name.into(),
                command: command.into(),
            };
            match fsd.request(request).await? {
                Response::Extension { output } => Ok(Some(output)),
                _ => Err("Ferry Service answered something else.".to_string()),
            }
        };
        match tokio::time::timeout(Duration::from_secs(70), ask).await {
            Ok(r) => r,
            Err(_) => Err("Ferry Service took too long to answer.".into()),
        }
    })
}

/// Where fsd's memory goes (`fs memory`). None when it isn't running.
pub fn memory() -> Result<Option<fs_protocol::ipc_protocol::MemoryReport>, String> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    rt.block_on(async {
        let ask = async {
            let Ok(mut fsd) = Client::connect().await else {
                return Ok(None);
            };
            match fsd.request(Request::Memory).await? {
                Response::Memory(m) => Ok(Some(m)),
                _ => Err("Ferry Service answered something else.".to_string()),
            }
        };
        match tokio::time::timeout(Duration::from_secs(3), ask).await {
            Ok(r) => r,
            Err(_) => Err("Ferry Service took too long to answer.".into()),
        }
    })
}

/// Has fsd tidy its index (`fs tidy`), and says what went. None when it isn't running. It
/// takes a few seconds on a large index, so this waits longer than the other questions.
pub fn tidy() -> Result<Option<fs_protocol::ipc_protocol::TidyReport>, String> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    rt.block_on(async {
        let ask = async {
            let Ok(mut fsd) = Client::connect().await else {
                return Ok(None);
            };
            match fsd.request(Request::Tidy).await? {
                Response::Tidied(t) => Ok(Some(t)),
                _ => Err("Ferry Service answered something else.".to_string()),
            }
        };
        match tokio::time::timeout(Duration::from_secs(300), ask).await {
            Ok(r) => r,
            Err(_) => Err("Ferry Service took too long to tidy its index.".into()),
        }
    })
}

/// Asks a running fsd to follow its settings file as it is now. None when it isn't running;
/// otherwise the settings it takes only when it restarts.
pub fn reload() -> Result<Option<Vec<String>>, String> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    rt.block_on(async {
        let ask = async {
            let Ok(mut fsd) = Client::connect().await else {
                return Ok(None);
            };
            let change = ConfigChange::Reload;
            match fsd.request(Request::ConfigChange { change }).await? {
                Response::ConfigApplied(a) => Ok(Some(a.restart)),
                _ => Err("Ferry Service answered something else.".to_string()),
            }
        };
        match tokio::time::timeout(Duration::from_secs(5), ask).await {
            Ok(r) => r,
            Err(_) => Err("Ferry Service took too long to answer.".into()),
        }
    })
}

/// Asks a running fsd to crawl its folders again, for what it missed (`fs reindex`); it carries
/// on with a crawl already under way instead. False when it isn't running.
pub fn reindex() -> Result<bool, String> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    rt.block_on(async {
        let ask = async {
            let Ok(mut fsd) = Client::connect().await else {
                return Ok(false);
            };
            match fsd.request(Request::Reindex { full: true }).await? {
                Response::Reindex { accepted } => Ok(accepted),
                _ => Err("Ferry Service answered something else.".to_string()),
            }
        };
        match tokio::time::timeout(Duration::from_secs(5), ask).await {
            Ok(r) => r,
            Err(_) => Err("Ferry Service took too long to answer.".into()),
        }
    })
}

/// Writes everything fsd finds for `text` (its search syntax) to `file` as an Everything file
/// list (.efu), which Everything and fsd's `[file_lists]` read; gives how many it wrote.
pub fn save_efu(text: &str, file: &Path) -> Result<u64, String> {
    use fs_protocol::{attrib, efu};
    use std::io::Write;
    const PAGE: u32 = 1000;
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    let new = file.with_extension("efu.part");
    let wrote = rt.block_on(async {
        let mut fsd = Client::connect().await.map_err(|_| {
            "Ferry Service isn't running. Start it in Settings > Search.".to_string()
        })?;
        let out = std::fs::File::create(&new)
            .map_err(|e| format!("Can't write {}: {e}", new.display()))?;
        let mut out = std::io::BufWriter::new(out);
        let fail = |e: std::io::Error| format!("Can't write {}: {e}", new.display());
        out.write_all(efu::HEADER.as_bytes()).map_err(fail)?;
        let (mut offset, mut line) = (0u32, String::new());
        loop {
            // The total fsd gives is only as far as the page it was asked for, so the end is the
            // first page that comes back short.
            let (hits, _) = tokio::time::timeout(TIME, page(&mut fsd, text, offset, PAGE))
                .await
                .map_err(|_| "Ferry Service took too long to answer.".to_string())??;
            for h in &hits {
                line.clear();
                let folder = if h.is_dir {
                    attrib::WINDOWS_DIRECTORY
                } else {
                    0
                };
                efu::write_entry(
                    &mut line,
                    &efu::Entry {
                        path: h.path.clone(),
                        // Folders have no size of their own in the index, and 0 is its "unknown" time.
                        size: (!h.is_dir).then_some(h.size_bytes),
                        mtime: (h.mtime > 0).then_some(h.mtime),
                        ctime: (h.ctime > 0).then_some(h.ctime),
                        attributes: Some(attrib::to_windows(h.attrib_bitmask) | folder),
                    },
                );
                out.write_all(line.as_bytes()).map_err(fail)?;
            }
            offset += hits.len() as u32;
            if hits.len() < PAGE as usize {
                break;
            }
        }
        out.flush().map_err(fail)?;
        Ok::<u64, String>(u64::from(offset))
    });
    let wrote = match wrote {
        Ok(n) => n,
        Err(e) => {
            let _ = std::fs::remove_file(&new);
            return Err(e);
        }
    };
    std::fs::rename(&new, file).map_err(|e| {
        let _ = std::fs::remove_file(&new);
        format!("Can't write {}: {e}", file.display())
    })?;
    Ok(wrote)
}

async fn page(
    fsd: &mut Client,
    query: &str,
    offset: u32,
    limit: u32,
) -> Result<(Vec<SearchHit>, u64), String> {
    match fsd
        .request(Request::Search {
            query: query.to_string(),
            limit,
            offset,
        })
        .await?
    {
        Response::Search(r) => Ok((r.hits, r.total_hits)),
        _ => Err("Ferry Service answered something else".into()),
    }
}

/// Whether paths differ only in case here: they don't on Linux.
const ANY_CASE: bool = cfg!(any(windows, target_os = "macos"));

/// Whether `rest` starts with `prefix`, in any case where the file system ignores it.
fn starts_with(rest: &str, prefix: &str) -> bool {
    rest.len() >= prefix.len()
        && rest.is_char_boundary(prefix.len())
        && if ANY_CASE {
            rest[..prefix.len()].eq_ignore_ascii_case(prefix)
        } else {
            rest.starts_with(prefix)
        }
}

/// Whether fsd's watch path `root` holds `dir` (both the computer's paths).
fn covers(root: &str, dir: &str) -> bool {
    let sep = std::path::MAIN_SEPARATOR;
    let root = root.trim_end_matches(sep);
    let dir = dir.trim_end_matches(sep);
    starts_with(dir, root) && (dir.len() == root.len() || dir[root.len()..].starts_with(sep))
}

/// The query term that keeps fsd's search under `dir` (the computer's path): `under:`, which
/// fsd answers from that folder's entries alone. fsd's results are checked against `dir` again
/// anyway. None when it can't be written.
fn scope_term(dir: &str) -> Option<String> {
    let dir = dir.trim_end_matches(std::path::MAIN_SEPARATOR);
    if dir.is_empty() {
        // The top of the file system: everything fsd has.
        return Some(String::new());
    }
    if dir.contains('"') {
        return None;
    }
    // Quoted, as a word ends at a space or |<>. fsd adds the separator: one before the closing
    // quote would escape it.
    Some(format!("under:\"{dir}\""))
}

/// fsd's answer to a search it can't read (a bad regex, a modifier without a value) as the
/// palette shows it; other errors as they are.
fn plain_query_error(e: String) -> String {
    e.strip_prefix("Ferry Service: ")
        .and_then(|m| {
            m.strip_suffix(" (PARSE_ERROR)")
                .or_else(|| m.strip_suffix(" (PLAN_ERROR)"))
        })
        .map_or(e.clone(), |m| format!("That search doesn't work: {m}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What `gather_notices` tells of a change to /a, then of /b and /c together once it has told
    /// of the first or (not `at_once`) right after it.
    fn gatherings(at_once: bool) -> Vec<Vec<String>> {
        let applied = |d: &str| Notice::Applied {
            events: 1,
            folders: vec![crate::platform::native(d).to_string_lossy().into_owned()],
        };
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let told = std::sync::Arc::new(std::sync::Mutex::new(vec![]));
        let into = told.clone();
        rt.block_on(async {
            let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
            let gather = tokio::spawn(gather_notices(rx, at_once, move |d| {
                into.lock().unwrap().push(d)
            }));
            let _ = tx.send(applied("/C:/a"));
            while at_once && told.lock().unwrap().is_empty() {
                tokio::task::yield_now().await;
            }
            let _ = tx.send(applied("/C:/b"));
            tokio::task::yield_now().await;
            let _ = tx.send(applied("/C:/c"));
            drop(tx);
            gather.await.unwrap();
        });
        std::mem::take(&mut *told.lock().unwrap())
    }

    #[test]
    fn a_first_change_is_told_at_once_or_with_the_next() {
        assert_eq!(gatherings(true), [vec!["/C:/a"], vec!["/C:/b", "/C:/c"]]);
        assert_eq!(gatherings(false), [vec!["/C:/a", "/C:/b", "/C:/c"]]);
    }

    /// A disk an fsd at FERRY_FSD_IPC indexed and that's now ejected, at FERRY_TEST_OFFLINE: it's
    /// offline, and its top folder is listed from the index.
    #[test]
    #[ignore]
    fn lists_a_disk_not_connected() {
        let Ok(disk) = std::env::var("FERRY_TEST_OFFLINE") else {
            return;
        };
        let disks = offline_disks();
        assert!(
            disks.iter().any(|d| d.path == disk && d.entries > 0),
            "{disks:?}"
        );
        let (d, es) = offline_folder(&disk).expect("listed from the index");
        assert_eq!(d.path, disk);
        assert!(!es.is_empty());
        let inner = es.iter().find(|e| e.dir).expect("a folder in it");
        let (_, kids) = offline_folder(&inner.path).expect("its folder too");
        assert!(!kids.is_empty(), "{kids:?}");
        assert!(offline_folder("/Users").is_none());
    }

    /// A scratch folder an fsd at FERRY_FSD_IPC watches, at FERRY_TEST_CHANGES: files made,
    /// saved, renamed and deleted in it are listed as changes, newest first.
    #[test]
    #[ignore]
    fn lists_what_changed() {
        let Ok(dir) = std::env::var("FERRY_TEST_CHANGES") else {
            return;
        };
        let native = crate::platform::native(&dir);
        let (a, b, c) = (
            native.join("a.txt"),
            native.join("b.txt"),
            native.join("c.txt"),
        );
        std::fs::write(&a, b"one").unwrap();
        std::fs::write(&c, b"gone soon").unwrap();
        std::thread::sleep(Duration::from_secs(3));
        std::fs::rename(&a, &b).unwrap();
        std::fs::remove_file(&c).unwrap();
        std::thread::sleep(Duration::from_secs(3));
        let got = changes(&dir, 50).expect("fsd watches it");
        let app = |p: &std::path::Path| app_path(p);
        let seen =
            |kind, p: &std::path::Path| got.iter().any(|x| x.kind == kind && x.path == app(p));
        assert!(seen(ChangeKind::Created, &c), "{got:?}");
        assert!(
            seen(ChangeKind::Deleted, &c) || seen(ChangeKind::Deleted, &a),
            "{got:?}"
        );
        assert!(got.windows(2).all(|w| w[0].secs >= w[1].secs), "{got:?}");
        assert!(changes("/nowhere-fsd-watches", 5).is_err());
        let _ = std::fs::remove_file(&b);
    }

    #[cfg(unix)]
    #[test]
    fn a_path_is_on_the_offline_disk_whose_folder_holds_it() {
        let disks = vec![OfflineDisk {
            path: "/Volumes/Photos".into(),
            entries: 2,
        }];
        assert!(offline_holding(&disks, "/Volumes/Photos").is_some());
        assert!(offline_holding(&disks, "/Volumes/Photos/2024/a.jpg").is_some());
        assert!(offline_holding(&disks, "/Volumes/Photos 2").is_none());
        assert!(offline_holding(&disks, "/Users").is_none());
    }

    #[test]
    fn a_hit_under_a_hidden_folder_is_hidden() {
        let tmp = tempfile::tempdir().unwrap();
        let top = tmp.path().join("top");
        std::fs::create_dir_all(top.join(".cache/deep")).unwrap();
        std::fs::create_dir_all(top.join("seen")).unwrap();
        let (dir, s) = (top.to_str().unwrap(), |p: &str| {
            top.join(p).to_string_lossy().into_owned()
        });
        let mut seen = std::collections::HashMap::new();
        assert!(hidden_below(dir, &s(".cache/deep/a.txt"), &mut seen));
        assert!(hidden_below(dir, &s(".cache"), &mut seen));
        assert!(!hidden_below(dir, &s("seen/a.txt"), &mut seen));
        // The searched folder may be a hidden one itself: what's in it is asked for.
        let inner = top.join(".cache");
        assert!(!hidden_below(
            inner.to_str().unwrap(),
            &s(".cache/deep/a.txt"),
            &mut seen
        ));
    }

    #[test]
    fn notices_gather() {
        let applied = |f: &[&str]| Notice::Applied {
            events: 1,
            folders: f.iter().map(|s| s.to_string()).collect(),
        };
        let mut dirs = Some(vec![]);
        gather(&mut dirs, applied(&["/a", "/b"]));
        gather(&mut dirs, applied(&["/b"]));
        let len = dirs.as_ref().map(Vec::len);
        assert_eq!(len, Some(2));
        let many: Vec<String> = (0..NOTICE_FOLDERS).map(|i| format!("/{i}")).collect();
        let many: Vec<&str> = many.iter().map(String::as_str).collect();
        gather(&mut dirs, applied(&many));
        assert!(dirs.is_none());
        gather(&mut dirs, applied(&["/c"]));
        assert!(dirs.is_none());
    }

    #[test]
    fn another_version_is_named() {
        let e = said(IpcClientError::Decode(DecodeError::VersionMismatch(10)));
        assert!(e.contains("version 10"), "{e}");
        let e = said(IpcClientError::DaemonError {
            code: "PARSE_ERROR".into(),
            message: "bad".into(),
        });
        assert_eq!(plain_query_error(e), "That search doesn't work: bad");
    }

    #[test]
    fn bad_searches_say_so() {
        assert_eq!(
            plain_query_error(
                "Ferry Service: invalid regex '(': unclosed group (PARSE_ERROR)".into()
            ),
            "That search doesn't work: invalid regex '(': unclosed group"
        );
        assert_eq!(
            plain_query_error("talking to Ferry Service: gone".into()),
            "talking to Ferry Service: gone"
        );
    }

    #[cfg(windows)]
    #[test]
    fn windows_scopes() {
        assert_eq!(
            scope_term(r"C:\Users\me").unwrap(),
            r#"under:"C:\Users\me""#
        );
        assert_eq!(scope_term(r"C:\").unwrap(), r#"under:"C:""#);
        assert_eq!(
            scope_term(r"C:\Program Files").unwrap(),
            r#"under:"C:\Program Files""#
        );
        assert!(covers(r"C:\Users", r"c:\users\me"));
        assert!(covers(r"C:\", r"C:\Users"));
        assert!(covers(r"C:\Users\", r"C:\Users"));
        assert!(!covers(r"C:\Users", r"C:\UsersX"));
        assert!(!covers(r"C:\Users\me", r"C:\Users"));
    }

    #[cfg(not(windows))]
    #[test]
    fn unix_scopes() {
        assert_eq!(scope_term("/").unwrap(), "");
        assert_eq!(scope_term("/home/me").unwrap(), r#"under:"/home/me""#);
        assert_eq!(scope_term("/a b/c").unwrap(), r#"under:"/a b/c""#);
        assert_eq!(scope_term("/a\"b"), None);
        assert!(covers("/home", "/home/me"));
        assert!(!covers("/home/me", "/home"));
    }

    /// Folders changing, against a running fsd that indexes FERRY_FSD_DIR (a folder a scratch
    /// folder is made in, then removed), at FERRY_FSD_IPC or fsd's usual socket:
    /// FERRY_FSD_DIR=<folder> cargo test --lib --features fsd fsd::tests::follow_live -- --ignored --nocapture
    #[test]
    #[ignore]
    fn follow_live() {
        let base = std::env::var("FERRY_FSD_DIR").expect("FERRY_FSD_DIR");
        let scratch = Path::new(&base).join(format!("ferry-follow-{}", std::process::id()));
        std::fs::create_dir(&scratch).unwrap();
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::<Vec<String>>::new()));
        let want = app_path(&scratch);
        let got = rt.block_on(async {
            let fsd = IpcClient::connect(&ipc_path())
                .await
                .expect("fsd isn't running");
            let into = seen.clone();
            let follow = tokio::spawn(follow_notices(fsd, false, move |dirs| {
                into.lock().unwrap().push(dirs)
            }));
            tokio::time::sleep(Duration::from_millis(300)).await;
            std::fs::write(scratch.join("a.txt"), b"x").unwrap();
            let until = std::time::Instant::now() + Duration::from_secs(20);
            let hit = loop {
                let hit = seen
                    .lock()
                    .unwrap()
                    .iter()
                    .any(|d| d.is_empty() || d.contains(&want));
                if hit || follow.is_finished() || std::time::Instant::now() > until {
                    break hit;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            };
            follow.abort();
            hit
        });
        std::fs::remove_dir_all(&scratch).unwrap();
        println!("seen {:?}", seen.lock().unwrap());
        assert!(got, "no notice for {want}");
    }

    /// Same-size files for the duplicate finder, against a running fsd as for `follow_live`:
    /// FERRY_FSD_DIR=<folder> cargo test --lib --features fsd fsd::tests::same_size_live -- --ignored
    #[test]
    #[ignore]
    fn same_size_live() {
        let base = std::env::var("FERRY_FSD_DIR").expect("FERRY_FSD_DIR");
        let scratch = Path::new(&base).join(format!("ferry-same-size-{}", std::process::id()));
        std::fs::create_dir_all(scratch.join("sub")).unwrap();
        std::fs::write(scratch.join("a.txt"), b"same").unwrap();
        std::fs::write(scratch.join("sub/b.txt"), b"four").unwrap();
        std::fs::write(scratch.join("c.txt"), b"other size").unwrap();
        std::fs::write(scratch.join("d.txt"), b"x").unwrap();
        let dir = app_path(&scratch);
        let until = std::time::Instant::now() + Duration::from_secs(20);
        let names = loop {
            let mut names: Vec<String> = super::same_size(&dir, 2, 100)
                .expect("fsd can't say")
                .into_iter()
                .map(|e| e.name)
                .collect();
            names.sort();
            if names.len() >= 2 || std::time::Instant::now() > until {
                break names;
            }
            std::thread::sleep(Duration::from_millis(200));
        };
        let _ = std::fs::remove_dir_all(&scratch);
        assert_eq!(names, ["a.txt", "b.txt"]);
    }

    /// Saving a search as a file list against a running fsd, then reading the list back:
    /// FERRY_FSD_TEXT=<part of a name> cargo test --lib --features fsd fsd::tests::save_efu_live -- --ignored --nocapture
    #[test]
    #[ignore]
    fn save_efu_live() {
        let text = std::env::var("FERRY_FSD_TEXT").unwrap_or_else(|_| "readme".into());
        let file = std::env::temp_dir().join(format!("ferry-efu-{}.efu", std::process::id()));
        let n = save_efu(&text, &file).unwrap();
        let list = fs_protocol::efu::parse(&std::fs::read_to_string(&file).unwrap()).unwrap();
        let _ = std::fs::remove_file(&file);
        println!("{n} written, {} read back", list.entries.len());
        assert_eq!(list.entries.len() as u64, n);
        assert_eq!(list.skipped, 0);
        assert!(!file.with_extension("efu.part").exists());
    }

    /// The palette's `:` against a running fsd:
    /// FERRY_FSD_TEXT=<part of a name> cargo test --lib fsd::tests::find_live -- --ignored --nocapture
    #[test]
    #[ignore]
    fn find_live() {
        match find(
            &std::env::var("FERRY_FSD_TEXT").unwrap_or_else(|_| "readme".into()),
            0,
            20,
        ) {
            Ok(found) => found
                .entries
                .iter()
                .for_each(|e| println!("found {}{}", e.path, if e.dir { "/" } else { "" })),
            Err(e) => println!("no: {e}"),
        }
    }

    /// Ferry against a real fsd: builds the workspace's fsd (as the bundle does, in
    /// `target/ferry-fsd`), or takes FERRY_FSD_EXE (the bundle's, say), runs it on a scratch
    /// folder at its own socket or pipe, and finds, lists the index and follows a change through
    /// Ferry's client. Then stops it.
    /// cargo test -p ferry-core --features fsd fsd::tests::with_a_real_fsd -- --ignored --nocapture
    #[test]
    #[ignore = "builds and runs fsd"]
    fn with_a_real_fsd() {
        use std::process::{Command, Stdio};
        use std::time::Instant;

        let exe = match std::env::var_os("FERRY_FSD_EXE") {
            Some(exe) => std::path::PathBuf::from(exe),
            None => {
                let ws = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
                let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
                let built = Command::new(cargo)
                    .current_dir(&ws)
                    .args([
                        "build",
                        "--locked",
                        "--quiet",
                        "-p",
                        "fs-daemon",
                        "--bin",
                        "fsd",
                    ])
                    .args(["--no-default-features", "--features", "ipc"])
                    .arg("--target-dir")
                    .arg(ws.join("target/ferry-fsd"))
                    .status()
                    .expect("cargo");
                assert!(built.success(), "fsd didn't build");
                ws.join("target/ferry-fsd/debug")
                    .join(format!("fsd{}", std::env::consts::EXE_SUFFIX))
            }
        };

        let scratch = tempfile::tempdir().unwrap();
        let root = scratch.path().join("files");
        std::fs::create_dir_all(root.join("inner")).unwrap();
        let root = root.canonicalize().unwrap();
        std::fs::write(root.join("ferry-real-fsd-a.txt"), "a").unwrap();
        std::fs::write(root.join("inner/ferry-real-fsd-b.md"), "bb").unwrap();

        #[cfg(windows)]
        let ipc = std::path::PathBuf::from(format!(r"\\.\pipe\ferry-test-{}", std::process::id()));
        #[cfg(not(windows))]
        let ipc = scratch.path().join("fsd.sock");
        // TOML literal strings: Windows paths keep their backslashes.
        let lit = |p: &Path| format!("'{}'", p.display());
        let config = scratch.path().join("config.toml");
        std::fs::write(
            &config,
            format!(
                "watch_paths = [{root}]\ndata_dir = {data}\nlog_dir = {logs}\n\n\
                 [exclusions]\npath_patterns = []\n\n[archive_index]\nenabled = false\n\n\
                 [api]\nrest_enabled = false\ngrpc_enabled = false\nipc_path = {ipc}\n",
                root = lit(&root),
                data = lit(&scratch.path().join("index")),
                logs = lit(&scratch.path().join("logs")),
                ipc = lit(&ipc),
            ),
        )
        .unwrap();
        // SAFETY: this test runs alone (it is ignored, and named to run), and nothing of its own
        // reads the environment yet.
        unsafe { std::env::set_var("FERRY_FSD_IPC", &ipc) };

        /// Stops fsd however the test ends: cleanly first, as it saves its index.
        struct Running(std::process::Child, std::path::PathBuf, std::path::PathBuf);
        impl Drop for Running {
            fn drop(&mut self) {
                let _ = Command::new(&self.1)
                    .arg("-c")
                    .arg(&self.2)
                    .args(["stop", "--wait", "20"])
                    .status();
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }
        let log = std::fs::File::create(scratch.path().join("fsd-out.txt")).unwrap();
        let child = Command::new(&exe)
            .arg("-c")
            .arg(&config)
            .arg("daemon")
            .stdout(Stdio::from(log.try_clone().unwrap()))
            .stderr(Stdio::from(log))
            .spawn()
            .expect("fsd");
        let mut fsd = Running(child, exe.clone(), config.clone());

        // Until it has crawled: `find` says it isn't running, then that it's still indexing.
        let wait = |what: &str, done: &dyn Fn() -> bool| {
            let start = Instant::now();
            while !done() {
                assert!(
                    start.elapsed() < Duration::from_secs(60),
                    "fsd didn't {what} in a minute; its output: {}",
                    std::fs::read_to_string(scratch.path().join("fsd-out.txt")).unwrap_or_default()
                );
                std::thread::sleep(Duration::from_millis(200));
            }
        };
        let names = |text: &str| -> Vec<String> {
            find(text, 0, 50)
                .map(|f| f.entries.into_iter().map(|e| e.path).collect())
                .unwrap_or_default()
        };
        wait("index the scratch folder", &|| {
            names("ferry-real-fsd").len() == 2
        });
        let mut found = names("ferry-real-fsd");
        found.sort();
        assert_eq!(
            found,
            [
                app_path(&root.join("ferry-real-fsd-a.txt")),
                app_path(&root.join("inner").join("ferry-real-fsd-b.md")),
            ]
        );
        assert_eq!(
            names("ext:md ferry-real"),
            [app_path(&root.join("inner").join("ferry-real-fsd-b.md"))]
        );

        // From a script, all of it or the first ones.
        let on = crate::scripts::On {
            dev: std::sync::Arc::new(crate::device::Device::new(Box::new(crate::local::Local))),
            dir: app_path(&root),
            items: vec![],
            searched: None,
        };
        let lua = scratch.path().join("search.lua");
        std::fs::write(
            &lua,
            "local f, all = ferry.search('ext:txt ferry-real')\n\
             print(#f, all, f[1].name, f[1].size)\n\
             print(select(2, ferry.search('ferry-real', {max = 1})))\n\
             print(pcall(ferry.search, '<'))",
        )
        .unwrap();
        let ask: crate::scripts::Asker = std::sync::Arc::new(|_, _, _| Ok(None));
        let r = crate::scripts::run_file(&on, &app_path(&lua), None, false, &|_| {}, ask).unwrap();
        assert_eq!(r.error, None);
        assert_eq!(r.output[..2], ["1\ttrue\tferry-real-fsd-a.txt\t1", "false"]);
        println!("a search fsd can't read: {}", r.output[2]);

        let index = index().unwrap().expect("fsd is running");
        assert!(index.crawled);
        assert_eq!(index.roots, [app_path(&root)]);
        // The root, its folder and the two files, at least.
        assert!(index.entries >= 4, "{} entries", index.entries);

        // Every row a page at a time, in the index's order, and the rows a query wants.
        let mut rows = rows::Rows::connect().unwrap();
        let (mut all, mut from) = (vec![], Some(0));
        while let Some(at) = from {
            let (page, next) = rows.page("", at, 1).unwrap();
            assert!(page.len() <= 1);
            all.extend(page);
            from = next;
        }
        assert!(
            all.len() as u64 >= index.entries.min(4),
            "{} rows",
            all.len()
        );
        let b = all
            .iter()
            .find(|r| r.name == "ferry-real-fsd-b.md")
            .expect("b among every row");
        assert_eq!(
            (b.size, b.dir, b.extension.as_deref()),
            (2, false, Some("md"))
        );
        assert_eq!(
            b.path,
            app_path(&root.join("inner").join("ferry-real-fsd-b.md"))
        );
        let q = rows::query(&[
            rows::Cond::Folder(app_path(&root.join("inner"))),
            rows::Cond::Kind("file".into()),
        ]);
        let (inner, next) = rows.page(&q, 0, 100).unwrap();
        assert_eq!(next, None);
        assert_eq!(
            inner.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(),
            ["ferry-real-fsd-b.md"]
        );
        assert!(rows.page("sort:name", 0, 10).is_err());
        assert!(rows.stats().unwrap().iter().any(|s| s.0 == "files"));

        // Index again: fsd takes it, and its index answers as before meanwhile and after.
        assert!(reindex().unwrap(), "fsd didn't take the reindex");
        wait("answer while indexing again", &|| {
            names("ferry-real-fsd").len() == 2
        });

        // A file made now: fsd's watcher passes it on, to `follow` and to the index.
        let (tx, rx) = std::sync::mpsc::channel();
        follow(move |dirs| {
            let _ = tx.send(dirs);
        });
        std::thread::sleep(Duration::from_secs(1));
        std::fs::write(root.join("ferry-real-fsd-new.txt"), "new").unwrap();
        let root_app = app_path(&root);
        let start = Instant::now();
        loop {
            let left = Duration::from_secs(60).saturating_sub(start.elapsed());
            let dirs = rx
                .recv_timeout(left)
                .expect("follow heard no change in a minute");
            // Empty means every folder may have changed.
            if dirs.is_empty() || dirs.contains(&root_app) {
                break;
            }
        }
        wait("index the new file", &|| {
            names("ferry-real-fsd-new").len() == 1
        });

        // The folder is compared with the index as it's shown; nothing differs once it's applied.
        std::fs::write(root.join("inner/ferry-real-fsd-shown.txt"), "shown").unwrap();
        let shown = [app_path(&root), app_path(&root.join("inner"))];
        assert!(check_folders(&shown).unwrap().is_some());
        wait("index the shown folder's file", &|| {
            names("ferry-real-fsd-shown").len() == 1
        });
        wait("have nothing left that differs", &|| {
            check_folders(&shown) == Ok(Some(0))
        });
        let outside = app_path(scratch.path());
        assert_eq!(check_folders(&[outside]), Ok(Some(0)));

        // Another on the same index says why it doesn't start, and leaves the first running.
        let second = Command::new(&exe)
            .arg("-c")
            .arg(&config)
            .arg("daemon")
            .output()
            .unwrap();
        assert!(!second.status.success());
        let said = String::from_utf8_lossy(&second.stderr);
        assert!(said.contains("already running"), "{said}");
        assert_eq!(names("ferry-real-fsd-new").len(), 1);

        // `fsd stop` finds it even when its PID file doesn't name it.
        #[cfg(unix)]
        std::fs::write(scratch.path().join("index/fs.pid"), "").unwrap();
        let stopped = Command::new(&exe)
            .arg("-c")
            .arg(&config)
            .args(["stop", "--wait", "20"])
            .status()
            .unwrap();
        assert!(stopped.success());
        assert!(fsd.0.wait().unwrap().success());
    }
}
