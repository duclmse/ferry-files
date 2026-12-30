//! Daemon-side IPC listener.
//!
//! On Unix:   binds a `UnixListener` at `cfg.api.ipc_path`.
//! On Windows: uses a named-pipe server via `tokio::net::windows::named_pipe`.
//!
//! Each connection is handled in its own task. Requests are decoded from
//! length-prefixed postcard frames, dispatched to query/metrics helpers, and
//! the response is written back as a single length-prefixed frame.
//!
//! A daemon run as a system service (`shared`) serves every local user: the
//! socket or pipe lets them all connect, and requests that would act as the
//! daemon's own account on their behalf are refused: `Open` always, and
//! extension commands and watch path changes unless the client is an
//! administrator (`client_peer`). Searches and change notices leave out
//! what is inside other users' home folders (`super::privacy`).

use std::sync::{Arc, atomic::Ordering};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::{RwLock, watch};
use tokio_util::sync::CancellationToken;

use super::code_requests;
use crate::config::Config;
use crate::extensions::Extensions;
use crate::indexer::crawler::{IndexEvent, IndexMetrics};
use crate::query::{evaluator, parser};
use crate::store::{FileRecord, FileStore, tantivy_store::TantivyStore};

use fs_protocol::ipc_protocol::{
    DecodeError, FolderSize, IpcEnvelope, IpcMessage, IpcRequest, IpcResponse, MAX_FRAME_BYTES,
    NoticeKind, RootStatus, RootsResponse, RowsResponse, SearchHitDto, SearchResponse,
    StatsResponse, decode_payload, encode_frame,
};

/// What `Info` tells a client about the daemon beyond its config: how it
/// was started and what it loaded.
#[derive(Debug, Clone, Default)]
pub struct About {
    pub config_path: std::path::PathBuf,
    /// Unix time the daemon started.
    pub started_secs: u64,
    pub extension_problems: Vec<String>,
}

// ---------------------------------------------------------------------------
// Public entry point
// ---------------------------------------------------------------------------

/// What every connection shares: the daemon's state.
#[derive(Clone)]
pub struct IpcShared {
    pub cfg: Arc<RwLock<Config>>,
    /// The index of the code folders' pieces.
    pub code: Arc<crate::code_index::CodeIndex>,
    pub store: Arc<FileStore>,
    pub tantivy: Arc<TantivyStore>,
    pub metrics: Arc<IndexMetrics>,
    pub reindex_tx: watch::Sender<bool>,
    /// The watcher's changes, applied one after another in their order.
    pub events: tokio::sync::mpsc::Sender<IndexEvent>,
    pub extensions: Arc<Extensions>,
    pub watch_list: Arc<crate::watch_list::WatchList>,
    pub tidier: Arc<crate::indexer::tidy::Tidier>,
    /// A system service's socket or pipe, open to every local user.
    pub shared: bool,
    pub about: Arc<About>,
}

impl IpcShared {
    fn conn(&self, peer: Peer, stop: &CancellationToken) -> ConnCtx {
        ConnCtx {
            cfg: Arc::clone(&self.cfg),
            store: Arc::clone(&self.store),
            tantivy: Arc::clone(&self.tantivy),
            metrics: Arc::clone(&self.metrics),
            reindex_tx: self.reindex_tx.clone(),
            events: self.events.clone(),
            extensions: Arc::clone(&self.extensions),
            watch_list: Arc::clone(&self.watch_list),
            tidier: Arc::clone(&self.tidier),
            shared: self.shared,
            about: Arc::clone(&self.about),
            code: Arc::clone(&self.code),
            code_answer: Default::default(),
            peer,
            hidden: Default::default(),
            stop: stop.clone(),
        }
    }
}

/// Runs the IPC listener on `ipc_path` until `stop` is cancelled; `ready`
/// says whether it could listen. Its connections end with it, each after
/// answering the request it is on.
pub async fn run_ipc_server(
    daemon: IpcShared,
    ipc_path: std::path::PathBuf,
    ready: tokio::sync::oneshot::Sender<Result<(), String>>,
    stop: CancellationToken,
) {
    let shared = daemon.shared;
    let shutdown = stop;
    let mut ready = Some(ready);
    let mut say = move |r: Result<(), String>| {
        if let Some(ready) = ready.take() {
            let _ = ready.send(r);
        }
    };

    #[cfg(unix)]
    {
        use tokio::net::UnixListener;

        use std::os::unix::fs::MetadataExt;

        // A socket file left by a run that ended is removed; one another daemon still answers
        // on is left alone, so that daemon keeps its clients.
        if std::os::unix::net::UnixStream::connect(&ipc_path).is_ok() {
            let e = format!(
                "another fsd is listening on {}; give this config its own api.ipc_path",
                ipc_path.display()
            );
            tracing::error!("ipc: {e}");
            say(Err(e));
            return;
        }
        let _ = std::fs::remove_file(&ipc_path);

        let listener = match UnixListener::bind(&ipc_path) {
            Ok(l) => l,
            Err(e) => {
                let e = format!("cannot listen on {}: {e}", ipc_path.display());
                tracing::error!("ipc: {e}");
                say(Err(e));
                return;
            }
        };
        // Which file is ours, so shutting down removes only that.
        let ours = std::fs::metadata(&ipc_path)
            .map(|m| (m.dev(), m.ino()))
            .ok();
        if shared {
            use std::os::unix::fs::PermissionsExt;
            // The daemon runs as root here and its umask leaves the socket
            // unwritable for others, so no user could connect.
            if let Err(e) =
                std::fs::set_permissions(&ipc_path, std::fs::Permissions::from_mode(0o666))
            {
                tracing::error!("ipc: cannot open {} to all users: {e}", ipc_path.display());
            }
        }
        tracing::info!("ipc: listening on {}", ipc_path.display());
        say(Ok(()));

        loop {
            tokio::select! {
                _ = shutdown.cancelled() => {
                    tracing::debug!("ipc server shutting down");
                    let now = std::fs::metadata(&ipc_path).map(|m| (m.dev(), m.ino())).ok();
                    if now.is_some() && now == ours {
                        let _ = std::fs::remove_file(&ipc_path);
                    }
                    break;
                }
                res = listener.accept() => {
                    match res {
                        Ok((stream, _)) => {
                            // getsockopt only; any group lookup waits
                            // for a request that needs it.
                            let peer = match stream.peer_cred() {
                                Ok(c) if shared => Peer::Unix { uid: c.uid(), gid: c.gid() },
                                _ => Peer::Unknown,
                            };
                            let ctx = daemon.conn(peer, &shutdown);
                            tokio::spawn(handle_connection(stream, ctx));
                        }
                        Err(e) => tracing::warn!("ipc: accept error: {e}"),
                    }
                }
            }
        }
    }

    #[cfg(windows)]
    {
        use tokio::net::windows::named_pipe::{PipeMode, ServerOptions};

        let pipe_name: String = ipc_path.to_string_lossy().into_owned();
        let security = if shared {
            match pipe_security::AllUsers::new() {
                Ok(s) => Some(s),
                Err(e) => {
                    let e = format!("cannot build the pipe's access list: {e}");
                    tracing::error!("ipc: {e}");
                    say(Err(e));
                    return;
                }
            }
        } else {
            None
        };
        let mut first = true;

        loop {
            let mut options = ServerOptions::new();
            options.pipe_mode(PipeMode::Byte);
            // Fails if someone else already made a pipe of this name, which
            // could otherwise answer the daemon's clients.
            options.first_pipe_instance(first && shared);
            let created = match &security {
                Some(sec) => sec.create(&options, &pipe_name),
                None => options.create(&pipe_name),
            };
            first = false;
            let server = match created {
                Ok(s) => s,
                Err(e) => {
                    let e = format!("cannot create the pipe {pipe_name}: {e}");
                    tracing::error!("ipc: {e}");
                    say(Err(e));
                    return;
                }
            };
            say(Ok(()));

            tokio::select! {
                _ = shutdown.cancelled() => {
                    tracing::debug!("ipc server shutting down");
                    break;
                }
                res = server.connect() => {
                    match res {
                        Ok(()) => {
                            let peer = if shared {
                                client_peer(&server)
                            } else {
                                Peer::Windows { elevated: false, sid: None }
                            };
                            let ctx = daemon.conn(peer, &shutdown);
                            tokio::spawn(handle_connection(server, ctx));
                        }
                        Err(e) => tracing::warn!("ipc: pipe connect error: {e}"),
                    }
                }
            }
        }
    }

    #[cfg(not(any(unix, windows)))]
    {
        let _ = (daemon, ipc_path, shutdown, shared);
        say(Err("IPC isn't supported on this platform".into()));
    }
}

