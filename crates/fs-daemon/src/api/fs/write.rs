use std::convert::Infallible;
use std::path::Path;

use axum::{
    extract::{Query, Request, State},
    response::{
        sse::{Event, KeepAlive, Sse},
        IntoResponse, Response,
    },
    Json,
};
use futures::StreamExt as _;
use serde::{Deserialize, Serialize};
use tokio_stream::wrappers::ReceiverStream;

use crate::api::rest::AppState;

use super::common::{
    bad_request, ensure_unprotected, internal, not_found, validate_path, OkResponse, PathParam,
    ProgressEvent, StreamParam,
};

// ---------------------------------------------------------------------------
// PUT /fs/write?path=
// ---------------------------------------------------------------------------

#[derive(Serialize)]
struct WriteResponse {
    written: u64,
}

pub(super) async fn write_handler(
    State(state): State<AppState>,
    Query(params): Query<PathParam>,
    request: Request,
) -> Response {
    let raw = match params.path {
        Some(p) if !p.is_empty() => p,
        _ => return bad_request("missing 'path' parameter").into_response(),
    };
    let path = match validate_path(&raw) {
        Ok(p) => p,
        Err(e) => return bad_request(e).into_response(),
    };

    if let Err(e) = ensure_unprotected(&state, &[&path]).await {
        return e.into_response();
    }

    if let Some(parent) = path.parent() {
        if let Err(e) = tokio::fs::create_dir_all(parent).await {
            return internal(format!("could not create parent directories: {e}")).into_response();
        }
    }

    let bytes = match axum::body::to_bytes(request.into_body(), usize::MAX).await {
        Ok(b) => b,
        Err(e) => return internal(format!("body read error: {e}")).into_response(),
    };
    let written = bytes.len() as u64;

    if let Err(e) = tokio::fs::write(&path, &bytes).await {
        return internal(e.to_string()).into_response();
    }

    Json(WriteResponse { written }).into_response()
}

// ---------------------------------------------------------------------------
// SSE progress helpers
// ---------------------------------------------------------------------------

type ProgressTx = tokio::sync::mpsc::Sender<ProgressEvent>;

fn send_progress(tx: &ProgressTx, ev: ProgressEvent) {
    // Called from spawn_blocking threads; blocking_send is the right API.
    let _ = tx.blocking_send(ev);
}

fn make_sse(rx: tokio::sync::mpsc::Receiver<ProgressEvent>) -> Response {
    let stream = ReceiverStream::new(rx).map(|ev| {
        Ok::<Event, Infallible>(
            Event::default()
                .json_data(&ev)
                .unwrap_or_else(|_| Event::default().data("progress")),
        )
    });
    Sse::new(stream)
        .keep_alive(KeepAlive::default())
        .into_response()
}

// ---------------------------------------------------------------------------
// POST /fs/copy[?stream=true]  { "from": "...", "to": "..." }
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
pub(super) struct FromToBody {
    from: String,
    to: String,
}

pub(super) async fn copy_handler(
    State(state): State<AppState>,
    Query(qp): Query<StreamParam>,
    Json(body): Json<FromToBody>,
) -> Response {
    let src = match validate_path(&body.from) {
        Ok(p) => p,
        Err(e) => return bad_request(format!("'from': {e}")).into_response(),
    };
    let dst = match validate_path(&body.to) {
        Ok(p) => p,
        Err(e) => return bad_request(format!("'to': {e}")).into_response(),
    };

    if let Err(e) = ensure_unprotected(&state, &[&dst]).await {
        return e.into_response();
    }

    if qp.stream {
        let (tx, rx) = tokio::sync::mpsc::channel::<ProgressEvent>(16);
        tokio::task::spawn_blocking(move || {
            let mut t = Tracker::for_tree(&tx, &src);
            t.send("", false, None);
            let r = copy_recursive_tracked(&src, &dst, &mut t);
            t.finish(r.err());
        });
        make_sse(rx)
    } else {
        let r = tokio::task::spawn_blocking(move || copy_recursive(&src, &dst))
            .await
            .map_err(|e| e.to_string());
        match r {
            Ok(Ok(())) => Json(OkResponse { ok: true }).into_response(),
            Ok(Err(e)) => internal(e).into_response(),
            Err(e) => internal(e).into_response(),
        }
    }
}

