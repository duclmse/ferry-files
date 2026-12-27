//! gRPC's web downloads (`StartDownload`, `WatchDownloads`, `CancelDownload`): files fsd gets
//! from web addresses itself. A download belongs to fsd, not to the call that asked for it or the
//! server that call came through. Off unless `api.web_downloads` is set in the config file.

// tonic's handlers return `Status` itself; boxing it here would only be unboxed again.
#![allow(clippy::result_large_err)]

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use sha2::Digest as _;
use tokio::sync::{OwnedSemaphorePermit, RwLock, Semaphore, mpsc, oneshot, watch};
use tokio_stream::wrappers::ReceiverStream;
use tokio_util::sync::CancellationToken;
use tonic::{Request, Response, Status};

use super::auth::{Caller, grpc_caller, grpc_may_change};
use super::files;
use super::grpc::FileSearchService;
use super::grpc::proto::download::State;
use super::grpc::proto::{Done, Download, DownloadId, DownloadRequest, WatchDownloadsRequest};
use super::grpc_files::{Chunks, Target, write_into};
use crate::config::Config;

pub mod address;
mod get;

#[cfg(test)]
#[path = "web/tests.rs"]
mod tests;

type Result<T> = std::result::Result<T, Status>;

/// Downloads running at once, and waiting for their turn.
const AT_ONCE: usize = 3;
const WAITING: usize = 100;
/// Ended downloads still listed, so a client that comes back sees how its own went.
const ENDED: usize = 100;
/// How often a download's progress is told, and its limits looked at.
const TICK: Duration = Duration::from_millis(250);
const PIECE: usize = 128 * 1024;
const GB: u64 = 1_000_000_000;

const OFF: &str = "downloading from web addresses is off on this computer: to turn it on, stop \
                   fsd, set web_downloads = true under [api] in its config file, and start it";

/// Every download of this fsd. One for its whole run: the gRPC server comes and goes with its
/// settings.
pub struct Downloads {
    config: Arc<RwLock<Config>>,
    list: Mutex<Vec<Entry>>,
    /// The highest `Entry::revision`.
    revision: watch::Sender<u64>,
    slots: Arc<Semaphore>,
    net: get::Net,
    /// fsd's own: its end cancels them all.
    stop: CancellationToken,
}

struct Entry {
    download: Download,
    /// The sign-in that asked for it; None for the token and fsd's own user.
    owner: Option<String>,
    cancel: CancellationToken,
    /// Which change of the list touched it last.
    revision: u64,
}

fn ended(d: &Download) -> bool {
    !matches!(d.state(), State::Waiting | State::Running)
}

/// The sign-in whose downloads `caller` sees; None for all of them.
fn only(caller: &Caller) -> Option<String> {
    match caller {
        Caller::User(login) => Some(login.name.clone()),
        Caller::Token | Caller::Account(_) | Caller::Anonymous => None,
    }
}

impl Entry {
    fn seen_by(&self, only: &Option<String>) -> bool {
        only.is_none() || self.owner == *only
    }
}

/// What a download was asked for, checked.
struct Asked {
    id: String,
    url: url::Url,
    folder: PathBuf,
    /// Empty: the server's.
    name: String,
    sha256: Option<String>,
    cancel: CancellationToken,
}

/// What's known of a file once its server answers.
struct Head {
    name: String,
    size: Option<u64>,
}

impl Downloads {
    pub fn new(config: Arc<RwLock<Config>>, stop: CancellationToken) -> Arc<Self> {
        Self::with_net(config, stop, get::Net::default())
    }

    fn with_net(config: Arc<RwLock<Config>>, stop: CancellationToken, net: get::Net) -> Arc<Self> {
        Arc::new(Downloads {
            config,
            list: Mutex::new(Vec::new()),
            revision: watch::Sender::new(0),
            slots: Arc::new(Semaphore::new(AT_ONCE)),
            net,
            stop,
        })
    }

    fn list(&self) -> MutexGuard<'_, Vec<Entry>> {
        self.list.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Changes download `id`, and tells who watches.
    fn change(&self, id: &str, change: impl FnOnce(&mut Download)) {
        let mut list = self.list();
        let next = *self.revision.borrow() + 1;
        let Some(e) = list.iter_mut().find(|e| e.download.id == id) else {
            return;
        };
        change(&mut e.download);
        e.revision = next;
        self.revision.send_replace(next);
    }