// ---------------------------------------------------------------------------
// Per-connection context
// ---------------------------------------------------------------------------

struct ConnCtx {
    cfg: Arc<RwLock<Config>>,
    store: Arc<FileStore>,
    tantivy: Arc<TantivyStore>,
    metrics: Arc<IndexMetrics>,
    reindex_tx: watch::Sender<bool>,
    events: tokio::sync::mpsc::Sender<IndexEvent>,
    extensions: Arc<Extensions>,
    watch_list: Arc<crate::watch_list::WatchList>,
    tidier: Arc<crate::indexer::tidy::Tidier>,
    shared: bool,
    about: Arc<About>,
    code: Arc<crate::code_index::CodeIndex>,
    /// The rest of the last `CodeFiles` answer, while there is one.
    code_answer: tokio::sync::Mutex<Option<fs_protocol::code::CodeAnswer>>,
    /// Who the client is, for `peer_is_admin`. Looked up only for `shared`.
    peer: Peer,
    /// What the client isn't shown; worked out at its first search.
    hidden: tokio::sync::OnceCell<Arc<super::privacy::Hidden>>,
    /// The server's: the connection ends when it stops.
    stop: CancellationToken,
}

/// Who is on the other end of a connection, as far as the administrator
/// check and the privacy filter need.
#[derive(Clone)]
enum Peer {
    /// Unix peer credentials.
    #[cfg(unix)]
    Unix { uid: u32, gid: u32 },
    /// Unix: no credentials, or not a shared daemon.
    #[cfg(unix)]
    Unknown,
    /// Windows: whether the client's token is elevated, and its user SID.
    #[cfg(windows)]
    Windows { elevated: bool, sid: Option<String> },
}

// ---------------------------------------------------------------------------
// Connection handler - platform-agnostic over any AsyncRead+AsyncWrite
// ---------------------------------------------------------------------------

async fn handle_connection<S>(mut stream: S, ctx: ConnCtx)
where
    S: AsyncReadExt + AsyncWriteExt + Unpin,
{
    loop {
        // Read 4-byte LE length prefix.
        let mut len_buf = [0u8; 4];
        let read = tokio::select! {
            _ = ctx.stop.cancelled() => break,
            read = stream.read_exact(&mut len_buf) => read,
        };
        match read {
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
            Err(e) => {
                tracing::debug!("ipc: read len error: {e}");
                break;
            }
        }
        let payload_len = u32::from_le_bytes(len_buf);

        if payload_len > MAX_FRAME_BYTES {
            tracing::warn!("ipc: frame too large ({payload_len} bytes), closing");
            let err_env = IpcEnvelope::new(
                0,
                IpcMessage::Response(IpcResponse::Error {
                    code: "FRAME_TOO_LARGE".into(),
                    message: format!("frame {payload_len} exceeds max {MAX_FRAME_BYTES}"),
                }),
            );
            if let Ok(frame) = encode_frame(&err_env) {
                let _ = stream.write_all(&frame).await;
            }
            break;
        }

        // Read payload.
        let mut payload = vec![0u8; payload_len as usize];
        if let Err(e) = stream.read_exact(&mut payload).await {
            tracing::debug!("ipc: read payload error: {e}");
            break;
        }

        // Decode envelope.
        let env = match decode_payload(&payload) {
            Ok(e) => e,
            Err(e) => {
                let resp = error_response(0, decode_err_code(&e), e.to_string());
                if let Ok(frame) = encode_frame(&resp) {
                    let _ = stream.write_all(&frame).await;
                }
                continue;
            }
        };

        let request_id = env.request_id;
        if let IpcMessage::Request(IpcRequest::Subscribe { kinds }) = env.message {
            return subscribe(stream, request_id, kinds, &ctx).await;
        }
        let response_env = match env.message {
            IpcMessage::Request(req) => dispatch(req, request_id, &ctx).await,
            IpcMessage::Response(_) => error_response(
                request_id,
                "UNEXPECTED_RESPONSE",
                "server received a Response frame",
            ),
        };

        match encode_frame(&response_env) {
            Ok(frame) => {
                if let Err(e) = stream.write_all(&frame).await {
                    tracing::debug!("ipc: write error: {e}");
                    break;
                }
            }
            Err(e) => {
                tracing::warn!("ipc: encode error: {e}");
                break;
            }
        }
    }
}

