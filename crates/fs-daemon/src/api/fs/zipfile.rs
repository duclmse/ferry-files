//! `/fs/zip`: any zip file's entries and their unpacked bytes, without
//! indexing it first (the archive routes serve registered zips only).

use std::collections::VecDeque;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use axum::{
    body::Body,
    extract::Query,
    http::{header, HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use bytes::Bytes;
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::sync::{mpsc, oneshot};
use tokio_stream::wrappers::ReceiverStream;
use zip::result::ZipError;
use zip::ZipArchive;

use super::common::{
    bad_request, extract_meta, file_etag, if_match, internal, mime_for_path, not_found,
    validate_path, ErrorBody,
};

#[derive(Deserialize)]
pub(super) struct ZipParam {
    path: Option<String>,
    entry: Option<usize>,
}

type Failure = (StatusCode, Json<ErrorBody>);

/// A file read by position, so an open archive can be cloned for each
/// request and read by several at once.
#[derive(Clone)]
struct At {
    file: Arc<std::fs::File>,
    pos: u64,
    len: u64,
}

impl Read for At {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.pos >= self.len {
            return Ok(0);
        }
        let n = read_at(&self.file, buf, self.pos)?;
        self.pos += n as u64;
        Ok(n)
    }
}

impl Seek for At {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let pos = match to {
            SeekFrom::Start(n) => Some(n),
            SeekFrom::End(n) => self.len.checked_add_signed(n),
            SeekFrom::Current(n) => self.pos.checked_add_signed(n),
        };
        self.pos = pos.ok_or_else(|| io::Error::other("seek before the start of the file"))?;
        Ok(self.pos)
    }
}

#[cfg(unix)]
fn read_at(file: &std::fs::File, buf: &mut [u8], at: u64) -> io::Result<usize> {
    std::os::unix::fs::FileExt::read_at(file, buf, at)
}

#[cfg(windows)]
fn read_at(file: &std::fs::File, buf: &mut [u8], at: u64) -> io::Result<usize> {
    std::os::windows::fs::FileExt::seek_read(file, buf, at)
}

/// The last few zips opened, by path and version: a viewer reads one entry
/// after another, and a big zip's directory takes a while to parse.
const KEEP: usize = 4;

type Open = (PathBuf, String, ZipArchive<At>);

static OPEN: Mutex<VecDeque<Open>> = Mutex::new(VecDeque::new());

fn kept(path: &Path, etag: &str) -> Option<ZipArchive<At>> {
    let open = OPEN.lock().unwrap_or_else(|e| e.into_inner());
    open.iter()
        .find(|(p, e, _)| p == path && e == etag)
        .map(|(_, _, zip)| zip.clone())
}

fn keep(path: &Path, etag: &str, zip: &ZipArchive<At>) {
    let mut open = OPEN.lock().unwrap_or_else(|e| e.into_inner());
    // An older version of the file is of no more use.
    open.retain(|(p, _, _)| p != path);
    open.push_back((path.to_path_buf(), etag.to_owned(), zip.clone()));
    while open.len() > KEEP {
        open.pop_front();
    }
}

/// The zip at `path` and its version.
fn open(path: &Path, raw: &str) -> Result<(ZipArchive<At>, String), Failure> {
    let file = std::fs::File::open(path).map_err(|e| match e.kind() {
        io::ErrorKind::NotFound => not_found(format!("file not found: {raw}")),
        _ => internal(e.to_string()),
    })?;
    let meta = file.metadata().map_err(|e| internal(e.to_string()))?;
    if meta.is_dir() {
        return Err(bad_request(format!("{raw} is a folder, not a zip file")));
    }
    let fm = extract_meta(&meta);
    let etag = file_etag(fm.mtime_secs, fm.size);
    if let Some(zip) = kept(path, &etag) {
        return Ok((zip, etag));
    }
    let at = At {
        file: Arc::new(file),
        pos: 0,
        len: meta.len(),
    };
    let zip = ZipArchive::new(at).map_err(|e| {
        bad_request(format!(
            "{raw} can't be read as a zip file: it isn't one, or it's damaged ({e})"
        ))
    })?;
    keep(path, &etag, &zip);
    Ok((zip, etag))
}

fn listing(zip: &ZipArchive<At>) -> Value {
    let meta = zip.metadata();
    let entries: Vec<Value> = (0..meta.len())
        .filter_map(|i| {
            let e = meta.entry(i).ok()?;
            if e.is_dir() {
                return None;
            }
            let name = match e.name() {
                Ok(n) => n.into_owned(),
                Err(_) => String::from_utf8_lossy(e.name_raw()).into_owned(),
            };
            Some(json!({
                "index": i,
                "filename": name,
                "compression": e.compression().to_string(),
                "compressedSize": e.compressed_size(),
                "uncompressedSize": e.size(),
            }))
        })
        .collect();
    json!({ "entries": entries })
}