    async fn start(
        self: &Arc<Self>,
        req: DownloadRequest,
        owner: Option<String>,
    ) -> Result<Download> {
        if !self.config.read().await.api.web_downloads {
            return Err(Status::failed_precondition(OFF));
        }
        let url = address::parse(&req.url).map_err(Status::invalid_argument)?;
        let name = req.name.trim().to_owned();
        if !name.is_empty() && address::clean(&name).as_deref() != Some(&*name) {
            return Err(Status::invalid_argument(format!(
                "a download can't be named {name:?}"
            )));
        }
        let sha256 = req.sha256.trim().to_ascii_lowercase();
        if !sha256.is_empty()
            && (sha256.len() != 64 || !sha256.bytes().all(|b| b.is_ascii_hexdigit()))
        {
            return Err(Status::invalid_argument(
                "a SHA-256 is 64 digits and letters from a to f",
            ));
        }
        // Named as far as it's known: the server may name it otherwise.
        let shown = match &*name {
            "" => address::file_name(None, &url),
            name => name.to_owned(),
        };
        let target = Target::download(&self.config, &req.folder, &shown).await?;
        let cancel = self.stop.child_token();
        let download = Download {
            id: uuid::Uuid::new_v4().to_string(),
            path: target.path().to_string_lossy().into_owned(),
            host: url.host_str().unwrap_or_default().to_owned(),
            state: State::Waiting.into(),
            ..Default::default()
        };
        {
            let mut list = self.list();
            let waiting = |e: &&Entry| e.download.state() == State::Waiting;
            if list.iter().filter(waiting).count() >= WAITING {
                return Err(Status::resource_exhausted(format!(
                    "{WAITING} downloads are waiting already"
                )));
            }
            let mut over = list
                .iter()
                .filter(|e| ended(&e.download))
                .count()
                .saturating_sub(ENDED);
            list.retain(|e| {
                let drop = over > 0 && ended(&e.download);
                over -= usize::from(drop);
                !drop
            });
            let next = *self.revision.borrow() + 1;
            list.push(Entry {
                download: download.clone(),
                owner,
                cancel: cancel.clone(),
                revision: next,
            });
            self.revision.send_replace(next);
        }
        // Without the query, which may hold a key.
        tracing::info!(
            "download of {}{} to {} asked for",
            download.host,
            url.path(),
            req.folder
        );
        let asked = Asked {
            id: download.id.clone(),
            url,
            folder: PathBuf::from(&req.folder),
            name,
            sha256: Some(sha256).filter(|s| !s.is_empty()),
            cancel,
        };
        tokio::spawn(Arc::clone(self).run(asked));
        Ok(download)
    }

    async fn run(self: Arc<Self>, asked: Asked) {
        let (id, cancel) = (asked.id.clone(), asked.cancel.clone());
        let host = asked.url.host_str().unwrap_or_default().to_owned();
        let ended = self.download(asked).await;
        match &ended {
            Ok(info) => tracing::info!("downloaded {} from {host}", info.path),
            Err(_) if cancel.is_cancelled() => tracing::info!("download from {host} cancelled"),
            Err(e) => tracing::warn!("download from {host} failed: {}", e.message()),
        }
        self.change(&id, |d| match ended {
            Ok(info) => {
                d.path = info.path;
                d.done = info.size;
                d.total = info.size;
                d.set_state(State::Finished);
            }
            Err(_) if cancel.is_cancelled() => d.set_state(State::Cancelled),
            Err(e) => {
                d.error = e.message().to_owned();
                d.set_state(State::Failed);
            }
        });
    }

    async fn download(self: &Arc<Self>, asked: Asked) -> Result<super::grpc::proto::FileInfo> {
        let cancel = asked.cancel.clone();
        let cancelled = || Status::cancelled("cancelled");
        let slot = tokio::select! {
            biased;
            _ = cancel.cancelled() => return Err(cancelled()),
            slot = Arc::clone(&self.slots).acquire_owned() => {
                slot.map_err(|_| cancelled())?
            }
        };
        let (id, folder) = (asked.id.clone(), asked.folder.clone());
        self.change(&id, |d| d.set_state(State::Running));
        let (told, head) = oneshot::channel();
        let (tx, rx) = mpsc::channel(4);
        let downloads = Arc::clone(self);
        // Not `spawn_blocking`: the runtime waits for those as fsd stops, and this may be waiting
        // a minute for its server.
        std::thread::Builder::new()
            .name("web-download".into())
            .spawn(move || downloads.fetch(asked, slot, told, tx))
            .map_err(|e| Status::internal(format!("can't start the download: {e}")))?;
        let head = tokio::select! {
            biased;
            _ = cancel.cancelled() => return Err(cancelled()),
            head = head => head.map_err(|_| Status::internal("the download ended early"))??,
        };
        let target = Target::download(&self.config, &folder.to_string_lossy(), &head.name).await?;
        self.change(&id, |d| {
            d.path = target.path().to_string_lossy().into_owned();
            d.total = head.size.unwrap_or(0);
        });
        let records = records(&self.config.read().await.data_dir);
        let record = records.join(&id);
        if let Err(e) = record_part(&records, &record, target.part()).await {
            tracing::warn!("can't record a download's unfinished file: {e}");
        }
        let mut pieces = Pieces { rx, cancel };
        let written = write_into(&target, Vec::new(), &mut pieces, head.size).await;
        let _ = tokio::fs::remove_file(&record).await;
        written
    }