/// Sends the subscriber the notices it asked for until it hangs up. What it
/// sends meanwhile is ignored: the connection is a stream now.
async fn subscribe<S>(stream: S, request_id: u128, kinds: Vec<NoticeKind>, ctx: &ConnCtx)
where
    S: AsyncReadExt + AsyncWriteExt + Unpin,
{
    let mut rx = ctx.metrics.subscribe();
    let hidden = hidden(ctx).await;
    let (mut rd, mut wr) = tokio::io::split(stream);
    let send = |message: IpcResponse| {
        encode_frame(&IpcEnvelope::new(request_id, IpcMessage::Response(message)))
    };
    let Ok(frame) = send(IpcResponse::Subscribed) else {
        return;
    };
    if wr.write_all(&frame).await.is_err() {
        return;
    }
    let mut probe = [0u8; 64];
    loop {
        tokio::select! {
            _ = ctx.stop.cancelled() => return,
            read = rd.read(&mut probe) => match read {
                Ok(0) | Err(_) => return,
                Ok(_) => {}
            },
            notice = crate::indexer::crawler::next_notice(&mut rx) => match notice {
                None => return,
                Some(n) if n.wanted(&kinds) => {
                    let Some(n) = super::privacy::notice_for(n, &hidden) else { continue };
                    let Ok(frame) = send(IpcResponse::Notice(n)) else { continue };
                    if wr.write_all(&frame).await.is_err() {
                        return;
                    }
                }
                Some(_) => {}
            },
        }
    }
}

// ---------------------------------------------------------------------------
// Request dispatch
// ---------------------------------------------------------------------------

async fn dispatch(req: IpcRequest, request_id: u128, ctx: &ConnCtx) -> IpcEnvelope {
    if let Some(why) = admins_only(&req)
        && !may_change_watch_paths(ctx.shared, ctx.shared && peer_is_admin(ctx).await)
    {
        return error_response(request_id, "NOT_ALLOWED", why);
    }
    match req {
        IpcRequest::Search {
            query,
            limit,
            offset,
        } => search_handler(request_id, query, limit, offset, ctx).await,
        IpcRequest::Stats => stats_handler(request_id, ctx),
        IpcRequest::Reindex { full } => reindex_handler(request_id, full, ctx),
        IpcRequest::Open { .. } if ctx.shared => {
            error_response(request_id, "NOT_ALLOWED", SHARED_REFUSAL)
        }
        IpcRequest::Open { path } => open_handler(request_id, path, ctx).await,
        IpcRequest::Extension { name, command } => {
            extension_handler(request_id, &name, command, &ctx.extensions).await
        }
        IpcRequest::Roots => roots_handler(request_id, ctx).await,
        // Handled by `handle_connection`, which turns the connection over.
        IpcRequest::Subscribe { .. } => error_response(
            request_id,
            "UNEXPECTED_SUBSCRIBE",
            "Subscribe is answered with a stream",
        ),
        IpcRequest::WatchAdd { path } => {
            let changed = ctx.watch_list.add(&path).await;
            watch_handler(request_id, changed, ctx).await
        }
        IpcRequest::WatchRemove { path, forget } => {
            let changed = ctx.watch_list.remove(&path, forget).await;
            watch_handler(request_id, changed, ctx).await
        }
        IpcRequest::ConfigGet { key } => {
            let got = ctx.watch_list.config().get(key.as_deref()).await;
            config_response(request_id, got.map(IpcResponse::Config))
        }
        IpcRequest::ConfigChange { change } => {
            let applied = ctx.watch_list.config().change(change).await;
            config_response(request_id, applied.map(IpcResponse::ConfigApplied))
        }
        IpcRequest::Info => info_handler(request_id, ctx).await,
        IpcRequest::Memory => memory_handler(request_id, ctx).await,
        IpcRequest::Tidy => match ctx.tidier.run().await {
            Ok(r) => IpcEnvelope::new(request_id, IpcMessage::Response(IpcResponse::Tidied(r))),
            Err(e) => error_response(request_id, "BUSY", e),
        },
        IpcRequest::SaveIndex => save_index_handler(request_id, ctx).await,
        IpcRequest::FolderSize { path } => folder_size_handler(request_id, path, ctx).await,
        IpcRequest::Changes { path, limit } => {
            let hidden = hidden(ctx).await;
            let got = ctx
                .metrics
                .changes_under(&path, limit.min(5_000) as usize, |p| hidden.shows(p));
            IpcEnvelope::new(request_id, IpcMessage::Response(IpcResponse::Changes(got)))
        }
        IpcRequest::Rows { query, from, limit } => {
            rows_handler(request_id, query, from, limit, ctx).await
        }
        IpcRequest::CheckFolder { path } => check_folder_handler(request_id, path, ctx).await,
        IpcRequest::CodeFiles {
            folder,
            all_of,
            any_of,
            hidden: hidden_too,
        } => {
            let question = crate::code_index::Question {
                folder: folder.into(),
                all_of,
                any_of,
                hidden: hidden_too,
            };
            // The last answer is gone, whatever becomes of this question.
            let mut held = ctx.code_answer.lock().await;
            *held = None;
            let code = Arc::clone(&ctx.code);
            let asked = code_requests::ask(code, question, hidden(ctx).await, &ctx.stop).await;
            let page = asked.map(|a| code_requests::first_page(a, &mut held));
            code_response(request_id, page.map(IpcResponse::CodeFiles))
        }
        IpcRequest::CodeFilesMore { from } => {
            let page = code_requests::next_page(from, &mut *ctx.code_answer.lock().await);
            code_response(request_id, page.map(IpcResponse::CodeFiles))
        }
        IpcRequest::CodeFolders => code_folders(request_id, ctx).await,
        IpcRequest::CodeAdd { path } => {
            let editor = ctx.watch_list.config();
            match crate::code_index::add(&ctx.cfg, editor, &path).await {
                Ok(_) => code_folders(request_id, ctx).await,
                Err(e) => code_error(request_id, e),
            }
        }
        IpcRequest::CodeRemove { path } => {
            let editor = ctx.watch_list.config();
            match crate::code_index::remove(&ctx.cfg, editor, &path).await {
                Ok(()) => code_folders(request_id, ctx).await,
                Err(e) => code_error(request_id, e),
            }
        }
    }
}

async fn code_folders(request_id: u128, ctx: &ConnCtx) -> IpcEnvelope {
    let listed = code_requests::folders(Arc::clone(&ctx.code), hidden(ctx).await).await;
    code_response(request_id, listed.map(IpcResponse::CodeFolders))
}

fn code_response(
    request_id: u128,
    result: Result<IpcResponse, code_requests::Refused>,
) -> IpcEnvelope {
    match result {
        Ok(response) => IpcEnvelope::new(request_id, IpcMessage::Response(response)),
        Err((code, message)) => error_response(request_id, code, message),
    }
}

