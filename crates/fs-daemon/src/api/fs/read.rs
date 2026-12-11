use std::path::Path;

use axum::{
    body::Body,
    extract::{Query, State},
    http::{header, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use tokio_util::io::ReaderStream;

use crate::api::rest::AppState;

use super::common::{
    bad_request, extract_meta, file_etag, internal, mime_for_path, not_found, parse_ranges,
    validate_path, DirEntry, PathParam,
};

// ---------------------------------------------------------------------------
// HEAD /fs/read?path= - file metadata as headers, empty body
// ---------------------------------------------------------------------------

pub(super) async fn head_handler(
    State(_state): State<AppState>,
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

    let std_meta = match std::fs::metadata(&path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return not_found(format!("path not found: {raw}")).into_response()
        }
        Err(e) => return internal(e.to_string()).into_response(),
    };

    let fm = extract_meta(&std_meta);
    let etag = file_etag(fm.mtime_secs, fm.size);
    let mime = if fm.is_dir {
        "inode/directory"
    } else {
        mime_for_path(&path)
    };

    axum::http::Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, mime)
        .header(header::CONTENT_LENGTH, fm.size)
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::ETAG, etag)
        .header("X-File-Size", fm.size)
        .header("X-File-Mtime", fm.mtime_secs)
        .header("X-File-Is-Dir", if fm.is_dir { "true" } else { "false" })
        .header("X-File-Mode", fm.mode_str)
        .body(Body::empty())
        .unwrap_or_else(|e| internal(e.to_string()).into_response())
}

// ---------------------------------------------------------------------------
// GET /fs/read?path= - stream file; honours Range header
// ---------------------------------------------------------------------------

pub(super) async fn read_handler(
    State(_state): State<AppState>,
    Query(params): Query<PathParam>,
    req_headers: axum::http::HeaderMap,
) -> Response {
    let raw = match params.path {
        Some(p) if !p.is_empty() => p,
        _ => return bad_request("missing 'path' parameter").into_response(),
    };
    let path = match validate_path(&raw) {
        Ok(p) => p,
        Err(e) => return bad_request(e).into_response(),
    };

    let std_meta = match tokio::fs::metadata(&path).await {
        Ok(m) if m.is_dir() => return list_dir(&path).await,
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return not_found(format!("path not found: {raw}")).into_response()
        }
        Err(e) => return internal(e.to_string()).into_response(),
    };

    let mut file = match tokio::fs::File::open(&path).await {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return not_found(format!("file not found: {raw}")).into_response()
        }
        Err(e) => return internal(e.to_string()).into_response(),
    };

    let file_size = std_meta.len();
    let mime = mime_for_path(&path);
    let fm = extract_meta(&std_meta);
    let etag = file_etag(fm.mtime_secs, fm.size);

    if !if_match(&req_headers, &etag) {
        return axum::http::Response::builder()
            .status(StatusCode::PRECONDITION_FAILED)
            .header(header::ETAG, etag)
            .body(Body::empty())
            .unwrap_or_else(|e| internal(e.to_string()).into_response());
    }

    // ── Range request ───────────────────────────────────────────────────────
    if let Some(range_val) = req_headers.get(header::RANGE) {
        let range_str = match range_val.to_str() {
            Ok(s) => s,
            Err(_) => return bad_request("invalid Range header encoding").into_response(),
        };

        match parse_ranges(range_str, file_size).as_deref() {
            None => {
                // 416 Range Not Satisfiable
                return axum::http::Response::builder()
                    .status(StatusCode::RANGE_NOT_SATISFIABLE)
                    .header(header::CONTENT_RANGE, format!("bytes */{file_size}"))
                    .body(Body::empty())
                    .unwrap_or_else(|e| internal(e.to_string()).into_response());
            }
            Some(&[(start, end)]) => {
                use tokio::io::{AsyncReadExt as _, AsyncSeekExt as _};
                if let Err(e) = file.seek(std::io::SeekFrom::Start(start)).await {
                    return internal(e.to_string()).into_response();
                }
                let len = end - start + 1;
                let limited = file.take(len);
                return axum::http::Response::builder()
                    .status(StatusCode::PARTIAL_CONTENT)
                    .header(header::CONTENT_TYPE, mime)
                    .header(header::CONTENT_LENGTH, len)
                    .header(
                        header::CONTENT_RANGE,
                        format!("bytes {start}-{end}/{file_size}"),
                    )
                    .header(header::ACCEPT_RANGES, "bytes")
                    .header(header::ETAG, etag)
                    .body(Body::from_stream(ReaderStream::new(limited)))
                    .unwrap_or_else(|e| internal(e.to_string()).into_response());
            }
            Some(ranges) => return byteranges(file, ranges, file_size, mime, etag),
        }
    }

    // ── Full file ────────────────────────────────────────────────────────────
    axum::http::Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, mime)
        .header(header::CONTENT_LENGTH, file_size)
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::ETAG, etag)
        .body(Body::from_stream(ReaderStream::new(file)))
        .unwrap_or_else(|e| internal(e.to_string()).into_response())
}

