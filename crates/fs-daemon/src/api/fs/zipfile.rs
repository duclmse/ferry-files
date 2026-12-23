//! `/fs/zip`: any zip file's directory, without indexing the zip first (the
//! archive routes serve registered zips only). fsd unpacks nothing here: each
//! entry's offset, sizes and checksum let a client fetch its bytes with
//! `/fs/read` and unpack them itself.

use std::io::{self, BufReader};
use std::path::Path;

use axum::{
    Json,
    extract::Query,
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
};
use ferry_zip::Zip;
use serde::Deserialize;
use serde_json::{Value, json};

use super::common::{
    ErrorBody, bad_request, extract_meta, file_etag, if_match, internal, not_found, validate_path,
};

#[derive(Deserialize)]
pub(super) struct ZipParam {
    path: Option<String>,
}

/// The method number an entry encrypted with AES has in the zip's directory.
const AES: u16 = 99;

/// What a zip's method number is called.
fn method_name(method: u16) -> &'static str {
    match method {
        0 => "Stored",
        1 => "Shrink",
        2 => "Reduce(1)",
        3 => "Reduce(2)",
        4 => "Reduce(3)",
        5 => "Reduce(4)",
        6 => "Implode",
        8 => "Deflated",
        9 => "Deflate64",
        12 => "Bzip2",
        14 => "Lzma",
        93 => "Zstd",
        95 => "Xz",
        98 => "Ppmd",
        AES => "Aes",
        _ => "Unknown",
    }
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
    let zip = Zip::open(BufReader::new(file)).map_err(|e| {
        bad_request(format!(
            "{raw} can't be read as a zip file: it isn't one, or it's damaged ({e})"
        ))
    })?;
    let entries: Vec<Value> = zip
        .entries
        .iter()
        .enumerate()
        .filter(|(_, e)| !e.is_dir())
        .map(|(i, e)| {
            // An AES entry's data is its encryption's, whatever it's packed with.
            let how = if e.aes() { AES } else { e.method };
            json!({
                "index": i,
                "filename": e.name,
                "compression": method_name(how),
                // The methods a client is expected to unpack; any other is named only.
                "method": matches!(how, 0 | 8).then_some(how),
                "encrypted": e.encrypted(),
                "compressedSize": e.packed,
                "uncompressedSize": e.size,
                "offset": e.offset,
                "crc": e.crc,
            })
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