fn code_error(request_id: u128, e: crate::code_index::FolderError) -> IpcEnvelope {
    use crate::code_index::FolderError;
    let code = match e {
        FolderError::Invalid(_) => "INVALID_PATH",
        FolderError::NotWatched(_) => "NOT_WATCHED",
        FolderError::Excluded(_) => "KEPT_OUT",
        FolderError::NotFound(_) => "NOT_FOUND",
        FolderError::Config(_) => "CONFIG_ERROR",
    };
    error_response(request_id, code, e.to_string())
}

/// The most entries a page of `Rows` holds, whatever is asked: a frame of
/// them stays far below `MAX_FRAME_BYTES`.
const ROWS_PAGE_MAX: u32 = 20_000;

async fn rows_handler(
    request_id: u128,
    query: String,
    from: u32,
    limit: u32,
    ctx: &ConnCtx,
) -> IpcEnvelope {
    let mut plan = if query.trim().is_empty() {
        evaluator::QueryPlan::default()
    } else {
        let macros = ctx.cfg.read().await.macros.clone();
        let expr = match parser::parse(&query, &macros) {
            Ok(e) => e,
            Err(e) => return error_response(request_id, "PARSE_ERROR", e.to_string()),
        };
        match evaluator::plan(&expr, &Default::default()) {
            Ok(p) => p,
            Err(e) => return error_response(request_id, "PLAN_ERROR", e.to_string()),
        }
    };
    plan.sql_conditions.extend(hidden(ctx).await.conditions());
    let store = Arc::clone(&ctx.store);
    let limit = limit.min(ROWS_PAGE_MAX) as usize;
    let read =
        tokio::task::spawn_blocking(move || evaluator::rows_from(&plan, &store, from, limit));
    match read.await {
        Ok(Ok((records, next))) => IpcEnvelope::new(
            request_id,
            IpcMessage::Response(IpcResponse::Rows(RowsResponse {
                hits: records.iter().map(file_record_to_dto).collect(),
                next,
            })),
        ),
        Ok(Err(e)) => error_response(request_id, "SEARCH_ERROR", e.to_string()),
        Err(e) => error_response(request_id, "SEARCH_ERROR", e.to_string()),
    }
}

/// Sums a folder from the index, naming the folders under it whose
/// contents the exclusions leave out, for the client to measure itself.
async fn folder_size_handler(request_id: u128, path: String, ctx: &ConnCtx) -> IpcEnvelope {
    if ctx.shared && !hidden(ctx).await.shows_all_under(&path) {
        return error_response(
            request_id,
            "NOT_ALLOWED",
            "That folder holds other users' home folders, which this service doesn't show you.",
        );
    }
    let engine = {
        let cfg = ctx.cfg.read().await;
        crate::indexer::exclusions::ExclusionEngine::shared(&cfg)
    };
    let engine = match engine {
        Ok(e) => e,
        Err(e) => return error_response(request_id, "internal", e.to_string()),
    };
    let store = Arc::clone(&ctx.store);
    let summed = tokio::task::spawn_blocking(move || {
        let dir = std::path::Path::new(&path);
        // A probe name stands for anything inside: patterns such as
        // `**/target/**` leave a folder in and its contents out.
        let inside_out = |d: &std::path::Path| engine.should_exclude(&d.join("x"), false);
        if inside_out(dir) {
            return FolderSize {
                skipped: vec![path],
                ..FolderSize::default()
            };
        }
        let mut t = store.0.folder_totals(&path);
        let mut skipped: Vec<String> = std::mem::take(&mut t.bare)
            .into_iter()
            .filter(|d| inside_out(std::path::Path::new(d)))
            .collect();
        for out in engine.out_under(dir) {
            let out = out.to_string_lossy().into_owned();
            // What was indexed there before fsd was kept out stays, and the
            // client measures the folder itself.
            let stale = store.0.folder_totals(&out);
            t.files = t.files.saturating_sub(stale.files);
            t.folders = t.folders.saturating_sub(stale.folders);
            t.bytes = t.bytes.saturating_sub(stale.bytes);
            skipped.push(out);
        }
        skipped.sort();
        skipped.dedup();
        FolderSize {
            files: t.files,
            folders: t.folders,
            bytes: t.bytes,
            skipped,
            indexed: t.indexed,
        }
    })
    .await;
    match summed {
        Ok(r) => IpcEnvelope::new(request_id, IpcMessage::Response(IpcResponse::FolderSize(r))),
        Err(e) => error_response(request_id, "internal", e.to_string()),
    }
}

/// Saves the memory store to its file in the data folder, which is all a
/// client can name: a shared daemon writes nowhere a user picks.
async fn save_index_handler(request_id: u128, ctx: &ConnCtx) -> IpcEnvelope {
    let data_dir = ctx.cfg.read().await.data_dir.clone();
    let store = Arc::clone(&ctx.store);
    let saved = tokio::task::spawn_blocking(move || {
        store
            .flush_to_disk(&data_dir)
            .map(|()| {
                (
                    data_dir.join(crate::store::memory_store::SNAPSHOT),
                    store.0.total_files(),
                )
            })
            .map_err(|e| ("SAVE_FAILED", e.to_string()))
    })
    .await;
    match saved {
        Ok(Ok((path, entries))) => IpcEnvelope::new(
            request_id,
            IpcMessage::Response(IpcResponse::IndexSaved {
                path: path.to_string_lossy().into_owned(),
                entries: entries.max(0) as u64,
            }),
        ),
        Ok(Err((code, message))) => error_response(request_id, code, message),
        Err(e) => error_response(request_id, "SAVE_FAILED", e.to_string()),
    }
}

async fn memory_handler(request_id: u128, ctx: &ConnCtx) -> IpcEnvelope {
    use fs_protocol::ipc_protocol::{MemoryPart, MemoryReport};
    let (store, tantivy) = (Arc::clone(&ctx.store), Arc::clone(&ctx.tantivy));
    // The store's parts are summed under its read lock: a crawl's writes
    // wait, so off the runtime's threads.
    let report = tokio::task::spawn_blocking(move || {
        let (process_bytes, peak_bytes) = crate::process_memory::process_memory();
        let mut r = MemoryReport {
            process_bytes,
            peak_bytes,
            ..MemoryReport::default()
        };
        let (parts, live, dead, wide) = store.0.memory_report();
        r.store = "memory".into();
        r.entries = live as u64;
        r.dead_entries = dead as u64;
        r.wide_entries = wide as u64;
        r.parts = parts
            .into_iter()
            .map(|p| MemoryPart {
                name: p.name.to_owned(),
                used_bytes: p.used as u64,
                held_bytes: p.held as u64,
            })
            .collect();
        if let Ok((docs, unseen, dirty)) = tantivy.memory_report() {
            r.fulltext_docs = docs;
            r.fulltext_unseen = unseen as u64;
            r.fulltext_dirty = dirty;
        }
        r
    })
    .await;
    match report {
        Ok(r) => IpcEnvelope::new(request_id, IpcMessage::Response(IpcResponse::Memory(r))),
        Err(e) => error_response(request_id, "internal", e.to_string()),
    }
}

