//! GET /fs/thumb?path=[&size=N]: a picture made small, for the web page's thumbnails, so a grid
//! of photos doesn't fetch and decode each whole. JPEG, or PNG when the picture has transparency;
//! `size` (16 to 1024, 256 when not given) is the longest side, and a picture already that small is
//! sent as it is, made again. Its tag is the file's and the size asked, and the browser keeps it a
//! day. Pictures are decoded a few at a time (a grid asks for dozens at once), each with a cap on
//! what decoding it may take, so a huge or broken one can't take the daemon's memory.

use std::sync::LazyLock;

use axum::{
    body::Body,
    extract::Query,
    http::{header, HeaderMap, StatusCode},
    response::{IntoResponse, Response},
};
use serde::Deserialize;
use tokio::sync::Semaphore;

use super::common::{bad_request, extract_meta, file_etag, internal, not_found, validate_path};

#[derive(Deserialize)]
pub(super) struct ThumbParam {
    path: Option<String>,
    size: Option<u32>,
}

/// The longest side when none is asked for.
const SIZE: u32 = 256;
/// What decoding one picture may take: a 100-megapixel photo fits.
const MOST_BYTES: u64 = 512 * 1024 * 1024;
/// Files larger than this aren't decoded.
const MOST_FILE: u64 = 200 * 1024 * 1024;

/// Pictures decoded at once: half the cores, at least one.
static DECODING: LazyLock<Semaphore> = LazyLock::new(|| {
    let n = std::thread::available_parallelism().map_or(2, |n| n.get());
    Semaphore::new((n / 2).max(1))
});

pub(super) async fn thumb_handler(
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
            return not_found(format!("path not found: {raw}")).into_response()
        }
        Err(e) => return internal(e.to_string()).into_response(),
    };
    let fm = extract_meta(&meta);
    if fm.is_dir {
        return bad_request("a folder has no thumbnail").into_response();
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
        Ok(Ok(m)) => m,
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

/// The picture at `path` with its longest side at most `size`, encoded, and its type.
fn make(path: &std::path::Path, size: u32) -> Result<(Vec<u8>, &'static str), String> {
    let mut reader = image::ImageReader::open(path)
        .map_err(|e| e.to_string())?
        .with_guessed_format()
        .map_err(|e| e.to_string())?;
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(MOST_BYTES);
    reader.limits(limits);
    let img = reader.decode().map_err(|e| e.to_string())?;
    let small = if img.width() > size || img.height() > size {
        img.thumbnail(size, size)
    } else {
        img
    };
    let mut out = std::io::Cursor::new(Vec::new());
    if small.color().has_alpha() {
        small
            .write_to(&mut out, image::ImageFormat::Png)
            .map_err(|e| e.to_string())?;
        Ok((out.into_inner(), "image/png"))
    } else {
        let rgb = small.into_rgb8();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 82)
            .encode_image(&rgb)
            .map_err(|e| e.to_string())?;
        Ok((out.into_inner(), "image/jpeg"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_is_made_small_and_one_with_transparency_stays_png() {
        let dir = std::env::temp_dir().join(format!("fsd-thumb-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let photo = dir.join("photo.png");
        image::RgbImage::from_pixel(1200, 600, image::Rgb([200, 30, 30]))
            .save(&photo)
            .unwrap();
        let (bytes, kind) = make(&photo, 256).unwrap();
        assert_eq!(kind, "image/jpeg");
        let back = image::load_from_memory(&bytes).unwrap();
        assert_eq!((back.width(), back.height()), (256, 128));

        let icon = dir.join("icon.png");
        image::RgbaImage::from_pixel(64, 64, image::Rgba([0, 0, 0, 0]))
            .save(&icon)
            .unwrap();
        let (bytes, kind) = make(&icon, 256).unwrap();
        assert_eq!(kind, "image/png");
        let back = image::load_from_memory(&bytes).unwrap();
        assert_eq!((back.width(), back.height()), (64, 64));

        let text = dir.join("not.png");
        std::fs::write(&text, b"not a picture").unwrap();
        assert!(make(&text, 256).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
