//! GET /fs/thumb?path=[&size=N]: a picture made small, for the web page's thumbnails, so a grid
//! of photos doesn't fetch and decode each whole. JPEG, or PNG when the picture has transparency;
//! `size` (16 to 1024, 256 when not given) is the longest side, and a picture already that small is
//! sent as it is, made again. Its tag is the file's and the size asked, and the browser keeps it a
//! day. Pictures are decoded a few at a time (a grid asks for dozens at once), each with a cap on
//! what decoding it may take, so a huge or broken one can't take the daemon's memory.

use axum::{
    body::Body,
    extract::{Query, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
};
use serde::Deserialize;

use crate::api::files::thumbnail::{DECODING, MOST_FILE, SIZE, make};
use crate::api::rest::AppState;

use super::common::{bad_request, extract_meta, file_etag, internal, not_found, validate_path};

#[derive(Deserialize)]
pub(super) struct ThumbParam {
    path: Option<String>,
    size: Option<u32>,
}

pub(super) async fn thumb_handler(
    State(state): State<AppState>,
    Query(params): Query<ThumbParam>,
    headers: HeaderMap,
) -> Response {
    let raw = match params.path {
        Some(p) if !p.is_empty() => p,
        _ => return bad_request("missing 'path' parameter").into_response(),
    };
    let path = match validate_path(&raw) {
        Ok(p) => p,
        Err(e) => return bad_request(e).into_response(),
    };
    let size = params.size.unwrap_or(SIZE).clamp(16, 1024);
    let meta = match std::fs::metadata(&path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return not_found(format!("path not found: {raw}")).into_response();
        }
        Err(e) => return internal(e.to_string()).into_response(),
    };
    let fm = extract_meta(&meta);
    if fm.is_dir {
        return bad_request("a folder has no thumbnail").into_response();
    }
    // A thumbnail is the picture's content, small: handed out only as the file would be.
    if !state.config.read().await.api.downloads {
        return super::common::downloads_off().into_response();
    }
    if fm.size > MOST_FILE {
        return unsupported("too large to make a thumbnail of");
    }
    let file_tag = file_etag(fm.mtime_secs, fm.size);
    let etag = format!("{}-{size}\"", file_tag.trim_end_matches('"'));
    let cached = headers
        .get_all(header::IF_NONE_MATCH)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .any(|t| t.trim() == etag);
    if cached {
        return Response::builder()
            .status(StatusCode::NOT_MODIFIED)
            .header(header::ETAG, &etag)
            .body(Body::empty())
            .unwrap_or_else(|e| internal(e.to_string()).into_response());
    }
    let Ok(_turn) = DECODING.acquire().await else {
        return internal("thumbnails stopped").into_response();
    };
    let made = tokio::task::spawn_blocking(move || make(&path, size)).await;
    let (bytes, kind) = match made {
        Ok(Ok(t)) => (t.bytes, t.mime),
        Ok(Err(e)) => return unsupported(&e),
        Err(e) => return internal(e.to_string()).into_response(),
    };
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, kind)
        .header(header::CONTENT_LENGTH, bytes.len())
        .header(header::ETAG, etag)
        .header(header::CACHE_CONTROL, "private, max-age=86400")
        .body(Body::from(bytes))
        .unwrap_or_else(|e| internal(e.to_string()).into_response())
}

/// 415: what the page shows its icon for instead.
fn unsupported(why: &str) -> Response {
    (
        StatusCode::UNSUPPORTED_MEDIA_TYPE,
        axum::Json(serde_json::json!({ "error": why })),
    )
        .into_response()
}