async fn info_handler(request_id: u128, ctx: &ConnCtx) -> IpcEnvelope {
    let (data_dir, log_dir, ipc_path, kept_out) = {
        let cfg = ctx.cfg.read().await;
        (
            cfg.data_dir.clone(),
            cfg.log_dir.clone(),
            cfg.api.ipc_path.clone(),
            crate::indexer::exclusions::kept_out_under(&cfg),
        )
    };
    let shown = |p: &std::path::Path| p.to_string_lossy().into_owned();
    let info = fs_protocol::ipc_protocol::DaemonInfo {
        pid: std::process::id(),
        version: crate::VERSION.to_owned(),
        protocol: fs_protocol::ipc_protocol::PROTOCOL_VERSION,
        config_path: shown(&ctx.about.config_path),
        data_dir: shown(&data_dir),
        log_dir: shown(&log_dir),
        ipc_path: shown(&ipc_path),
        store_mode: "memory".into(),
        started_secs: ctx.about.started_secs,
        system_service: ctx.shared,
        extensions: ctx.extensions.iter().map(|e| e.name().to_owned()).collect(),
        extension_problems: ctx.about.extension_problems.clone(),
        full_disk_access: crate::indexer::exclusions::has_full_disk_access(),
        kept_out: kept_out.iter().map(|p| shown(p)).collect(),
    };
    IpcEnvelope::new(request_id, IpcMessage::Response(IpcResponse::Info(info)))
}

fn config_response(
    request_id: u128,
    answer: Result<IpcResponse, crate::config_edit::ConfigError>,
) -> IpcEnvelope {
    use crate::config_edit::ConfigError;
    match answer {
        Ok(r) => IpcEnvelope::new(request_id, IpcMessage::Response(r)),
        Err(e) => {
            let code = match e {
                ConfigError::Invalid(_) => "INVALID_CONFIG",
                ConfigError::NotFound(_) => "NOT_FOUND",
                ConfigError::Refused(_) => "NOT_ALLOWED",
                ConfigError::Io(_) => "CONFIG_ERROR",
            };
            error_response(request_id, code, e.to_string())
        }
    }
}

const SHARED_REFUSAL: &str = "fsd runs as a system service for all users, so it does not open files for a client; open the file yourself";

const SHARED_EXTENSION_REFUSAL: &str = "fsd runs as a system service for all users, so only an administrator runs its extensions' commands over IPC (root or api.admin_group on Unix, an elevated prompt on Windows)";

const SHARED_CONFIG_REFUSAL: &str = "fsd runs as a system service for all users, so only an administrator reads or changes its config over IPC (root or api.admin_group on Unix, an elevated prompt on Windows); or use REST or gRPC with the token";

const SHARED_TIDY_REFUSAL: &str = "fsd runs as a system service for all users, so only an administrator tidies its index over IPC (root or api.admin_group on Unix, an elevated prompt on Windows)";

const SHARED_CODE_REFUSAL: &str = "fsd runs as a system service for all users, so only an administrator changes its code folders over IPC (root or api.admin_group on Unix, an elevated prompt on Windows); or edit [code] folders in its config file";
const SHARED_WATCH_REFUSAL: &str = "fsd runs as a system service for all users, so only an administrator changes its watch paths over IPC (root or api.admin_group on Unix, an elevated prompt on Windows); or edit its config file, or use REST or gRPC with the token";

/// What a shared daemon says to anyone but an administrator asking `req`; None when everyone may.
fn admins_only(req: &IpcRequest) -> Option<&'static str> {
    match req {
        // The daemon's account may read folders the client cannot, and the
        // index would then show their names to every user.
        IpcRequest::WatchAdd { .. } | IpcRequest::WatchRemove { .. } => Some(SHARED_WATCH_REFUSAL),
        // The config may hold passwords (archive and extension settings), and
        // a change acts as the daemon's account; the same rule as watch paths.
        IpcRequest::ConfigGet { .. } | IpcRequest::ConfigChange { .. } => {
            Some(SHARED_CONFIG_REFUSAL)
        }
        // Tidying drops entries every user's searches see, as removing a watch
        // path with `forget` does: the same rule.
        IpcRequest::Tidy => Some(SHARED_TIDY_REFUSAL),
        // An extension acts as the daemon's account too (Ferry's rules run scripts as it): only
        // an administrator, who could change the config to the same end, asks a shared daemon's.
        IpcRequest::Extension { .. } => Some(SHARED_EXTENSION_REFUSAL),
        // A code folder has the daemon read its files' text: the same rule as watch paths.
        IpcRequest::CodeAdd { .. } | IpcRequest::CodeRemove { .. } => Some(SHARED_CODE_REFUSAL),
        _ => None,
    }
}

/// Changing the watch paths makes the daemon's account read what it may
/// read and show its names to every user, so a shared daemon takes it only
/// from an administrator. Decided per request.
fn may_change_watch_paths(shared: bool, admin: bool) -> bool {
    !shared || admin
}

/// Whether the client is an administrator: root or a member of
/// `api.admin_group` on Unix, an elevated token on Windows.
async fn peer_is_admin(ctx: &ConnCtx) -> bool {
    match ctx.peer {
        #[cfg(unix)]
        Peer::Unix { uid: 0, .. } => true,
        #[cfg(unix)]
        Peer::Unix { uid, gid } => {
            let Some(group) = ctx.cfg.read().await.api.admin_group.clone() else {
                return false;
            };
            // getgrnam and getpwuid may ask a directory service over the
            // network, so they stay off the runtime's threads.
            tokio::task::spawn_blocking(move || super::privacy::in_group(uid, gid, &group))
                .await
                .unwrap_or(false)
        }
        #[cfg(unix)]
        Peer::Unknown => false,
        #[cfg(windows)]
        Peer::Windows { elevated, .. } => elevated,
    }
}