// ---------------------------------------------------------------------------
// POST /fs/move[?stream=true]  { "from": "...", "to": "..." }
// ---------------------------------------------------------------------------

pub(super) async fn move_handler(
    State(state): State<AppState>,
    Query(qp): Query<StreamParam>,
    Json(body): Json<FromToBody>,
) -> Response {
    let src = match validate_path(&body.from) {
        Ok(p) => p,
        Err(e) => return bad_request(format!("'from': {e}")).into_response(),
    };
    let dst = match validate_path(&body.to) {
        Ok(p) => p,
        Err(e) => return bad_request(format!("'to': {e}")).into_response(),
    };

    if let Err(e) = ensure_unprotected(&state, &[&src, &dst]).await {
        return e.into_response();
    }

    if let Some(parent) = dst.parent() {
        if let Err(e) = tokio::fs::create_dir_all(parent).await {
            return internal(format!("cannot create destination directory: {e}")).into_response();
        }
    }

    if qp.stream {
        let (tx, rx) = tokio::sync::mpsc::channel::<ProgressEvent>(16);
        tokio::task::spawn_blocking(move || {
            // Try atomic rename first (O(1), same filesystem).
            if std::fs::rename(&src, &dst).is_ok() {
                let mut t = Tracker::new(&tx, 1, 0);
                t.processed = 1;
                t.send(&src.display().to_string(), true, None);
                return;
            }
            // Fall back to copy+delete across filesystems.
            let mut t = Tracker::for_tree(&tx, &src);
            t.send("", false, None);
            let r = copy_recursive_tracked(&src, &dst, &mut t).and_then(|()| {
                std::fs::remove_dir_all(&src).map_err(|e| format!("remove source: {e}"))
            });
            t.finish(r.err());
        });
        make_sse(rx)
    } else {
        match tokio::fs::rename(&src, &dst).await {
            Ok(()) => return Json(OkResponse { ok: true }).into_response(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return not_found(format!("source not found: {}", src.display())).into_response()
            }
            Err(_) => {} // fallthrough: cross-filesystem rename
        }
        let r = tokio::task::spawn_blocking(move || {
            copy_recursive(&src, &dst)?;
            std::fs::remove_dir_all(&src).map_err(|e| format!("remove source: {e}"))
        })
        .await
        .map_err(|e| e.to_string());
        match r {
            Ok(Ok(())) => Json(OkResponse { ok: true }).into_response(),
            Ok(Err(e)) => internal(e).into_response(),
            Err(e) => internal(e).into_response(),
        }
    }
}

// ---------------------------------------------------------------------------
// DELETE /fs/delete?path=[&stream=true]
// ---------------------------------------------------------------------------

pub(super) async fn delete_handler(
    State(state): State<AppState>,
    Query(params): Query<PathParam>,
) -> Response {
    let raw = match params.path {
        Some(p) if !p.is_empty() => p,
        _ => return bad_request("missing 'path' parameter").into_response(),
    };
    let path = match validate_path(&raw) {
        Ok(p) => p,
        Err(e) => return bad_request(e).into_response(),
    };

    if let Err(e) = ensure_unprotected(&state, &[&path]).await {
        return e.into_response();
    }

    let meta = match tokio::fs::metadata(&path).await {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return not_found(format!("path not found: {raw}")).into_response()
        }
        Err(e) => return internal(e.to_string()).into_response(),
    };

    if params.trash {
        let r = tokio::task::spawn_blocking(move || super::trash::to_trash(&path))
            .await
            .map_err(|e| e.to_string());
        return match r {
            Ok(Ok(())) => Json(OkResponse { ok: true }).into_response(),
            Ok(Err(e)) | Err(e) => internal(e).into_response(),
        };
    }

    if params.stream {
        let (tx, rx) = tokio::sync::mpsc::channel::<ProgressEvent>(16);
        tokio::task::spawn_blocking(move || {
            let mut t = Tracker::for_tree(&tx, &path);
            t.send("", false, None);
            let r = delete_recursive_tracked(&path, &mut t);
            t.finish(r.err());
        });
        make_sse(rx)
    } else {
        let r = if meta.is_dir() {
            tokio::fs::remove_dir_all(&path).await
        } else {
            tokio::fs::remove_file(&path).await
        };
        match r {
            Ok(()) => Json(OkResponse { ok: true }).into_response(),
            Err(e) => internal(e.to_string()).into_response(),
        }
    }
}

