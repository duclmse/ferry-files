//! `/fs/zip`: any zip file's directory, without indexing the zip first (the
//! archive routes serve registered zips only). fsd unpacks nothing here: each
//! entry's offset, sizes and checksum let a client fetch its bytes with
//! `/fs/read` and unpack them itself.

use std::io::{self, BufReader};
use std::path::Path;

use axum::{
    extract::Query,
    http::{header, HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use serde::Deserialize;
use serde_json::{json, Value};
use zip::{CompressionMethod, ZipArchive};

use super::common::{
    bad_request, extract_meta, file_etag, if_match, internal, not_found, validate_path, ErrorBody,
};

#[derive(Deserialize)]
pub(super) struct ZipParam {
    path: Option<String>,
}

type Failure = (StatusCode, Json<ErrorBody>);

/// The zip at `path`'s entries, folders left out, and the file's version.
fn listing(path: &Path, raw: &str) -> Result<(Value, String), Failure> {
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
    let zip = ZipArchive::new(BufReader::new(file)).map_err(|e| {
        bad_request(format!(
            "{raw} can't be read as a zip file: it isn't one, or it's damaged ({e})"
        ))
    })?;
    let dir = zip.metadata();
    let entries: Vec<Value> = (0..dir.len())
        .filter_map(|i| {
            let e = dir.entry(i).ok()?;
            if e.is_dir() {
                return None;
            }
            let name = match e.name() {
                Ok(n) => n.into_owned(),
                Err(_) => String::from_utf8_lossy(e.name_raw()).into_owned(),
            };
            // The methods a client is expected to unpack; any other is named only.
            let method = match e.compression() {
                CompressionMethod::Stored => Some(0),
                CompressionMethod::Deflated => Some(8),
                _ => None,
            };
            Some(json!({
                "index": i,
                "filename": name,
                "compression": e.compression().to_string(),
                "method": method,
                "encrypted": e.encrypted(),
                "compressedSize": e.compressed_size(),
                "uncompressedSize": e.size(),
                "offset": e.header_start(),
                "crc": e.crc32(),
            }))
        })
        .collect();
    Ok((json!({ "entries": entries }), etag))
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

    let listed = {
        let raw = raw.clone();
        tokio::task::spawn_blocking(move || listing(&path, &raw)).await
    };
    let (list, etag) = match listed {
        Ok(Ok(l)) => l,
        Ok(Err(f)) => return f.into_response(),
        Err(e) => return internal(e.to_string()).into_response(),
    };

    if !if_match(&req_headers, &etag) {
        return (StatusCode::PRECONDITION_FAILED, [(header::ETAG, etag)]).into_response();
    }
    ([(header::ETAG, etag)], Json(list)).into_response()
}