/// What this client isn't shown: nothing unless the daemon is shared, and
/// then nothing for an administrator or the daemon's own account; for
/// anyone else, the other users' home folders.
async fn hidden(ctx: &ConnCtx) -> Arc<super::privacy::Hidden> {
    use super::privacy::Hidden;
    ctx.hidden
        .get_or_init(|| async {
            if !ctx.shared || peer_is_admin(ctx).await {
                return Arc::new(Hidden::none());
            }
            let home = match &ctx.peer {
                #[cfg(unix)]
                &Peer::Unix { uid, .. } => {
                    if super::privacy::is_own_uid(uid) {
                        return Arc::new(Hidden::none());
                    }
                    // getpwuid may ask a directory service over the network.
                    tokio::task::spawn_blocking(move || super::privacy::home_of_uid(uid))
                        .await
                        .ok()
                        .flatten()
                }
                #[cfg(unix)]
                Peer::Unknown => None,
                #[cfg(windows)]
                Peer::Windows { sid, .. } => {
                    let Some(sid) = sid.clone() else {
                        return Arc::new(Hidden::for_home(None));
                    };
                    if super::privacy::win::own_sid().as_ref() == Some(&sid) {
                        return Arc::new(Hidden::none());
                    }
                    tokio::task::spawn_blocking(move || super::privacy::win::profile_of(&sid))
                        .await
                        .ok()
                        .flatten()
                }
            };
            Arc::new(Hidden::for_home(home.as_deref()))
        })
        .await
        .clone()
}

/// The client's user, and whether its token is elevated: an administrator
/// who confirmed UAC, or SYSTEM. A filtered administrator token is not
/// elevated. Neither is known when the token can't be read.
#[cfg(windows)]
fn client_peer(pipe: &tokio::net::windows::named_pipe::NamedPipeServer) -> Peer {
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::Security::{
        GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation,
    };
    use windows::Win32::System::Pipes::GetNamedPipeClientProcessId;
    use windows::Win32::System::Threading::{
        OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    // SAFETY: the pipe handle is valid while `pipe` lives; the process and
    // token handles are closed before returning; `elevation` is the size
    // passed.
    let unknown = Peer::Windows {
        elevated: false,
        sid: None,
    };
    unsafe {
        let mut pid = 0u32;
        if GetNamedPipeClientProcessId(HANDLE(pipe.as_raw_handle()), &mut pid).is_err() {
            return unknown;
        }
        let Ok(process) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return unknown;
        };
        let mut token = HANDLE::default();
        let opened = OpenProcessToken(process, TOKEN_QUERY, &mut token);
        let _ = CloseHandle(process);
        if opened.is_err() {
            return unknown;
        }
        let mut elevation = TOKEN_ELEVATION::default();
        let mut len = 0u32;
        let read = GetTokenInformation(
            token,
            TokenElevation,
            Some(&mut elevation as *mut TOKEN_ELEVATION as *mut std::ffi::c_void),
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut len,
        );
        let sid = super::privacy::win::token_sid(token);
        let _ = CloseHandle(token);
        Peer::Windows {
            elevated: read.is_ok() && elevation.TokenIsElevated != 0,
            sid,
        }
    }
}

async fn watch_handler(
    request_id: u128,
    changed: Result<crate::watch_list::Outcome, crate::watch_list::WatchListError>,
    ctx: &ConnCtx,
) -> IpcEnvelope {
    use crate::watch_list::WatchListError;
    match changed {
        Ok(_) => roots_handler(request_id, ctx).await,
        Err(e) => {
            let code = match e {
                WatchListError::Invalid(_) => "INVALID_PATH",
                WatchListError::NotFound(_) => "NOT_FOUND",
                WatchListError::KeptOut(_) => "KEPT_OUT",
                WatchListError::Config(_) => "CONFIG_ERROR",
            };
            error_response(request_id, code, e.to_string())
        }
    }
}

async fn roots_handler(request_id: u128, ctx: &ConnCtx) -> IpcEnvelope {
    let paths = ctx.cfg.read().await.watch_paths.clone();
    let progress = ctx.metrics.roots(&paths);
    let roots = progress.iter().map(|r| r.path.clone()).collect();
    let status = progress
        .iter()
        .map(|r| RootStatus {
            state: r.state,
            entries: r.entries,
        })
        .collect();
    let crawled = ctx.metrics.last_crawl_secs.load(Ordering::Relaxed) != 0;
    IpcEnvelope::new(
        request_id,
        IpcMessage::Response(IpcResponse::Roots(RootsResponse {
            roots,
            crawled,
            status,
        })),
    )
}

async fn search_handler(
    request_id: u128,
    query_str: String,
    limit: u32,
    offset: u32,
    ctx: &ConnCtx,
) -> IpcEnvelope {
    let macros = ctx.cfg.read().await.macros.clone();
    let expr = match parser::parse(&query_str, &macros) {
        Ok(e) => e,
        Err(e) => return error_response(request_id, "PARSE_ERROR", e.to_string()),
    };

    let mut plan = match evaluator::plan(&expr, &Default::default()) {
        Ok(p) => p,
        Err(e) => return error_response(request_id, "PLAN_ERROR", e.to_string()),
    };
    plan.limit = Some(limit as usize);
    plan.offset = offset as usize;
    plan.sql_conditions.extend(hidden(ctx).await.conditions());

    match evaluator::execute_plan(
        plan,
        Arc::clone(&ctx.store),
        Arc::clone(&ctx.tantivy),
        Arc::clone(&ctx.cfg),
    )
    .await
    {
        Ok(result) => {
            let hits: Vec<SearchHitDto> = result.hits.iter().map(file_record_to_dto).collect();
            let total_hits = result.total as u64;
            IpcEnvelope::new(
                request_id,
                IpcMessage::Response(IpcResponse::Search(SearchResponse {
                    hits,
                    total_hits,
                    limit,
                    offset,
                    capped: result.capped,
                })),
            )
        }
        Err(e) => error_response(request_id, "SEARCH_ERROR", e.to_string()),
    }
}

fn stats_handler(request_id: u128, ctx: &ConnCtx) -> IpcEnvelope {
    let m = &ctx.metrics;
    IpcEnvelope::new(
        request_id,
        IpcMessage::Response(IpcResponse::Stats(StatsResponse {
            total_files: m.total_files.load(Ordering::Relaxed),
            total_dirs: m.total_dirs.load(Ordering::Relaxed),
            content_indexed: m.content_indexed.load(Ordering::Relaxed),
            archive_entries_indexed: m.archive_entries_indexed.load(Ordering::Relaxed),
            archives_crawled: m.archives_crawled.load(Ordering::Relaxed),
            events_processed: m.events_processed.load(Ordering::Relaxed),
            last_crawl_secs: m.last_crawl_secs.load(Ordering::Relaxed),
        })),
    )
}

fn reindex_handler(request_id: u128, full: bool, ctx: &ConnCtx) -> IpcEnvelope {
    let _ = ctx.reindex_tx.send(full);
    IpcEnvelope::new(
        request_id,
        IpcMessage::Response(IpcResponse::Reindex { accepted: true }),
    )
}