fn entry_failure(e: ZipError, index: usize) -> Failure {
    match e {
        ZipError::FileNotFound => not_found(format!("the zip has no entry {index}")),
        ZipError::UnsupportedArchive(msg) if msg == ZipError::PASSWORD_REQUIRED => bad_request(
            "This file in the zip is locked with a password, which fsd can't unlock. Unpack it with another program.",
        ),
        ZipError::UnsupportedArchive(_) | ZipError::CompressionMethodNotSupported(_) => {
            bad_request(format!(
                "fsd can't unpack this file in the zip ({e}). Unpack it with another program."
            ))
        }
        e => bad_request(format!("The zip is damaged: {e}")),
    }
}

const CHUNK: usize = 64 * 1024;

struct Head {
    name: String,
    size: u64,
}

/// Unpacks entry `index` into `tx`, after telling `head` what it is.
fn unpack(
    mut zip: ZipArchive<At>,
    index: usize,
    head: oneshot::Sender<Result<Head, Failure>>,
    tx: mpsc::Sender<io::Result<Bytes>>,
) {
    let mut file = match zip.by_index(index) {
        Ok(f) if f.is_dir() => {
            let _ = head.send(Err(bad_request(format!(
                "entry {index} is a folder in the zip"
            ))));
            return;
        }
        Ok(f) => f,
        Err(e) => {
            let _ = head.send(Err(entry_failure(e, index)));
            return;
        }
    };
    let size = file.size();
    let name = file.name().map(|n| n.into_owned()).unwrap_or_default();
    if head.send(Ok(Head { name, size })).is_err() {
        return;
    }
    let mut left = size;
    loop {
        let mut buf = vec![0u8; CHUNK];
        let n = match file.read(&mut buf) {
            Ok(n) => n,
            Err(e) => {
                let _ = tx.blocking_send(Err(e));
                return;
            }
        };
        if n == 0 {
            if left > 0 {
                let _ = tx.blocking_send(Err(io::Error::other(
                    "the zip's file ended before the size its directory gives",
                )));
            }
            return;
        }
        // The answer promised the directory's size as its length.
        if n as u64 > left {
            let _ = tx.blocking_send(Err(io::Error::other(
                "the zip's file is longer than its directory says",
            )));
            return;
        }
        left -= n as u64;
        buf.truncate(n);
        if tx.blocking_send(Ok(Bytes::from(buf))).is_err() {
            return;
        }
    }
}

pub(super) async fn zip_handler(
    Query(params): Query<ZipParam>,
    req_headers: HeaderMap,
) -> Response {
    let raw = match params.path {
        Some(p) if !p.is_empty() => p,
        _ => return bad_request("missing 'path' parameter").into_response(),
    };
    let path = match validate_path(&raw) {
        Ok(p) => p,
        Err(e) => return bad_request(e).into_response(),
    };

    let opened = {
        let raw = raw.clone();
        tokio::task::spawn_blocking(move || open(&path, &raw)).await
    };
    let (zip, etag) = match opened {
        Ok(Ok(z)) => z,
        Ok(Err(f)) => return f.into_response(),
        Err(e) => return internal(e.to_string()).into_response(),
    };

    if !if_match(&req_headers, &etag) {
        return Response::builder()
            .status(StatusCode::PRECONDITION_FAILED)
            .header(header::ETAG, etag)
            .body(Body::empty())
            .unwrap_or_else(|e| internal(e.to_string()).into_response());
    }

    let Some(index) = params.entry else {
        return match tokio::task::spawn_blocking(move || listing(&zip)).await {
            Ok(list) => ([(header::ETAG, etag)], Json(list)).into_response(),
            Err(e) => internal(e.to_string()).into_response(),
        };
    };

    let (head_tx, head_rx) = oneshot::channel();
    let (tx, rx) = mpsc::channel(4);
    tokio::task::spawn_blocking(move || unpack(zip, index, head_tx, tx));
    let head = match head_rx.await {
        Ok(Ok(h)) => h,
        Ok(Err(f)) => return f.into_response(),
        Err(e) => return internal(e.to_string()).into_response(),
    };
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, mime_for_path(Path::new(&head.name)))
        .header(header::CONTENT_LENGTH, head.size)
        .header(header::ETAG, etag)
        .body(Body::from_stream(ReceiverStream::new(rx)))
        .unwrap_or_else(|e| internal(e.to_string()).into_response())
}