    /// The part on a blocking thread: asks for the file, tells its name and size, then sends its
    /// bytes. `_slot` is held here, so a cancelled download that's still stuck on its server
    /// counts until it's let go.
    fn fetch(
        &self,
        asked: Asked,
        _slot: OwnedSemaphorePermit,
        told: oneshot::Sender<Result<Head>>,
        tx: mpsc::Sender<Result<Option<Vec<u8>>>>,
    ) {
        let coming = get::open(asked.url.clone(), &self.net)
            .map_err(Status::unavailable)
            .and_then(|c| self.within_limits(&asked.folder, 0, c.size).map(|()| c));
        let mut coming = match coming {
            Ok(c) => c,
            Err(e) => {
                let _ = told.send(Err(e));
                return;
            }
        };
        let name = match &*asked.name {
            "" => address::file_name(coming.disposition.as_deref(), &coming.url),
            name => name.to_owned(),
        };
        let head = Head {
            name,
            size: coming.size,
        };
        if told.send(Ok(head)).is_err() {
            return;
        }
        let end = self.pour(&asked, &mut coming, &tx);
        // The end is told apart from this thread's own failure, which only closes the channel.
        let _ = tx.blocking_send(end.map(|()| None));
    }

    fn pour(
        &self,
        asked: &Asked,
        coming: &mut get::Coming,
        tx: &mpsc::Sender<Result<Option<Vec<u8>>>>,
    ) -> Result<()> {
        let mut hash = asked.sha256.as_ref().map(|_| sha2::Sha256::new());
        let mut done = 0u64;
        let mut looked = Instant::now();
        let most = self.most();
        loop {
            let mut piece = vec![0; PIECE];
            let n = match coming.body.read(&mut piece) {
                Ok(n) => n,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(Status::unavailable(get::broke(&e))),
            };
            if n == 0 {
                break;
            }
            piece.truncate(n);
            done += n as u64;
            if done > most {
                return Err(too_large(most));
            }
            if looked.elapsed() >= TICK {
                looked = Instant::now();
                self.within_limits(&asked.folder, done, coming.size)?;
                self.change(&asked.id, |d| d.done = done);
            }
            if let Some(h) = &mut hash {
                h.update(&piece);
            }
            if tx.blocking_send(Ok(Some(piece))).is_err() {
                // Nobody writes it any more: cancelled, or the disk failed, which is told there.
                return Err(Status::cancelled("cancelled"));
            }
        }
        if let (Some(hash), Some(want)) = (hash, &asked.sha256) {
            let got: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
            if got != *want {
                return Err(Status::data_loss(format!(
                    "the file isn't the one expected: its SHA-256 is {got}"
                )));
            }
        }
        Ok(())
    }

    fn most(&self) -> u64 {
        let gb = self.config.blocking_read().api.web_download_max_gb;
        gb.saturating_mul(GB)
    }

    /// Whether a download that has `done` bytes of `size` may go on.
    fn within_limits(&self, folder: &Path, done: u64, size: Option<u64>) -> Result<()> {
        if !self.config.blocking_read().api.web_downloads {
            return Err(Status::failed_precondition(OFF));
        }
        let most = self.most();
        if size.unwrap_or(done) > most {
            return Err(too_large(most));
        }
        // Unknown: the write itself says when the disk is full.
        let Some((free, total)) = files::drives::space_at(folder) else {
            return Ok(());
        };
        let keep = kept_free(total);
        if free.saturating_sub(size.unwrap_or(0).saturating_sub(done)) < keep {
            return Err(Status::resource_exhausted(format!(
                "not enough room: {:.1} GB of that disk is kept free",
                keep as f64 / GB as f64
            )));
        }
        Ok(())
    }

    fn cancel(&self, id: &str, only: &Option<String>) -> Result<()> {
        let list = self.list();
        let e = list
            .iter()
            .find(|e| e.download.id == id && e.seen_by(only))
            .ok_or_else(|| Status::not_found("no such download"))?;
        e.cancel.cancel();
        Ok(())
    }