async fn check_folder_handler(request_id: u128, path: String, ctx: &ConnCtx) -> IpcEnvelope {
    // How many entries differ would tell of a folder the client can't see.
    if !hidden(ctx).await.shows(&path) {
        return error_response(
            request_id,
            "NOT_ALLOWED",
            "That folder is another user's, which this service doesn't show you.",
        );
    }
    let checked = |n: usize| {
        IpcEnvelope::new(
            request_id,
            IpcMessage::Response(IpcResponse::FolderChecked {
                differences: n.try_into().unwrap_or(u32::MAX),
            }),
        )
    };
    // The first crawl brings everything; until then it would all differ.
    if ctx.metrics.last_crawl_secs.load(Ordering::Relaxed) == 0 {
        return checked(0);
    }
    let cfg = ctx.cfg.read().await.clone();
    let store = Arc::clone(&ctx.store);
    let found = tokio::task::spawn_blocking(move || {
        crate::indexer::crawler::folder_differences(std::path::Path::new(&path), &cfg, &store)
    })
    .await;
    let events = match found {
        Ok(Ok(events)) => events,
        Ok(Err(e)) => return error_response(request_id, "CHECK_FAILED", e.to_string()),
        Err(e) => return error_response(request_id, "CHECK_FAILED", e.to_string()),
    };
    let n = events.len();
    for event in events {
        if ctx.events.send(event).await.is_err() {
            return error_response(request_id, "STOPPING", "fsd is stopping");
        }
    }
    checked(n)
}

async fn open_handler(request_id: u128, path: String, ctx: &ConnCtx) -> IpcEnvelope {
    match ctx.store.get_by_path(&path) {
        Ok(None) => return error_response(request_id, "NOT_FOUND", "path not in index"),
        Err(e) => return error_response(request_id, "STORE_ERROR", e.to_string()),
        Ok(Some(_)) => {}
    }

    if path.contains("!/") {
        match super::open::extract_and_open(&path).await {
            Ok(temp) => IpcEnvelope::new(
                request_id,
                IpcMessage::Response(IpcResponse::Open {
                    opened: true,
                    temp_path: Some(temp),
                }),
            ),
            Err(e) => error_response(request_id, "OPEN_ERROR", e),
        }
    } else {
        match super::open::open_with_os(&path).await {
            Ok(()) => IpcEnvelope::new(
                request_id,
                IpcMessage::Response(IpcResponse::Open {
                    opened: true,
                    temp_path: None,
                }),
            ),
            Err(e) => error_response(request_id, "OPEN_ERROR", e),
        }
    }
}

async fn extension_handler(
    request_id: u128,
    name: &str,
    command: String,
    extensions: &Extensions,
) -> IpcEnvelope {
    let Some(ext) = extensions.iter().find(|e| e.name() == name).cloned() else {
        return error_response(
            request_id,
            "UNKNOWN_EXTENSION",
            format!("extension not enabled: {name}"),
        );
    };
    match tokio::task::spawn_blocking(move || ext.command(&command)).await {
        Ok(Ok(output)) => IpcEnvelope::new(
            request_id,
            IpcMessage::Response(IpcResponse::Extension { output }),
        ),
        Ok(Err(e)) => error_response(request_id, "EXTENSION_ERROR", format!("{e:#}")),
        Err(e) => error_response(request_id, "EXTENSION_ERROR", e.to_string()),
    }
}