// ---------------------------------------------------------------------------
// POST /fs/mkdir?path=
// ---------------------------------------------------------------------------

pub(super) async fn mkdir_handler(
    State(state): State<AppState>,
    Query(params): Query<PathParam>,
) -> Response {
    let raw = match params.path {
        Some(p) if !p.is_empty() => p,
        _ => return bad_request("missing 'path' parameter").into_response(),
    };
    let path = match validate_path(&raw) {
        Ok(p) => p,
        Err(e) => return bad_request(e).into_response(),
    };

    if let Err(e) = ensure_unprotected(&state, &[&path]).await {
        return e.into_response();
    }

    match tokio::fs::create_dir_all(&path).await {
        Ok(()) => Json(OkResponse { ok: true }).into_response(),
        Err(e) => internal(e.to_string()).into_response(),
    }
}

// ---------------------------------------------------------------------------
// Blocking helpers - called only from spawn_blocking
// ---------------------------------------------------------------------------

/// Files under `root` and their bytes (directories not counted; they have no
/// size progress to report). Iterative to avoid stack overflow on deep trees.
fn count_tree(root: &Path) -> (usize, u64) {
    let (mut files, mut bytes) = (0usize, 0u64);
    let mut stack = vec![root.to_path_buf()];
    while let Some(p) = stack.pop() {
        let Ok(meta) = std::fs::symlink_metadata(&p) else {
            continue;
        };
        if meta.is_dir() {
            if let Ok(rd) = std::fs::read_dir(&p) {
                stack.extend(rd.flatten().map(|e| e.path()));
            }
        } else {
            files += 1;
            bytes += meta.len();
        }
    }
    (files, bytes)
}

/// Where a streamed copy, move or delete has got to, sent as `ProgressEvent`s.
struct Tracker<'a> {
    tx: &'a ProgressTx,
    processed: usize,
    total: usize,
    bytes_done: u64,
    bytes_total: u64,
}

impl<'a> Tracker<'a> {
    fn new(tx: &'a ProgressTx, total: usize, bytes_total: u64) -> Self {
        Self {
            tx,
            processed: 0,
            total,
            bytes_done: 0,
            bytes_total,
        }
    }

    fn for_tree(tx: &'a ProgressTx, root: &Path) -> Self {
        let (total, bytes_total) = count_tree(root);
        Self::new(tx, total, bytes_total)
    }

    fn send(&self, current: &str, done: bool, error: Option<String>) {
        self.send_at(self.bytes_done, current, done, error);
    }

    fn send_at(&self, bytes_done: u64, current: &str, done: bool, error: Option<String>) {
        send_progress(
            self.tx,
            ProgressEvent {
                processed: self.processed,
                total: self.total,
                current: current.to_string(),
                done,
                error,
                bytes_done,
                bytes_total: self.bytes_total,
            },
        );
    }

    /// The last event: all of it when there's no error, else as far as it got.
    fn finish(&mut self, error: Option<String>) {
        if error.is_none() {
            self.processed = self.total;
            self.bytes_done = self.bytes_total;
        }
        self.send("", true, error);
    }
}

/// Files smaller than this are copied without watching their bytes arrive.
const WATCHED_COPY: u64 = 4 * 1024 * 1024;