/// Whether an `If-Match` header, if any, names `etag` or is `*` (RFC 9110 §13.1.1): a client
/// reading a file in parts sends its first answer's tag, so a part of a changed file is refused
/// rather than mixed with the old file's parts.
fn if_match(headers: &axum::http::HeaderMap, etag: &str) -> bool {
    let mut asked = headers
        .get_all(header::IF_MATCH)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .map(str::trim)
        .peekable();
    asked.peek().is_none() || asked.any(|tag| tag == "*" || tag == etag)
}

// ---------------------------------------------------------------------------
// Several ranges: one multipart/byteranges answer (RFC 9110 §14.6), so a client
// that lacks several parts of a file (a zip's entries) asks for them together
// ---------------------------------------------------------------------------

enum Piece {
    Text(bytes::Bytes),
    Range { start: u64, len: u64 },
}

struct Parts {
    file: tokio::fs::File,
    pieces: std::collections::VecDeque<Piece>,
    left: u64,
}

const CHUNK: u64 = 64 * 1024;

fn byteranges(
    file: tokio::fs::File,
    ranges: &[(u64, u64)],
    file_size: u64,
    mime: &str,
    etag: String,
) -> Response {
    use std::hash::{BuildHasher as _, Hasher as _};
    // Random per answer, so a file can't hold the boundary its parts are split by.
    let random = std::collections::hash_map::RandomState::new()
        .build_hasher()
        .finish();
    let boundary = format!("fsd-{random:016x}");
    let mut pieces = std::collections::VecDeque::with_capacity(ranges.len() * 2 + 1);
    let mut length = 0;
    for (i, &(start, end)) in ranges.iter().enumerate() {
        let head = format!(
            "{}--{boundary}\r\nContent-Type: {mime}\r\nContent-Range: bytes {start}-{end}/{file_size}\r\n\r\n",
            if i == 0 { "" } else { "\r\n" },
        );
        length += head.len() as u64 + end - start + 1;
        pieces.push_back(Piece::Text(head.into()));
        pieces.push_back(Piece::Range {
            start,
            len: end - start + 1,
        });
    }
    let tail = format!("\r\n--{boundary}--\r\n");
    length += tail.len() as u64;
    pieces.push_back(Piece::Text(tail.into()));

    let parts = Parts {
        file,
        pieces,
        left: 0,
    };
    axum::http::Response::builder()
        .status(StatusCode::PARTIAL_CONTENT)
        .header(
            header::CONTENT_TYPE,
            format!("multipart/byteranges; boundary={boundary}"),
        )
        .header(header::CONTENT_LENGTH, length)
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::ETAG, etag)
        .body(Body::from_stream(futures::stream::unfold(parts, next_part)))
        .unwrap_or_else(|e| internal(e.to_string()).into_response())
}

async fn next_part(mut p: Parts) -> Option<(std::io::Result<bytes::Bytes>, Parts)> {
    use tokio::io::{AsyncReadExt as _, AsyncSeekExt as _};
    loop {
        if p.left > 0 {
            let mut buf = vec![0; p.left.min(CHUNK) as usize];
            let got = match p.file.read(&mut buf).await {
                Ok(0) => Err(std::io::ErrorKind::UnexpectedEof.into()),
                Ok(n) => {
                    buf.truncate(n);
                    p.left -= n as u64;
                    Ok(buf.into())
                }
                Err(e) => Err(e),
            };
            if got.is_err() {
                // The file shrank or failed: the answer ends short of its length.
                p.pieces.clear();
                p.left = 0;
            }
            return Some((got, p));
        }
        match p.pieces.pop_front()? {
            Piece::Text(text) => return Some((Ok(text), p)),
            Piece::Range { start, len } => {
                if let Err(e) = p.file.seek(std::io::SeekFrom::Start(start)).await {
                    p.pieces.clear();
                    return Some((Err(e), p));
                }
                p.left = len;
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Directory listing helper - called by read_handler when path is a dir
// ---------------------------------------------------------------------------

async fn list_dir(path: &Path) -> Response {
    let mut rd = match tokio::fs::read_dir(path).await {
        Ok(rd) => rd,
        Err(e) => return internal(e.to_string()).into_response(),
    };
    let mut entries: Vec<DirEntry> = Vec::new();
    loop {
        match rd.next_entry().await {
            Ok(Some(entry)) => {
                let meta = match entry.metadata().await {
                    Ok(m) => m,
                    Err(_) => continue,
                };
                let fm = extract_meta(&meta);
                entries.push(DirEntry {
                    name: entry.file_name().to_string_lossy().into_owned(),
                    path: entry.path().to_string_lossy().into_owned(),
                    is_dir: fm.is_dir,
                    size: (!fm.is_dir).then_some(fm.size),
                    mtime_secs: fm.mtime_secs,
                });
            }
            Ok(None) => break,
            Err(e) => return internal(e.to_string()).into_response(),
        }
    }
    Json(entries).into_response()
}