/// The named pipe's access list when the daemon serves every user. Without
/// one, a pipe made by a service gets the default list, which lets other
/// users read but not write, so they could not send a request.
#[cfg(windows)]
mod pipe_security {
    use tokio::net::windows::named_pipe::{NamedPipeServer, ServerOptions};
    use windows::Win32::Foundation::{HLOCAL, LocalFree};
    use windows::Win32::Security::Authorization::{
        ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
    };
    use windows::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};
    use windows::core::w;

    /// SYSTEM and administrators: full control. Signed-in users: read and
    /// write, which is what a client's open asks for.
    const SDDL: windows::core::PCWSTR = w!("D:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;GRGW;;;AU)");

    pub(super) struct AllUsers(PSECURITY_DESCRIPTOR);

    // The descriptor is only read after it is built.
    unsafe impl Send for AllUsers {}
    unsafe impl Sync for AllUsers {}

    impl AllUsers {
        pub(super) fn new() -> windows::core::Result<Self> {
            let mut sd = PSECURITY_DESCRIPTOR::default();
            unsafe {
                ConvertStringSecurityDescriptorToSecurityDescriptorW(
                    SDDL,
                    SDDL_REVISION_1,
                    &mut sd,
                    None,
                )?;
            }
            Ok(Self(sd))
        }

        pub(super) fn create(
            &self,
            options: &ServerOptions,
            name: &str,
        ) -> std::io::Result<NamedPipeServer> {
            let mut attrs = SECURITY_ATTRIBUTES {
                nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: self.0.0,
                bInheritHandle: false.into(),
            };
            // SAFETY: `attrs` and the descriptor it points to outlive the call.
            unsafe {
                options.create_with_security_attributes_raw(
                    name,
                    &mut attrs as *mut SECURITY_ATTRIBUTES as *mut std::ffi::c_void,
                )
            }
        }
    }

    impl Drop for AllUsers {
        fn drop(&mut self) {
            unsafe {
                let _ = LocalFree(Some(HLOCAL(self.0.0)));
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn file_record_to_dto(r: &FileRecord) -> SearchHitDto {
    SearchHitDto {
        path: r.path.clone(),
        name: r.name.clone(),
        extension: r.extension.clone(),
        size_bytes: r.size_bytes,
        mtime: r.mtime,
        ctime: r.ctime,
        is_dir: r.is_dir,
        attrib_bitmask: r.attrib_bitmask,
        archive_path: r.archive_path.clone(),
        snippet: None,
        is_symlink: r.is_symlink,
    }
}

fn error_response(
    request_id: u128,
    code: impl Into<String>,
    msg: impl Into<String>,
) -> IpcEnvelope {
    IpcEnvelope::new(
        request_id,
        IpcMessage::Response(IpcResponse::Error {
            code: code.into(),
            message: msg.into(),
        }),
    )
}

fn decode_err_code(e: &DecodeError) -> &'static str {
    match e {
        DecodeError::Postcard(_) => "DECODE_ERROR",
        DecodeError::FrameTooLarge(_) => "FRAME_TOO_LARGE",
        DecodeError::BadMagic(_) => "BAD_MAGIC",
        DecodeError::VersionMismatch(_) => "VERSION_MISMATCH",
        DecodeError::Io(_) => "IO_ERROR",
    }
}

// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    struct FakeExtension;

    impl fs_common::extension::Extension for FakeExtension {
        fn name(&self) -> &str {
            "fake"
        }
        fn validate(&self) -> Vec<String> {
            Vec::new()
        }
        fn run(&self, _shutdown: CancellationToken) -> fs_common::extension::ExtensionFuture {
            Box::pin(async { Ok(()) })
        }
        fn command(&self, command: &str) -> anyhow::Result<String> {
            match command {
                "ok" => Ok("done".into()),
                other => anyhow::bail!("bad command {other}"),
            }
        }
    }

    async fn call_extension(name: &str, command: &str) -> IpcResponse {
        let extensions: Extensions = vec![Arc::new(FakeExtension)];
        let env = extension_handler(7, name, command.into(), &extensions).await;
        assert_eq!(env.request_id, 7);
        match env.message {
            IpcMessage::Response(r) => r,
            IpcMessage::Request(_) => panic!("expected a response"),
        }
    }

    #[tokio::test]
    async fn extension_command_returns_output() {
        match call_extension("fake", "ok").await {
            IpcResponse::Extension { output } => assert_eq!(output, "done"),
            other => panic!("unexpected {other:?}"),
        }
    }

    #[tokio::test]
    async fn extension_failure_maps_to_error() {
        match call_extension("fake", "nope").await {
            IpcResponse::Error { code, message } => {
                assert_eq!(code, "EXTENSION_ERROR");
                assert!(message.contains("bad command nope"));
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    #[tokio::test]
    async fn disabled_extension_maps_to_unknown() {
        match call_extension("missing", "ok").await {
            IpcResponse::Error { code, .. } => assert_eq!(code, "UNKNOWN_EXTENSION"),
            other => panic!("unexpected {other:?}"),
        }
    }
    use crate::store::FileRecord;

    fn make_record(path: &str, archive_path: Option<&str>) -> FileRecord {
        FileRecord {
            id: None,
            path: path.into(),
            name: path.rsplit('/').next().unwrap_or(path).into(),
            extension: Some("rs".into()),
            size_bytes: 2048,
            mtime: 1_700_000_000,
            ctime: 1_700_000_000,
            is_dir: false,
            is_hidden: false,
            is_symlink: false,
            attrib_bitmask: 0,
            content_indexed: false,
            tantivy_id: None,
            indexed_at: 0,
            archive_path: archive_path.map(str::to_string),
        }
    }

    /// root is in every group check's place; a missing group holds no one.
    #[cfg(unix)]
    #[test]
    fn group_membership_is_read_from_the_system() {
        let me = nix::unistd::getuid().as_raw();
        let my_gid = nix::unistd::getgid().as_raw();
        let primary = nix::unistd::Group::from_gid(nix::unistd::Gid::from_raw(my_gid))
            .unwrap()
            .unwrap();
        assert!(crate::api::privacy::in_group(me, my_gid, &primary.name));
        assert!(!crate::api::privacy::in_group(
            me,
            my_gid,
            "fs-no-such-group-here"
        ));
    }

    #[test]
    fn a_shared_daemons_code_folders_are_an_administrators_to_change_and_everyones_to_ask() {
        let path = "/code".to_string();
        for req in [
            IpcRequest::CodeAdd { path: path.clone() },
            IpcRequest::CodeRemove { path: path.clone() },
        ] {
            assert_eq!(admins_only(&req), Some(SHARED_CODE_REFUSAL), "{req:?}");
        }
        for req in [
            IpcRequest::CodeFolders,
            IpcRequest::CodeFilesMore { from: 1 },
            IpcRequest::CodeFiles {
                folder: path,
                all_of: vec!["abc".into()],
                any_of: vec![],
                hidden: false,
            },
        ] {
            assert_eq!(admins_only(&req), None, "{req:?}");
        }
    }

    #[test]
    fn only_an_administrator_changes_a_shared_daemons_watch_paths() {
        assert!(may_change_watch_paths(false, false));
        assert!(may_change_watch_paths(true, true));
        assert!(!may_change_watch_paths(true, false));
    }

    /// This test process, run from an elevated prompt or not, is told apart
    /// the same way `whoami /groups` would, and its user is this process's.
    #[cfg(windows)]
    #[tokio::test]
    async fn a_pipe_client_is_an_administrator_only_when_elevated() {
        use tokio::net::windows::named_pipe::{ClientOptions, ServerOptions};
        let name = format!(r"\\.\pipe\fs_admin_test_{}", std::process::id());
        let server = ServerOptions::new().create(&name).unwrap();
        let _client = ClientOptions::new().open(&name).unwrap();
        server.connect().await.unwrap();
        let elevated = std::process::Command::new("net")
            .arg("session")
            .output()
            .is_ok_and(|o| o.status.success());
        let Peer::Windows { elevated: got, sid } = client_peer(&server);
        assert_eq!(got, elevated);
        // The client is this process, so it is the daemon's own account.
        assert!(sid.is_some());
        assert_eq!(sid, super::super::privacy::win::own_sid());
    }

    #[test]
    fn error_response_sets_correct_fields() {
        let env = error_response(99u128, "MY_CODE", "bad things");
        assert_eq!(env.request_id, 99u128);
        assert!(matches!(
            env.message,
            IpcMessage::Response(IpcResponse::Error { ref code, ref message })
            if code == "MY_CODE" && message == "bad things"
        ));
    }

    #[test]
    fn decode_err_code_all_variants() {
        use fs_protocol::ipc_protocol::DecodeError;
        assert_eq!(
            decode_err_code(&DecodeError::Postcard(postcard::Error::WontImplement)),
            "DECODE_ERROR"
        );
        assert_eq!(
            decode_err_code(&DecodeError::FrameTooLarge(99)),
            "FRAME_TOO_LARGE"
        );
        assert_eq!(
            decode_err_code(&DecodeError::BadMagic(*b"XXXX")),
            "BAD_MAGIC"
        );
        assert_eq!(
            decode_err_code(&DecodeError::VersionMismatch(99)),
            "VERSION_MISMATCH"
        );
        assert_eq!(
            decode_err_code(&DecodeError::Io(std::io::Error::other("io"))),
            "IO_ERROR"
        );
    }

    #[test]
    fn file_record_to_dto_maps_all_fields() {
        let r = make_record("/data/archive.zip!/src/main.rs", Some("/data/archive.zip"));
        let dto = file_record_to_dto(&r);
        assert_eq!(dto.path, r.path);
        assert_eq!(dto.name, r.name);
        assert_eq!(dto.extension, r.extension);
        assert_eq!(dto.size_bytes, 2048);
        assert_eq!(dto.mtime, 1_700_000_000);
        assert!(!dto.is_dir);
        assert_eq!(dto.archive_path, Some("/data/archive.zip".into()));
        assert_eq!(dto.snippet, None);
    }

    #[test]
    fn file_record_to_dto_real_file_has_no_archive_path() {
        let r = make_record("/home/user/main.rs", None);
        let dto = file_record_to_dto(&r);
        assert_eq!(dto.archive_path, None);
    }
}