    /// The downloads `only` sees, then each as it changes, until `stop`.
    fn watch(
        self: &Arc<Self>,
        only: Option<String>,
        stop: CancellationToken,
    ) -> ReceiverStream<Result<Download>> {
        let (tx, out) = mpsc::channel(16);
        let downloads = Arc::clone(self);
        tokio::spawn(async move {
            let mut changes = downloads.revision.subscribe();
            let mut seen = 0;
            let going = async {
                loop {
                    let new: Vec<Download> = {
                        let list = downloads.list();
                        let upto = *changes.borrow_and_update();
                        let new = list
                            .iter()
                            .filter(|e| e.revision > seen && e.seen_by(&only))
                            .map(|e| e.download.clone())
                            .collect();
                        seen = upto;
                        new
                    };
                    for d in new {
                        if tx.send(Ok(d)).await.is_err() {
                            return;
                        }
                    }
                    // What changes meanwhile is told once, as it is then.
                    tokio::time::sleep(TICK).await;
                    if changes.changed().await.is_err() {
                        return;
                    }
                }
            };
            tokio::select! {
                _ = stop.cancelled() => {}
                _ = tx.closed() => {}
                _ = going => {}
            }
        });
        ReceiverStream::new(out)
    }
}

fn too_large(most: u64) -> Status {
    Status::resource_exhausted(format!(
        "the file is larger than {} GB, the most this computer downloads \
         (api.web_download_max_gb)",
        most / GB
    ))
}

/// What a download leaves free on a disk of `total` bytes.
fn kept_free(total: u64) -> u64 {
    GB.max(total / 20)
}

/// A download's bytes from its thread, until it's cancelled.
struct Pieces {
    rx: mpsc::Receiver<Result<Option<Vec<u8>>>>,
    cancel: CancellationToken,
}

impl Chunks for Pieces {
    async fn next_chunk(&mut self) -> Result<Option<Vec<u8>>> {
        tokio::select! {
            biased;
            _ = self.cancel.cancelled() => Err(Status::cancelled("cancelled")),
            piece = self.rx.recv() => {
                piece.unwrap_or_else(|| Err(Status::internal("the download ended early")))
            }
        }
    }
}

/// Where each running download's unfinished file is written down, for the next start to remove
/// what this run leaves if it's killed.
fn records(data_dir: &Path) -> PathBuf {
    data_dir.join("web_downloads")
}

async fn record_part(records: &Path, record: &Path, part: &Path) -> std::io::Result<()> {
    tokio::fs::create_dir_all(records).await?;
    let part = part
        .to_str()
        .ok_or_else(|| std::io::Error::other("its path isn't text"))?;
    tokio::fs::write(record, part).await
}

/// Removes the unfinished files an fsd that was killed left. Blocking.
pub fn clear_unfinished(data_dir: &Path) {
    let Ok(left) = std::fs::read_dir(records(data_dir)) else {
        return;
    };
    for record in left.flatten().map(|e| e.path()) {
        let Ok(part) = std::fs::read_to_string(&record).map(PathBuf::from) else {
            continue;
        };
        let ours = part
            .file_name()
            .is_some_and(|n| n.to_string_lossy().contains(super::grpc_files::PART));
        let is_file = std::fs::symlink_metadata(&part).is_ok_and(|m| m.is_file());
        if ours && is_file {
            match std::fs::remove_file(&part) {
                Ok(()) => tracing::info!("removed the unfinished download {}", part.display()),
                Err(e) => {
                    tracing::warn!("can't remove the unfinished {}: {e}", part.display());
                    continue;
                }
            }
        } else if ours && !part.parent().is_some_and(Path::is_dir) {
            // On a disk that isn't there now: next time.
            continue;
        }
        let _ = std::fs::remove_file(&record);
    }
}

impl FileSearchService {
    /// The request and whose downloads it may see. All three calls need the right to change files.
    async fn downloader<T>(&self, request: Request<T>) -> Result<(T, Option<String>)> {
        let caller = grpc_caller(&request);
        grpc_may_change(&self.config.read().await.api, &caller)?;
        Ok((request.into_inner(), only(&caller)))
    }

    pub(super) async fn start_download_call(
        &self,
        request: Request<DownloadRequest>,
    ) -> Result<Response<Download>> {
        let (req, owner) = self.downloader(request).await?;
        self.downloads.start(req, owner).await.map(Response::new)
    }

    pub(super) async fn watch_downloads_call(
        &self,
        request: Request<WatchDownloadsRequest>,
    ) -> Result<Response<ReceiverStream<Result<Download>>>> {
        let (_, only) = self.downloader(request).await?;
        Ok(Response::new(self.downloads.watch(only, self.stop.clone())))
    }

    pub(super) async fn cancel_download_call(
        &self,
        request: Request<DownloadId>,
    ) -> Result<Response<Done>> {
        let (req, only) = self.downloader(request).await?;
        self.downloads.cancel(&req.id, &only)?;
        Ok(Response::new(Done {}))
    }
}