/// Copies one file with `std::fs::copy`, which keeps the system's fast ways (a clone on APFS or
/// Btrfs, a server-side copy on SMB) that a copy loop of our own would lose; a large one is
/// watched growing at `dst` meanwhile, for its bytes.
fn copy_file_tracked(src: &Path, dst: &Path, len: u64, t: &mut Tracker) -> Result<(), String> {
    if len < WATCHED_COPY {
        std::fs::copy(src, dst).map_err(|e| format!("copy failed: {e}"))?;
    } else {
        let finished = std::sync::atomic::AtomicBool::new(false);
        let current = src.display().to_string();
        let r = std::thread::scope(|scope| {
            let watch = scope.spawn(|| {
                use std::sync::atomic::Ordering;
                while !finished.load(Ordering::Relaxed) {
                    std::thread::sleep(std::time::Duration::from_millis(250));
                    if finished.load(Ordering::Relaxed) {
                        break;
                    }
                    let now = std::fs::metadata(dst)
                        .map(|m| m.len().min(len))
                        .unwrap_or(0);
                    t.send_at(t.bytes_done + now, &current, false, None);
                }
            });
            let r = std::fs::copy(src, dst);
            finished.store(true, std::sync::atomic::Ordering::Relaxed);
            let _ = watch.join();
            r
        });
        r.map_err(|e| format!("copy failed: {e}"))?;
    }
    t.bytes_done += len;
    Ok(())
}

fn copy_recursive(src: &Path, dst: &Path) -> Result<(), String> {
    let meta = std::fs::metadata(src).map_err(|e| format!("cannot read source: {e}"))?;
    if meta.is_file() {
        if let Some(p) = dst.parent() {
            std::fs::create_dir_all(p)
                .map_err(|e| format!("cannot create destination directory: {e}"))?;
        }
        std::fs::copy(src, dst)
            .map(|_| ())
            .map_err(|e| format!("copy failed: {e}"))
    } else if meta.is_dir() {
        std::fs::create_dir_all(dst)
            .map_err(|e| format!("cannot create destination directory: {e}"))?;
        for entry in std::fs::read_dir(src).map_err(|e| e.to_string())? {
            let entry = entry.map_err(|e| e.to_string())?;
            copy_recursive(&entry.path(), &dst.join(entry.file_name()))?;
        }
        Ok(())
    } else {
        Err("source is neither a file nor a directory".into())
    }
}

fn copy_recursive_tracked(src: &Path, dst: &Path, t: &mut Tracker) -> Result<(), String> {
    let meta = std::fs::metadata(src).map_err(|e| format!("cannot read source: {e}"))?;
    if meta.is_file() {
        if let Some(p) = dst.parent() {
            std::fs::create_dir_all(p).map_err(|e| e.to_string())?;
        }
        copy_file_tracked(src, dst, meta.len(), t)?;
        t.processed += 1;
        t.send(&src.display().to_string(), false, None);
    } else if meta.is_dir() {
        std::fs::create_dir_all(dst).map_err(|e| e.to_string())?;
        for entry in std::fs::read_dir(src).map_err(|e| e.to_string())? {
            let entry = entry.map_err(|e| e.to_string())?;
            copy_recursive_tracked(&entry.path(), &dst.join(entry.file_name()), t)?;
        }
    }
    Ok(())
}

fn delete_recursive_tracked(path: &Path, t: &mut Tracker) -> Result<(), String> {
    let meta = std::fs::symlink_metadata(path).map_err(|e| e.to_string())?;
    if meta.is_dir() {
        for entry in std::fs::read_dir(path).map_err(|e| e.to_string())? {
            let entry = entry.map_err(|e| e.to_string())?;
            delete_recursive_tracked(&entry.path(), t)?;
        }
        std::fs::remove_dir(path).map_err(|e| e.to_string())
    } else {
        std::fs::remove_file(path).map_err(|e| e.to_string())?;
        t.processed += 1;
        t.bytes_done += meta.len();
        t.send(&path.display().to_string(), false, None);
        Ok(())
    }
}
