use super::common::{MOST_RANGES, parse_ranges, validate_path};
use super::*;
#[cfg(windows)]
use crate::api::files::drives::list_drives;

use axum::{
    body::Body,
    http::{StatusCode, header},
};

fn pct(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 16);
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b'/' | b':' => {
                out.push(b as char)
            }
            other => {
                out.push('%');
                out.push_str(&format!("{other:02X}"));
            }
        }
    }
    out
}

pub(crate) const TEST_TOKEN: &str = "test-token";

// Handler tests are not about auth, so they all arrive authorized unless the
// request already carries its own header.
async fn authorize(mut request: axum::extract::Request) -> axum::extract::Request {
    let headers = request.headers_mut();
    if !headers.contains_key(axum::http::header::AUTHORIZATION) {
        let value = format!("Bearer {TEST_TOKEN}").parse().unwrap();
        headers.insert(axum::http::header::AUTHORIZATION, value);
    }
    request
}

fn make_test_app(state: AppState) -> axum::Router {
    axum::Router::new()
        .merge(router(state.clone()))
        .with_state(state)
        .layer(axum::middleware::map_request(authorize))
}

fn make_unauthorized_app(state: AppState) -> axum::Router {
    axum::Router::new()
        .merge(router(state.clone()))
        .with_state(state)
}

async fn write_status(
    app: axum::Router,
    path: &std::path::Path,
    token: Option<&str>,
) -> StatusCode {
    use tower::ServiceExt;
    let mut request = axum::http::Request::builder()
        .method("PUT")
        .uri(format!("/fs/write?path={}", path.display()));
    if let Some(token) = token {
        request = request.header("authorization", format!("Bearer {token}"));
    }
    app.oneshot(request.body(Body::from("x")).unwrap())
        .await
        .unwrap()
        .status()
}

#[tokio::test]
async fn write_without_token_is_unauthorized() {
    let tmp = tempfile::TempDir::new().unwrap();
    let target = tmp.path().join("f");
    let app = make_unauthorized_app(make_test_state());
    assert_eq!(
        write_status(app, &target, None).await,
        StatusCode::UNAUTHORIZED
    );
    assert!(!target.exists());
}

#[tokio::test]
async fn write_with_wrong_token_is_unauthorized() {
    let tmp = tempfile::TempDir::new().unwrap();
    let target = tmp.path().join("f");
    let app = make_unauthorized_app(make_test_state());
    let status = write_status(app, &target, Some("wrong")).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert!(!target.exists());
}

#[tokio::test]
async fn write_with_token_succeeds() {
    let tmp = tempfile::TempDir::new().unwrap();
    let target = tmp.path().join("f");
    let app = make_unauthorized_app(make_test_state());
    let status = write_status(app, &target, Some(TEST_TOKEN)).await;
    assert_eq!(status, StatusCode::OK);
    assert!(target.exists());
}

#[tokio::test]
async fn writes_are_disabled_until_a_token_is_configured() {
    let tmp = tempfile::TempDir::new().unwrap();
    let target = tmp.path().join("f");
    let state = make_test_state();
    state.config.write().await.api.auth_token_hash = None;
    let app = make_unauthorized_app(state);
    let status = write_status(app, &target, Some(TEST_TOKEN)).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert!(!target.exists());
}

#[tokio::test]
async fn every_mutating_route_requires_the_token() {
    use tower::ServiceExt;
    let routes = [
        ("PUT", "/fs/write?path=/x"),
        ("POST", "/fs/copy"),
        ("POST", "/fs/move"),
        ("DELETE", "/fs/delete?path=/x"),
        ("POST", "/fs/mkdir?path=/x"),
        ("POST", "/fs/restore?path=/x"),
    ];
    for (method, uri) in routes {
        let app = make_unauthorized_app(make_test_state());
        let request = axum::http::Request::builder()
            .method(method)
            .uri(uri)
            .body(Body::empty())
            .unwrap();
        let status = app.oneshot(request).await.unwrap().status();
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{uri}");
    }
}

#[tokio::test]
async fn reading_needs_no_token() {
    use tower::ServiceExt;
    let tmp = tempfile::NamedTempFile::new().unwrap();
    let app = make_unauthorized_app(make_test_state());
    let request = axum::http::Request::builder()
        .uri(format!("/fs/read?path={}", tmp.path().display()))
        .body(Body::empty())
        .unwrap();
    assert_eq!(app.oneshot(request).await.unwrap().status(), StatusCode::OK);
}

// --- validate_path ---

#[test]
fn validate_empty_rejected() {
    assert!(validate_path("").is_err());
}
#[test]
fn validate_relative_rejected() {
    assert!(validate_path("relative/path").is_err());
}
#[test]
fn validate_parent_component_rejected() {
    assert!(validate_path("/some/../etc/passwd").is_err());
}
#[test]
fn validate_absolute_clean_path_accepted() {
    #[cfg(unix)]
    assert!(validate_path("/absolute/clean/path").is_ok());
    #[cfg(windows)]
    assert!(validate_path(r"C:\Users\user\file.txt").is_ok());
}

// --- parse_range ---

#[test]
fn parse_range_simple() {
    assert_eq!(parse_range("bytes=0-99", 200), Some((0, 99)));
    assert_eq!(parse_range("bytes=100-199", 200), Some((100, 199)));
}

#[test]
fn parse_range_open_end() {
    assert_eq!(parse_range("bytes=50-", 100), Some((50, 99)));
}

#[test]
fn parse_range_suffix() {
    assert_eq!(parse_range("bytes=-10", 100), Some((90, 99)));
}

#[test]
fn parse_range_clamps_to_file_end() {
    assert_eq!(parse_range("bytes=0-999", 100), Some((0, 99)));
}

#[test]
fn parse_range_start_beyond_eof_is_none() {
    assert_eq!(parse_range("bytes=200-300", 100), None);
}

#[test]
fn parse_range_multi_range_unsupported() {
    assert_eq!(parse_range("bytes=0-99,200-299", 400), None);
}

#[test]
fn parse_ranges_reads_each_and_leaves_out_those_past_the_end() {
    assert_eq!(
        parse_ranges("bytes=0-9, 20-29,-5,500-600", 100),
        Some(vec![(0, 9), (20, 29), (95, 99)])
    );
    assert_eq!(parse_ranges("bytes=200-300", 100), None);
    assert_eq!(parse_ranges("bytes=0-9,x-2", 100), None);
    assert_eq!(parse_ranges("bytes=0-9,-", 100), None);
}

#[test]
fn parse_ranges_refuses_overlaps_and_too_many() {
    assert_eq!(parse_ranges("bytes=0-9,5-20", 100), None);
    assert_eq!(parse_ranges("bytes=50-,0-60", 100), None);
    let many = |n: usize| {
        let specs: Vec<String> = (0..n).map(|i| format!("{i}-{i}")).collect();
        format!("bytes={}", specs.join(","))
    };
    assert_eq!(
        parse_ranges(&many(MOST_RANGES), 1000).map(|r| r.len()),
        Some(MOST_RANGES)
    );
    assert_eq!(parse_ranges(&many(MOST_RANGES + 1), 1000), None);
}

#[tokio::test]
async fn with_downloads_off_a_file_is_described_and_never_handed_out() {
    use tower::ServiceExt;
    let state = make_test_state();
    state.config.write().await.api.downloads = false;
    let app = make_test_app(state);
    let tmp = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(tmp.path(), b"secret").unwrap();
    let path = pct(&tmp.path().to_string_lossy());
    let get = |method: &str, uri: String| {
        axum::http::Request::builder()
            .method(method)
            .uri(uri)
            .body(Body::empty())
            .unwrap()
    };
    let resp = app
        .clone()
        .oneshot(get("GET", format!("/fs/read?path={path}")))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    let resp = app
        .clone()
        .oneshot(get("HEAD", format!("/fs/read?path={path}")))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let folder = pct(&tmp.path().parent().unwrap().to_string_lossy());
    let resp = app
        .clone()
        .oneshot(get("GET", format!("/fs/read?path={folder}")))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK, "folders are still listed");
    let resp = app
        .oneshot(get("GET", format!("/fs/thumb?path={path}")))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::FORBIDDEN, "nor its thumbnail");
}

#[tokio::test]
async fn ranges_come_back_as_the_parts_of_one_answer() {
    use tower::ServiceExt;
    let app = make_test_app(make_test_state());
    let tmp = tempfile::NamedTempFile::new().unwrap();
    let content: Vec<u8> = (0..200_000u32).map(|i| (i % 251) as u8).collect();
    std::fs::write(tmp.path(), &content).unwrap();
    let path = tmp.path().to_string_lossy().into_owned();

    let req = axum::http::Request::builder()
        .uri(format!("/fs/read?path={}", pct(&path)))
        .header(header::RANGE, "bytes=150000-199990, 2-5,-3")
        .body(Body::empty())
        .unwrap();
    let resp = app.oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::PARTIAL_CONTENT);
    let kind = resp.headers()[header::CONTENT_TYPE]
        .to_str()
        .unwrap()
        .to_owned();
    let boundary = kind
        .strip_prefix("multipart/byteranges; boundary=")
        .unwrap()
        .to_owned();
    let length: usize = resp.headers()[header::CONTENT_LENGTH]
        .to_str()
        .unwrap()
        .parse()
        .unwrap();
    let body = axum::body::to_bytes(resp.into_body(), usize::MAX)
        .await
        .unwrap();
    assert_eq!(body.len(), length);

    // Each part: its boundary, its headers, a blank line and the bytes its Content-Range names.
    let mut at = 0;
    let mut parts = Vec::new();
    for _ in 0..3 {
        let start = if at == 0 { 0 } else { 2 };
        let mark = format!("--{boundary}\r\n");
        assert_eq!(&body[at + start..at + start + mark.len()], mark.as_bytes());
        at += start + mark.len();
        let head_end = at
            + body[at..]
                .windows(4)
                .position(|w| w == b"\r\n\r\n")
                .unwrap();
        let head = std::str::from_utf8(&body[at..head_end]).unwrap();
        let range = head
            .lines()
            .find_map(|l| l.strip_prefix("Content-Range: bytes "))
            .unwrap();
        let (span, total) = range.split_once('/').unwrap();
        assert_eq!(total, "200000");
        let (a, b) = span.split_once('-').unwrap();
        let (a, b): (usize, usize) = (a.parse().unwrap(), b.parse().unwrap());
        at = head_end + 4;
        assert_eq!(&body[at..at + b - a + 1], &content[a..=b]);
        at += b - a + 1;
        parts.push((a, b));
    }
    assert_eq!(parts, [(150_000, 199_990), (2, 5), (199_997, 199_999)]);
    assert_eq!(&body[at..], format!("\r\n--{boundary}--\r\n").as_bytes());
}

#[tokio::test]
async fn a_changed_file_fails_if_match() {
    use tower::ServiceExt;
    let app = make_test_app(make_test_state());
    let tmp = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(tmp.path(), b"0123456789").unwrap();
    let path = tmp.path().to_string_lossy().into_owned();
    let read = |if_match: &str| {
        axum::http::Request::builder()
            .uri(format!("/fs/read?path={}", pct(&path)))
            .header(header::RANGE, "bytes=0-1")
            .header(header::IF_MATCH, if_match)
            .body(Body::empty())
            .unwrap()
    };
    let first = app.clone().oneshot(read("*")).await.unwrap();
    assert_eq!(first.status(), StatusCode::PARTIAL_CONTENT);
    let etag = first.headers()[header::ETAG].to_str().unwrap().to_owned();
    let same = app
        .clone()
        .oneshot(read(&format!("\"x\", {etag}")))
        .await
        .unwrap();
    assert_eq!(same.status(), StatusCode::PARTIAL_CONTENT);

    std::fs::write(tmp.path(), b"0123456789 and more").unwrap();
    let changed = app.oneshot(read(&etag)).await.unwrap();
    assert_eq!(changed.status(), StatusCode::PRECONDITION_FAILED);
    assert_ne!(changed.headers()[header::ETAG].to_str().unwrap(), etag);
}

#[tokio::test]
async fn overlapping_ranges_are_refused() {
    use tower::ServiceExt;
    let app = make_test_app(make_test_state());
    let tmp = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(tmp.path(), b"0123456789").unwrap();
    let path = tmp.path().to_string_lossy().into_owned();
    let req = axum::http::Request::builder()
        .uri(format!("/fs/read?path={}", pct(&path)))
        .header(header::RANGE, "bytes=0-5,3-8")
        .body(Body::empty())
        .unwrap();
    let resp = app.oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::RANGE_NOT_SATISFIABLE);
    assert_eq!(resp.headers()[header::CONTENT_RANGE], "bytes */10");
}

// --- HEAD ---

#[tokio::test]
async fn head_returns_content_length_and_custom_headers() {
    use tower::ServiceExt;
    let state = make_test_state();
    let app = make_test_app(state);

    let tmp = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(tmp.path(), b"1234567890").unwrap();
    let path = tmp.path().to_string_lossy().into_owned();

    let req = axum::http::Request::builder()
        .method("HEAD")
        .uri(format!("/fs/read?path={}", pct(&path)))
        .body(Body::empty())
        .unwrap();
    let resp = app.oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);

    let cl: u64 = resp
        .headers()
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse().ok())
        .expect("Content-Length header");
    assert_eq!(cl, 10);

    assert!(resp.headers().contains_key("X-File-Size"));
    assert!(resp.headers().contains_key("X-File-Mtime"));
    assert!(resp.headers().contains_key("X-File-Is-Dir"));
    assert_eq!(
        resp.headers()
            .get("Accept-Ranges")
            .and_then(|v| v.to_str().ok()),
        Some("bytes")
    );
    assert!(resp.headers().contains_key("ETag"));

    let body = axum::body::to_bytes(resp.into_body(), usize::MAX)
        .await
        .unwrap();
    assert!(body.is_empty(), "HEAD response body must be empty");
}

// --- GET full + Range ---

#[tokio::test]
async fn write_then_read_roundtrip() {
    use tower::ServiceExt;
    let state = make_test_state();
    let app = make_test_app(state);
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("new.txt").to_string_lossy().into_owned();
    let content = b"hello filesystem api";

    let put = axum::http::Request::builder()
        .method("PUT")
        .uri(format!("/fs/write?path={}", pct(&path)))
        .body(Body::from(content.as_slice()))
        .unwrap();
    assert_eq!(
        app.clone().oneshot(put).await.unwrap().status(),
        StatusCode::OK
    );

    let get = axum::http::Request::builder()
        .uri(format!("/fs/read?path={}", pct(&path)))
        .body(Body::empty())
        .unwrap();
    let resp = app.oneshot(get).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(
        resp.headers()
            .get("Accept-Ranges")
            .and_then(|v| v.to_str().ok()),
        Some("bytes")
    );
    let body = axum::body::to_bytes(resp.into_body(), usize::MAX)
        .await
        .unwrap();
    assert_eq!(&body[..], content as &[u8]);
}

#[tokio::test]
async fn range_request_returns_206() {
    use tower::ServiceExt;
    let state = make_test_state();
    let app = make_test_app(state);
    let tmp = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(tmp.path(), b"0123456789").unwrap();
    let path = tmp.path().to_string_lossy().into_owned();

    let req = axum::http::Request::builder()
        .uri(format!("/fs/read?path={}", pct(&path)))
        .header(header::RANGE, "bytes=2-5")
        .body(Body::empty())
        .unwrap();
    let resp = app.oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::PARTIAL_CONTENT);

    let cr = resp
        .headers()
        .get(header::CONTENT_RANGE)
        .and_then(|v| v.to_str().ok())
        .unwrap();
    assert_eq!(cr, "bytes 2-5/10");

    let body = axum::body::to_bytes(resp.into_body(), usize::MAX)
        .await
        .unwrap();
    assert_eq!(&body[..], b"2345");
}

#[tokio::test]
async fn range_request_suffix_form() {
    use tower::ServiceExt;
    let state = make_test_state();
    let app = make_test_app(state);
    let tmp = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(tmp.path(), b"0123456789").unwrap();
    let path = tmp.path().to_string_lossy().into_owned();

    let req = axum::http::Request::builder()
        .uri(format!("/fs/read?path={}", pct(&path)))
        .header(header::RANGE, "bytes=-3")
        .body(Body::empty())
        .unwrap();
    let resp = app.oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::PARTIAL_CONTENT);
    let body = axum::body::to_bytes(resp.into_body(), usize::MAX)
        .await
        .unwrap();
    assert_eq!(&body[..], b"789");
}

#[tokio::test]
async fn range_beyond_eof_returns_416() {
    use tower::ServiceExt;
    let state = make_test_state();
    let app = make_test_app(state);
    let tmp = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(tmp.path(), b"short").unwrap();
    let path = tmp.path().to_string_lossy().into_owned();

    let req = axum::http::Request::builder()
        .uri(format!("/fs/read?path={}", pct(&path)))
        .header(header::RANGE, "bytes=1000-2000")
        .body(Body::empty())
        .unwrap();
    let resp = app.oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::RANGE_NOT_SATISFIABLE);
}

// --- read 404 ---

#[tokio::test]
async fn read_nonexistent_is_404() {
    use tower::ServiceExt;
    let state = make_test_state();
    let app = make_test_app(state);
    #[cfg(unix)]
    let path = "/nonexistent/that/does/not/exist.txt";
    #[cfg(windows)]
    let path = r"C:\nonexistent\that\does\not\exist.txt";
    let req = axum::http::Request::builder()
        .uri(format!("/fs/read?path={}", pct(path)))
        .body(Body::empty())
        .unwrap();
    assert_eq!(
        app.oneshot(req).await.unwrap().status(),
        StatusCode::NOT_FOUND
    );
}

// --- copy / move / delete / mkdir ---

#[tokio::test]
async fn copy_file() {
    use tower::ServiceExt;
    let state = make_test_state();
    let app = make_test_app(state);
    let src_tmp = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(src_tmp.path(), b"copy me").unwrap();
    let dst_tmp = tempfile::NamedTempFile::new().unwrap();
    let dst_path = dst_tmp.path().to_string_lossy().into_owned();

    let body = serde_json::json!({ "from": src_tmp.path().to_string_lossy(), "to": dst_path });
    let req = axum::http::Request::builder()
        .method("POST")
        .uri("/fs/copy?replace=true")
        .header("content-type", "application/json")
        .body(Body::from(serde_json::to_vec(&body).unwrap()))
        .unwrap();
    assert_eq!(app.oneshot(req).await.unwrap().status(), StatusCode::OK);
    assert_eq!(std::fs::read(dst_path).unwrap(), b"copy me");
}

#[tokio::test]
async fn copy_stream_returns_sse() {
    use tower::ServiceExt;
    let state = make_test_state();
    let app = make_test_app(state);
    let src_tmp = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(src_tmp.path(), b"stream copy").unwrap();
    let dst_tmp = tempfile::tempdir().unwrap();
    let dst_path = dst_tmp.path().join("copy").to_string_lossy().into_owned();

    let body = serde_json::json!({ "from": src_tmp.path().to_string_lossy(), "to": dst_path });
    let req = axum::http::Request::builder()
        .method("POST")
        .uri("/fs/copy?stream=true")
        .header("content-type", "application/json")
        .body(Body::from(serde_json::to_vec(&body).unwrap()))
        .unwrap();
    let resp = app.oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let ct = resp
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    assert!(
        ct.contains("text/event-stream"),
        "expected SSE content type, got: {ct}"
    );
}

async fn send(app: &axum::Router, method: &str, uri: String, body: Body) -> StatusCode {
    use tower::ServiceExt;
    let req = axum::http::Request::builder()
        .method(method)
        .uri(uri)
        .header("content-type", "application/json")
        .body(body)
        .unwrap();
    app.clone().oneshot(req).await.unwrap().status()
}

fn from_to(from: &std::path::Path, to: &std::path::Path) -> Body {
    Body::from(
        serde_json::to_vec(&serde_json::json!({
            "from": from.to_string_lossy(), "to": to.to_string_lossy()
        }))
        .unwrap(),
    )
}

#[tokio::test]
async fn a_taken_name_is_refused_unless_replace_is_asked_for() {
    let app = make_test_app(make_test_state());
    let dir = tempfile::tempdir().unwrap();
    let (a, b) = (dir.path().join("a.txt"), dir.path().join("b.txt"));
    std::fs::write(&a, "a").unwrap();
    std::fs::write(&b, "b").unwrap();
    let b_q = pct(&b.to_string_lossy());

    let put = |q: &str| format!("/fs/write?path={b_q}{q}");
    assert_eq!(
        send(&app, "PUT", put(""), Body::from("new")).await,
        StatusCode::CONFLICT
    );
    for uri in [
        "/fs/copy",
        "/fs/copy?stream=true",
        "/fs/move",
        "/fs/move?stream=true",
    ] {
        assert_eq!(
            send(&app, "POST", uri.into(), from_to(&a, &b)).await,
            StatusCode::CONFLICT,
            "{uri}"
        );
    }
    assert_eq!(std::fs::read_to_string(&b).unwrap(), "b");
    assert_eq!(std::fs::read_to_string(&a).unwrap(), "a");

    assert_eq!(
        send(&app, "PUT", put("&replace=true"), Body::from("new")).await,
        StatusCode::OK
    );
    assert_eq!(std::fs::read_to_string(&b).unwrap(), "new");
    assert_eq!(
        send(
            &app,
            "POST",
            "/fs/move?replace=true".into(),
            from_to(&a, &b)
        )
        .await,
        StatusCode::OK
    );
    assert_eq!(std::fs::read_to_string(&b).unwrap(), "a");
    assert!(!a.exists());
}

#[tokio::test]
async fn a_folder_is_not_moved_or_copied_onto_another() {
    let app = make_test_app(make_test_state());
    let dir = tempfile::tempdir().unwrap();
    let (x, y) = (dir.path().join("x"), dir.path().join("y"));
    std::fs::create_dir_all(&x).unwrap();
    std::fs::create_dir_all(&y).unwrap();
    std::fs::write(x.join("in.txt"), "x").unwrap();
    for uri in ["/fs/copy", "/fs/move"] {
        assert_eq!(
            send(&app, "POST", uri.into(), from_to(&x, &y)).await,
            StatusCode::CONFLICT,
            "{uri}"
        );
    }
    assert!(std::fs::read_dir(&y).unwrap().next().is_none());
    assert!(x.join("in.txt").exists());
}

#[tokio::test]
async fn a_rename_that_changes_only_case_is_no_conflict() {
    let app = make_test_app(make_test_state());
    let dir = tempfile::tempdir().unwrap();
    let (a, upper) = (dir.path().join("a.txt"), dir.path().join("A.txt"));
    std::fs::write(&a, "a").unwrap();
    assert_eq!(
        send(&app, "POST", "/fs/move".into(), from_to(&a, &upper)).await,
        StatusCode::OK
    );
    let names: Vec<_> = std::fs::read_dir(dir.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, ["A.txt"]);
}

#[tokio::test]
async fn delete_file() {
    use tower::ServiceExt;
    let state = make_test_state();
    let app = make_test_app(state);
    let tmp = tempfile::NamedTempFile::new().unwrap();
    let (_, p) = tmp.keep().unwrap();
    let ps = p.to_string_lossy().into_owned();
    let req = axum::http::Request::builder()
        .method("DELETE")
        .uri(format!("/fs/delete?path={}", pct(&ps)))
        .body(Body::empty())
        .unwrap();
    assert_eq!(app.oneshot(req).await.unwrap().status(), StatusCode::OK);
    assert!(!p.exists());
}

// Moving to the Trash itself isn't tried here: it would fill the Trash of whoever runs the tests.
#[tokio::test]
async fn delete_to_trash_finds_the_path_first() {
    use tower::ServiceExt;
    let app = make_test_app(make_test_state());
    let tmp = tempfile::TempDir::new().unwrap();
    let gone = tmp.path().join("not-there");
    let req = axum::http::Request::builder()
        .method("DELETE")
        .uri(format!(
            "/fs/delete?path={}&trash=true",
            pct(&gone.to_string_lossy())
        ))
        .body(Body::empty())
        .unwrap();
    assert_eq!(
        app.oneshot(req).await.unwrap().status(),
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn restore_leaves_what_is_there_now() {
    use tower::ServiceExt;
    let app = make_test_app(make_test_state());
    let tmp = tempfile::TempDir::new().unwrap();
    let here = tmp.path().join("here.txt");
    std::fs::write(&here, "new").unwrap();
    let req = axum::http::Request::builder()
        .method("POST")
        .uri(format!("/fs/restore?path={}", pct(&here.to_string_lossy())))
        .body(Body::empty())
        .unwrap();
    let response = app.oneshot(req).await.unwrap();
    assert_ne!(response.status(), StatusCode::OK);
    let body = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    assert!(String::from_utf8_lossy(&body).contains("again"));
    assert_eq!(std::fs::read_to_string(&here).unwrap(), "new");
}

/// The `data:` events of a finished server-sent event stream.
async fn sse_events(resp: axum::response::Response) -> Vec<serde_json::Value> {
    let body = axum::body::to_bytes(resp.into_body(), usize::MAX)
        .await
        .unwrap();
    String::from_utf8_lossy(&body)
        .lines()
        .filter_map(|l| l.strip_prefix("data:"))
        .map(|d| serde_json::from_str(d.trim()).unwrap())
        .collect()
}

#[tokio::test]
async fn copy_stream_counts_bytes_too() {
    use tower::ServiceExt;
    let app = make_test_app(make_test_state());
    let tmp = tempfile::TempDir::new().unwrap();
    let src = tmp.path().join("src");
    std::fs::create_dir(&src).unwrap();
    // Over the size whose copy is watched for its bytes.
    let big = vec![7u8; 5 * 1024 * 1024];
    std::fs::write(src.join("big.bin"), &big).unwrap();
    std::fs::write(src.join("small.txt"), b"small").unwrap();
    let dst = tmp.path().join("dst");

    let body = serde_json::json!({ "from": src, "to": dst });
    let req = axum::http::Request::builder()
        .method("POST")
        .uri("/fs/copy?stream=true")
        .header("content-type", "application/json")
        .body(Body::from(serde_json::to_vec(&body).unwrap()))
        .unwrap();
    let events = sse_events(app.oneshot(req).await.unwrap()).await;
    let all = (big.len() + 5) as u64;
    let last = events.last().unwrap();
    assert_eq!(last["done"], true, "{events:?}");
    assert!(last.get("error").is_none(), "{last}");
    assert_eq!(last["total"], 2);
    assert_eq!(last["bytes_total"], all);
    assert_eq!(last["bytes_done"], all);
    assert!(
        events
            .iter()
            .all(|e| e["bytes_done"].as_u64().unwrap() <= all)
    );
    assert_eq!(std::fs::read(dst.join("big.bin")).unwrap(), big);
}

#[cfg(unix)]
#[tokio::test]
async fn delete_stream_removes_a_link_not_what_it_reaches() {
    use tower::ServiceExt;
    let app = make_test_app(make_test_state());
    let tmp = tempfile::TempDir::new().unwrap();
    let kept = tmp.path().join("kept");
    std::fs::create_dir(&kept).unwrap();
    std::fs::write(kept.join("inside.txt"), b"keep").unwrap();
    let link = tmp.path().join("link");
    std::os::unix::fs::symlink(&kept, &link).unwrap();
    let req = axum::http::Request::builder()
        .method("DELETE")
        .uri(format!(
            "/fs/delete?path={}&stream=true",
            pct(&link.to_string_lossy())
        ))
        .body(Body::empty())
        .unwrap();
    let events = sse_events(app.oneshot(req).await.unwrap()).await;
    assert_eq!(events.last().unwrap()["done"], true);
    assert!(link.symlink_metadata().is_err());
    assert!(kept.join("inside.txt").exists());
}

#[tokio::test]
async fn delete_stream_returns_sse() {
    use tower::ServiceExt;
    let state = make_test_state();
    let app = make_test_app(state);
    let tmp = tempfile::NamedTempFile::new().unwrap();
    let (_, p) = tmp.keep().unwrap();
    let ps = p.to_string_lossy().into_owned();
    let req = axum::http::Request::builder()
        .method("DELETE")
        .uri(format!("/fs/delete?path={}&stream=true", pct(&ps)))
        .body(Body::empty())
        .unwrap();
    let resp = app.oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let ct = resp
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    assert!(ct.contains("text/event-stream"), "expected SSE, got: {ct}");
}

#[tokio::test]
async fn mkdir_creates_nested_dirs() {
    use tower::ServiceExt;
    let state = make_test_state();
    let app = make_test_app(state);
    let base = tempfile::TempDir::new().unwrap();
    let new_dir = base.path().join("a").join("b").join("c");
    let ps = new_dir.to_string_lossy().into_owned();
    let req = axum::http::Request::builder()
        .method("POST")
        .uri(format!("/fs/mkdir?path={}", pct(&ps)))
        .body(Body::empty())
        .unwrap();
    assert_eq!(app.oneshot(req).await.unwrap().status(), StatusCode::OK);
    assert!(new_dir.is_dir());
}

#[tokio::test]
async fn move_file() {
    use tower::ServiceExt;
    let state = make_test_state();
    let app = make_test_app(state);
    let dir = tempfile::TempDir::new().unwrap();
    let src = dir.path().join("src.txt");
    let dst = dir.path().join("dst.txt");
    std::fs::write(&src, b"move me").unwrap();

    let body = serde_json::json!({ "from": src.to_string_lossy(), "to": dst.to_string_lossy() });
    let req = axum::http::Request::builder()
        .method("POST")
        .uri("/fs/move")
        .header("content-type", "application/json")
        .body(Body::from(serde_json::to_vec(&body).unwrap()))
        .unwrap();
    assert_eq!(app.oneshot(req).await.unwrap().status(), StatusCode::OK);
    assert!(!src.exists());
    assert_eq!(std::fs::read(&dst).unwrap(), b"move me");
}

// --- drives ---

#[tokio::test]
async fn drives_endpoint_returns_200() {
    use tower::ServiceExt;
    let state = make_test_state();
    let app = make_test_app(state);
    let req = axum::http::Request::builder()
        .uri("/fs/drives")
        .body(Body::empty())
        .unwrap();
    assert_eq!(app.oneshot(req).await.unwrap().status(), StatusCode::OK);
}

#[tokio::test]
async fn drives_response_is_json_array() {
    use tower::ServiceExt;
    let state = make_test_state();
    let app = make_test_app(state);
    let req = axum::http::Request::builder()
        .uri("/fs/drives")
        .body(Body::empty())
        .unwrap();
    let resp = app.oneshot(req).await.unwrap();
    let body = axum::body::to_bytes(resp.into_body(), usize::MAX)
        .await
        .unwrap();
    let drives: Vec<serde_json::Value> =
        serde_json::from_slice(&body).expect("response is JSON array");
    #[cfg(windows)]
    assert!(
        !drives.is_empty(),
        "Windows should enumerate at least one drive"
    );
    #[cfg(not(windows))]
    assert!(
        drives.is_empty(),
        "non-Windows stub should return empty array"
    );
}

#[tokio::test]
async fn volumes_have_their_space_on_every_system() {
    use tower::ServiceExt;
    let app = make_test_app(make_test_state());
    let req = axum::http::Request::builder()
        .uri("/fs/volumes")
        .body(Body::empty())
        .unwrap();
    let resp = app.oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body = axum::body::to_bytes(resp.into_body(), usize::MAX)
        .await
        .unwrap();
    let volumes: Vec<serde_json::Value> = serde_json::from_slice(&body).unwrap();
    assert!(!volumes.is_empty());
    for v in &volumes {
        assert!(v["path"].is_string() && v["name"].is_string(), "{v}");
        assert!(v["total_bytes"].as_u64().unwrap() > 0, "{v}");
    }
}

#[cfg(windows)]
#[tokio::test]
async fn drives_windows_fields_have_expected_shape() {
    use tower::ServiceExt;
    let state = make_test_state();
    let app = make_test_app(state);
    let req = axum::http::Request::builder()
        .uri("/fs/drives")
        .body(Body::empty())
        .unwrap();
    let resp = app.oneshot(req).await.unwrap();
    let body = axum::body::to_bytes(resp.into_body(), usize::MAX)
        .await
        .unwrap();
    let drives: Vec<serde_json::Value> = serde_json::from_slice(&body).unwrap();

    for drive in &drives {
        let letter = drive["letter"].as_str().expect("letter field present");
        assert_eq!(letter.len(), 2, "letter should be 'X:' form, got: {letter}");
        assert!(
            letter.ends_with(':'),
            "letter should end with colon, got: {letter}"
        );
        assert!(
            letter.chars().next().unwrap().is_ascii_uppercase(),
            "drive letter should be uppercase"
        );

        let root = drive["root"].as_str().expect("root field present");
        assert!(
            root.ends_with('\\'),
            "root should end with backslash, got: {root}"
        );
        assert_eq!(&root[..2], letter, "root should start with the same letter");

        let kind = drive["kind"].as_str().expect("kind field present");
        assert!(
            matches!(
                kind,
                "fixed" | "removable" | "network" | "cdrom" | "ramdisk" | "unknown"
            ),
            "unexpected kind value: {kind}"
        );

        // total_bytes and free_bytes are either both present or both absent
        let has_total = !drive["total_bytes"].is_null();
        let has_free = !drive["free_bytes"].is_null();
        assert_eq!(
            has_total, has_free,
            "total_bytes and free_bytes must both be present or both null"
        );
        if has_total {
            assert!(
                drive["total_bytes"].as_u64().unwrap() >= drive["free_bytes"].as_u64().unwrap(),
                "total_bytes must be >= free_bytes"
            );
        }
    }
}

#[cfg(windows)]
#[test]
fn list_drives_c_drive_present() {
    let drives = list_drives();
    assert!(
        drives.iter().any(|d| d.letter == "C:"),
        "C: drive should be present on a Windows system"
    );
}

#[cfg(windows)]
#[test]
fn list_drives_c_drive_has_space_info() {
    let drives = list_drives();
    let c = drives
        .iter()
        .find(|d| d.letter == "C:")
        .expect("C: must be present");
    assert_eq!(c.kind, "fixed", "C: should be a fixed drive");
    let total = c.total_bytes.expect("C: must report total_bytes");
    let free = c.free_bytes.expect("C: must report free_bytes");
    assert!(total > 0, "C: total_bytes must be > 0");
    assert!(total >= free, "C: total_bytes must be >= free_bytes");
}

#[cfg(windows)]
#[test]
fn list_drives_letter_and_root_are_consistent() {
    for drive in list_drives() {
        println!(
            "Drive: letter={}, kind={}, ({}/{})",
            drive.letter,
            drive.kind,
            drive.free_bytes.unwrap_or(0),
            drive.total_bytes.unwrap_or(0)
        );
        assert!(
            drive.root.starts_with(&drive.letter),
            "root '{}' should start with letter '{}'",
            drive.root,
            drive.letter
        );
    }
}

async fn status_of(
    app: axum::Router,
    method: &str,
    uri: String,
    body: axum::body::Body,
) -> StatusCode {
    use tower::ServiceExt;
    let request = axum::http::Request::builder()
        .method(method)
        .uri(uri)
        .header("content-type", "application/json")
        .body(body)
        .unwrap();
    app.oneshot(request).await.unwrap().status()
}

async fn protected_setup() -> (tempfile::TempDir, std::path::PathBuf, axum::Router) {
    let tmp = tempfile::TempDir::new().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let extensions = root.join("app/extensions");
    std::fs::create_dir_all(&extensions).unwrap();
    std::fs::write(root.join("app/config.toml"), "").unwrap();
    let state = make_test_state();
    {
        let mut cfg = state.config.write().await;
        cfg.extensions_dir = Some(extensions);
        cfg.source_path = Some(root.join("app/config.toml"));
    }
    (tmp, root, make_test_app(state))
}

#[tokio::test]
async fn write_into_extensions_dir_is_forbidden() {
    let (_tmp, root, app) = protected_setup().await;
    let target = root.join("app/extensions/evil/run");
    let uri = format!("/fs/write?path={}", target.display());
    let status = status_of(app, "PUT", uri, axum::body::Body::from("x")).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert!(!target.exists());
}

#[tokio::test]
async fn write_to_config_file_is_forbidden() {
    let (_tmp, root, app) = protected_setup().await;
    let uri = format!("/fs/write?path={}", root.join("app/config.toml").display());
    let status = status_of(app, "PUT", uri, axum::body::Body::from("x")).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

#[cfg(windows)]
#[tokio::test]
async fn a_drive_without_its_slash_lists_its_root_but_is_not_changed() {
    let drive = std::env::var("SystemDrive").unwrap();
    let (none, uri) = (axum::body::Body::empty, |r: &str| {
        format!("/fs/{r}?path={drive}")
    });
    let app = || make_test_app(make_test_state());
    assert_eq!(
        status_of(app(), "GET", uri("read"), none()).await,
        StatusCode::OK
    );
    assert_eq!(
        status_of(app(), "HEAD", uri("read"), none()).await,
        StatusCode::OK
    );
    // A folder that can't be there either, should this ever be let through.
    let body = serde_json::json!({ "from": "Z:", "to": "Z:" }).to_string();
    let moved = status_of(
        app(),
        "POST",
        "/fs/move".into(),
        axum::body::Body::from(body),
    )
    .await;
    assert_eq!(moved, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn the_config_file_is_protected_without_an_extensions_dir() {
    let (_tmp, root, _) = protected_setup().await;
    let state = make_test_state();
    state.config.write().await.source_path = Some(root.join("app/config.toml"));
    let uri = format!("/fs/write?path={}", root.join("app/config.toml").display());
    let body = axum::body::Body::from("x");
    let status = status_of(make_test_app(state), "PUT", uri, body).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn moving_a_parent_of_extensions_dir_is_forbidden() {
    let (_tmp, root, app) = protected_setup().await;
    // Built with serde_json: Windows paths hold `\`, which needs escaping.
    let body = serde_json::json!({
        "from": root.join("app"),
        "to": root.join("moved"),
    })
    .to_string();
    let status = status_of(app, "POST", "/fs/move".into(), axum::body::Body::from(body)).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert!(root.join("app/extensions").exists());
}

#[cfg(unix)]
#[tokio::test]
async fn symlink_into_extensions_dir_is_forbidden() {
    let (_tmp, root, app) = protected_setup().await;
    std::os::unix::fs::symlink(root.join("app/extensions"), root.join("link")).unwrap();
    let uri = format!("/fs/write?path={}", root.join("link/evil").display());
    let status = status_of(app, "PUT", uri, axum::body::Body::from("x")).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn unrelated_writes_still_work_when_protected() {
    let (_tmp, root, app) = protected_setup().await;
    let uri = format!("/fs/write?path={}", root.join("other/file").display());
    let status = status_of(app, "PUT", uri, axum::body::Body::from("x")).await;
    assert_eq!(status, StatusCode::OK);
}

pub(crate) fn make_test_state() -> AppState {
    use crate::api::archive::ArchiveRegistry;
    use crate::config::{
        ApiConfig, ArchiveIndexConfig, ArchiveServiceConfig, ContentConfig, ExclusionConfig,
        IndexerConfig, MacroConfig, SearchConfig, StoreConfig,
    };
    use crate::indexer::crawler::IndexMetrics;
    use crate::store::{FileStore, tantivy_store::TantivyStore};
    use std::sync::Arc;

    let tmp = tempfile::TempDir::new().unwrap();
    let tantivy_dir = tmp.path().join("tantivy");
    std::fs::create_dir_all(&tantivy_dir).unwrap();

    let config = crate::config::Config {
        watch_paths: vec![],
        data_dir: tmp.path().to_path_buf(),
        log_dir: tmp.path().to_path_buf(),
        extensions_dir: None,
        source_path: None,
        exclusions: ExclusionConfig::default(),
        content: ContentConfig::default(),
        api: ApiConfig {
            auth_token_hash: Some(blake3::hash(TEST_TOKEN.as_bytes()).to_hex().to_string()),
            ..ApiConfig::default()
        },
        search: SearchConfig::default(),
        indexer: IndexerConfig::default(),
        archive_index: ArchiveIndexConfig::default(),
        macros: MacroConfig::default(),
        archive_service: ArchiveServiceConfig::default(),
        store: StoreConfig::default(),
        file_lists: Default::default(),
        watcher: Default::default(),
        disks: Default::default(),
        watch: Vec::new(),
    };
    let config = Arc::new(tokio::sync::RwLock::new(config));

    AppState {
        store: Arc::new(FileStore::empty()),
        tantivy: Arc::new(TantivyStore::new(&tantivy_dir).unwrap()),
        config: Arc::clone(&config),
        metrics: IndexMetrics::new(),
        reindex_tx: tokio::sync::watch::channel(false).0,
        archive_registry: Arc::new(ArchiveRegistry::disabled()),
        archive_semaphores: crate::scheduler::ArchiveSemaphores::new(4),
        scheduler_metrics: crate::scheduler::SchedulerMetrics::new(),
        rate_limiter: Arc::new(crate::scheduler::ClientRateLimiter::new(100, 200)),
        watch_list: crate::watch_list::WatchList::new(config),
    }
}

async fn full_router_status(
    state: AppState,
    method: &str,
    uri: &str,
    token: Option<&str>,
) -> StatusCode {
    use tower::ServiceExt;
    let mut request = axum::http::Request::builder().method(method).uri(uri);
    if let Some(token) = token {
        request = request.header(header::AUTHORIZATION, format!("Bearer {token}"));
    }
    crate::api::rest::router(state)
        .oneshot(request.body(Body::empty()).unwrap())
        .await
        .unwrap()
        .status()
}

#[tokio::test]
async fn writes_mode_leaves_other_routes_open() {
    let state = make_test_state();
    state.config.write().await.api.auth_mode = crate::config::AuthMode::Writes;
    let status = full_router_status(state, "GET", "/stats", None).await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn reads_need_a_sign_in_unless_the_config_says_otherwise() {
    assert_eq!(
        crate::config::ApiConfig::default().auth_mode,
        crate::config::AuthMode::All
    );
    let status = full_router_status(make_test_state(), "GET", "/search?q=a", None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn all_mode_requires_the_token_everywhere_but_health() {
    let state = make_test_state();
    state.config.write().await.api.auth_mode = crate::config::AuthMode::All;
    for (method, uri) in [
        ("GET", "/stats"),
        ("GET", "/metrics"),
        ("GET", "/search?q=a"),
        ("GET", "/file?path=/x"),
        ("GET", "/fs/read?path=/x"),
        ("GET", "/fs/drives"),
        ("POST", "/open"),
        ("POST", "/reindex"),
        ("POST", "/fs/mkdir?path=/x"),
    ] {
        let status = full_router_status(state.clone(), method, uri, None).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{method} {uri}");
    }
    let open = full_router_status(state.clone(), "GET", "/stats", Some(TEST_TOKEN)).await;
    assert_eq!(open, StatusCode::OK);
    let health = full_router_status(state, "GET", "/health", None).await;
    assert_eq!(health, StatusCode::OK);
}

/// A request to the whole REST router with these headers: its status, its
/// `set-cookie` and its body.
async fn full_router_with(
    state: AppState,
    method: &str,
    uri: &str,
    headers: &[(&str, &str)],
) -> (StatusCode, Option<String>, String) {
    use tower::ServiceExt;
    let mut request = axum::http::Request::builder().method(method).uri(uri);
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    let response = crate::api::rest::router(state)
        .oneshot(request.body(Body::empty()).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let cookie = response
        .headers()
        .get(header::SET_COOKIE)
        .map(|v| v.to_str().unwrap().to_owned());
    let body = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    (status, cookie, String::from_utf8_lossy(&body).into_owned())
}

#[tokio::test]
async fn a_browser_signs_in_once_and_its_cookie_stands_for_the_token() {
    let state = make_test_state();
    state.config.write().await.api.auth_mode = crate::config::AuthMode::All;
    let (_, _, health) = full_router_with(state.clone(), "GET", "/health", &[]).await;
    assert!(
        health.contains(r#""sign_in":{"required":true,"token":true,"password":false}"#),
        "{health}"
    );

    let (status, cookie, _) = full_router_with(state.clone(), "POST", "/session", &[]).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert!(cookie.is_none());
    let bearer = format!("Bearer {TEST_TOKEN}");
    let (status, cookie, who) = full_router_with(
        state.clone(),
        "POST",
        "/session",
        &[("authorization", &bearer)],
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(who.contains(r#""who":"token""#), "{who}");
    let cookie = cookie.unwrap();
    assert!(
        cookie.contains("HttpOnly") && cookie.contains("SameSite=Strict"),
        "{cookie}"
    );
    let cookie = cookie.split(';').next().unwrap().to_owned();

    let with = |extra: Option<(&'static str, &'static str)>| {
        let mut h = vec![("cookie", cookie.as_str())];
        h.extend(extra);
        h
    };
    let get = full_router_with(state.clone(), "GET", "/stats", &with(None)).await;
    assert_eq!(get.0, StatusCode::OK);
    // A change on the cookie alone could come from another page of this host.
    let post = full_router_with(state.clone(), "POST", "/reindex", &with(None)).await;
    assert_eq!(post.0, StatusCode::UNAUTHORIZED);
    let post = full_router_with(
        state.clone(),
        "POST",
        "/reindex",
        &with(Some(("x-fsd-session", "1"))),
    )
    .await;
    assert_ne!(post.0, StatusCode::UNAUTHORIZED);

    let (status, cleared, _) = full_router_with(
        state.clone(),
        "DELETE",
        "/session",
        &with(Some(("x-fsd-session", "1"))),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert!(cleared.unwrap().contains("Max-Age=0"));
    let after = full_router_with(state, "GET", "/stats", &with(None)).await;
    assert_eq!(after.0, StatusCode::UNAUTHORIZED);
}

/// A request to the whole REST router as a user who signed in with their
/// password, from `peer`.
async fn signed_in_status(
    state: AppState,
    method: &str,
    uri: &str,
    user: &str,
    peer: [u8; 4],
) -> StatusCode {
    use base64::Engine;
    use tower::ServiceExt;
    let creds = base64::engine::general_purpose::STANDARD.encode(format!("{user}:pw"));
    let mut request = axum::http::Request::builder()
        .method(method)
        .uri(uri)
        .header(header::AUTHORIZATION, format!("Basic {creds}"))
        .body(Body::empty())
        .unwrap();
    request
        .extensions_mut()
        .insert(axum::extract::ConnectInfo(std::net::SocketAddr::from((
            peer, 50000,
        ))));
    crate::api::rest::router(state)
        .oneshot(request)
        .await
        .unwrap()
        .status()
}

#[tokio::test]
async fn a_signed_in_user_only_searches_and_an_administrator_does_anything() {
    use crate::api::os_login::{LOGINS, Login, Settings};
    let state = make_test_state();
    {
        let mut cfg = state.config.write().await;
        cfg.api.auth_mode = crate::config::AuthMode::All;
        cfg.api.os_login = true;
    }
    let settings = Settings {
        pam_service: "login".into(),
        admin_group: None,
    };
    for (name, admin) in [("fs-test-user", false), ("fs-test-admin", true)] {
        let login = Login {
            name: name.into(),
            admin,
            home: Some(format!("/home/{name}").into()),
            own: false,
        };
        LOGINS.remember_for_test(name, "pw", &settings, login);
    }
    let here = [127, 0, 0, 1];
    let user = "fs-test-user";
    for (method, uri) in [
        ("GET", "/stats"),
        ("GET", "/search?q=a"),
        ("GET", "/watch_paths"),
    ] {
        let status = signed_in_status(state.clone(), method, uri, user, here).await;
        assert_eq!(status, StatusCode::OK, "{method} {uri}");
    }
    for (method, uri) in [
        ("GET", "/file?path=/x"),
        ("GET", "/fs/read?path=/x"),
        ("GET", "/config"),
        ("POST", "/open"),
        ("POST", "/reindex"),
        ("POST", "/fs/mkdir?path=/x"),
    ] {
        let status = signed_in_status(state.clone(), method, uri, user, here).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{method} {uri}");
    }
    // The test state has no config file, so the handler fails past auth.
    let admin = signed_in_status(state.clone(), "GET", "/config", "fs-test-admin", here).await;
    assert!(
        admin != StatusCode::FORBIDDEN && admin != StatusCode::UNAUTHORIZED,
        "{admin}"
    );
    let remote = signed_in_status(
        state.clone(),
        "GET",
        "/stats",
        "fs-test-admin",
        [10, 0, 0, 2],
    )
    .await;
    assert_eq!(
        remote,
        StatusCode::FORBIDDEN,
        "passwords only from this computer"
    );
    state.config.write().await.api.os_login = false;
    let off = signed_in_status(state, "GET", "/stats", "fs-test-admin", here).await;
    assert_eq!(off, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn web_dir_pages_are_served_beside_the_api_and_follow_the_config() {
    use tower::ServiceExt;
    let site = tempfile::tempdir().unwrap();
    std::fs::write(site.path().join("index.html"), "<h1>search</h1>").unwrap();
    std::fs::create_dir(site.path().join("js")).unwrap();
    std::fs::write(site.path().join("js/app.js"), "go()").unwrap();
    let outside = site.path().parent().unwrap().join("fsd-web-outside.txt");
    std::fs::write(&outside, "secret").unwrap();

    let state = make_test_state();
    let config = std::sync::Arc::clone(&state.config);
    let app = crate::api::rest::router(state);
    let get = |uri: &str| {
        let app = app.clone();
        let request = axum::http::Request::builder()
            .uri(uri)
            .body(Body::empty())
            .unwrap();
        async move {
            let response = app.oneshot(request).await.unwrap();
            let status = response.status();
            let kind = response
                .headers()
                .get(header::CONTENT_TYPE)
                .map(|v| v.to_str().unwrap().to_string());
            let body = axum::body::to_bytes(response.into_body(), usize::MAX)
                .await
                .unwrap();
            (status, kind, String::from_utf8_lossy(&body).into_owned())
        }
    };

    // No folder: fsd's own page at /, and nothing else but the API.
    let (status, kind, body) = get("/").await;
    assert_eq!(status, StatusCode::OK);
    assert!(kind.unwrap().starts_with("text/html"));
    assert!(body.contains("<html"), "{}", &body[..body.len().min(200)]);
    assert_eq!(get("/index.html").await.0, StatusCode::OK);
    assert_eq!(get("/js/app.js").await.0, StatusCode::NOT_FOUND);
    config.write().await.api.web_dir = Some(site.path().to_path_buf());

    let (status, kind, body) = get("/").await;
    assert_eq!((status, body.as_str()), (StatusCode::OK, "<h1>search</h1>"));
    assert!(kind.unwrap().starts_with("text/html"));
    assert_eq!(get("/js/app.js").await.2, "go()");
    assert_eq!(get("/nothing.html").await.0, StatusCode::NOT_FOUND);
    // The folder can't be left.
    let (status, _, body) = get("/../fsd-web-outside.txt").await;
    assert_ne!(body, "secret");
    assert_ne!(status, StatusCode::OK);
    let (status, _, body) = get("/%2e%2e/fsd-web-outside.txt").await;
    assert_ne!(body, "secret");
    assert_ne!(status, StatusCode::OK);
    // The API keeps its routes and its token.
    let health = get("/health").await.2;
    assert!(health.contains("ok"));
    assert!(health.contains(r#""sign_in""#), "{health}");
    assert_eq!(get("/config").await.0, StatusCode::UNAUTHORIZED);
    // Another folder is followed at once.
    let other = tempfile::tempdir().unwrap();
    std::fs::write(other.path().join("index.html"), "other").unwrap();
    config.write().await.api.web_dir = Some(other.path().to_path_buf());
    assert_eq!(get("/").await.2, "other");
    std::fs::remove_file(outside).unwrap();
}

// ---------------------------------------------------------------------------
// /fs/zip
// ---------------------------------------------------------------------------

/// A zip with a folder, a stored file and a deflated file.
fn sample_zip() -> (tempfile::NamedTempFile, Vec<u8>) {
    use std::io::Write;
    let big: Vec<u8> = (0..300_000u32).map(|i| (i % 97) as u8).collect();
    let tmp = tempfile::NamedTempFile::new().unwrap();
    let mut w = zip::ZipWriter::new(std::fs::File::create(tmp.path()).unwrap());
    let stored =
        zip::write::FileOptions::<()>::default().compression_method(zip::CompressionMethod::Stored);
    let deflated = zip::write::FileOptions::<()>::default()
        .compression_method(zip::CompressionMethod::Deflated);
    w.add_directory("docs/", stored).unwrap();
    w.start_file("docs/a.txt", stored).unwrap();
    w.write_all(b"hello").unwrap();
    w.start_file("big.bin", deflated).unwrap();
    w.write_all(&big).unwrap();
    w.finish().unwrap();
    (tmp, big)
}

async fn zip_get(
    uri: &str,
    if_match: Option<&str>,
) -> (StatusCode, axum::http::HeaderMap, Vec<u8>) {
    use tower::ServiceExt;
    let app = make_unauthorized_app(make_test_state());
    let mut req = axum::http::Request::builder().uri(uri);
    if let Some(tag) = if_match {
        req = req.header(header::IF_MATCH, tag);
    }
    let resp = app.oneshot(req.body(Body::empty()).unwrap()).await.unwrap();
    let status = resp.status();
    let headers = resp.headers().clone();
    let body = axum::body::to_bytes(resp.into_body(), usize::MAX)
        .await
        .unwrap();
    (status, headers, body.to_vec())
}

/// What a client does with a listed entry: its bytes from the offset on, past the local
/// header, unpacked.
fn unpack_listed(zip: &[u8], e: &serde_json::Value) -> Vec<u8> {
    use std::io::Read;
    let at = e["offset"].as_u64().unwrap() as usize;
    let local = &zip[at..];
    assert_eq!(&local[..4], b"PK\x03\x04");
    let head = 30
        + u16::from_le_bytes([local[26], local[27]]) as usize
        + u16::from_le_bytes([local[28], local[29]]) as usize;
    let data = &local[head..head + e["compressedSize"].as_u64().unwrap() as usize];
    match e["method"].as_u64().unwrap() {
        0 => data.to_vec(),
        8 => {
            let mut out = Vec::new();
            flate2::read::DeflateDecoder::new(data)
                .read_to_end(&mut out)
                .unwrap();
            out
        }
        m => panic!("method {m}"),
    }
}

#[tokio::test]
async fn a_zip_lists_where_each_file_is_without_a_token() {
    let (tmp, big) = sample_zip();
    let path = pct(&tmp.path().to_string_lossy());
    let (status, headers, body) = zip_get(&format!("/fs/zip?path={path}"), None).await;
    assert_eq!(status, StatusCode::OK);
    assert!(headers.contains_key(header::ETAG));
    let list: serde_json::Value = serde_json::from_slice(&body).unwrap();
    let entries = list["entries"].as_array().unwrap();
    let names: Vec<&str> = entries
        .iter()
        .map(|e| e["filename"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["docs/a.txt", "big.bin"]);
    assert_eq!(entries[0]["index"], 1);
    assert_eq!(entries[0]["method"], 0);
    assert_eq!(entries[1]["method"], 8);
    assert_eq!(entries[1]["encrypted"], false);
    assert_eq!(entries[1]["uncompressedSize"], big.len());

    let zip = std::fs::read(tmp.path()).unwrap();
    assert_eq!(unpack_listed(&zip, &entries[0]), b"hello");
    let got = unpack_listed(&zip, &entries[1]);
    assert_eq!(got, big);
    let mut crc = flate2::Crc::new();
    crc.update(&got);
    assert_eq!(entries[1]["crc"], crc.sum());
}

#[tokio::test]
async fn a_changed_zip_fails_if_match() {
    let (tmp, _) = sample_zip();
    let path = pct(&tmp.path().to_string_lossy());
    let (_, headers, _) = zip_get(&format!("/fs/zip?path={path}"), None).await;
    let tag = headers[header::ETAG].to_str().unwrap().to_owned();

    let (status, _, _) = zip_get(&format!("/fs/zip?path={path}"), Some(&tag)).await;
    assert_eq!(status, StatusCode::OK);
    let (status, headers, _) = zip_get(&format!("/fs/zip?path={path}"), Some("\"other\"")).await;
    assert_eq!(status, StatusCode::PRECONDITION_FAILED);
    assert_eq!(headers[header::ETAG], tag.as_str());
}

#[tokio::test]
async fn what_isnt_a_zip_says_so() {
    let text = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(text.path(), "not a zip").unwrap();
    let text_path = pct(&text.path().to_string_lossy());
    let (status, _, body) = zip_get(&format!("/fs/zip?path={text_path}"), None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(String::from_utf8_lossy(&body).contains("can't be read as a zip file"));

    let gone = format!("{}-gone", text.path().to_string_lossy());
    let (status, _, _) = zip_get(&format!("/fs/zip?path={}", pct(&gone)), None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn events_send_the_kinds_asked_for() {
    use fs_protocol::ipc_protocol::{Notice, RootState};
    use futures::StreamExt;
    use tower::ServiceExt;
    let state = make_test_state();
    let metrics = std::sync::Arc::clone(&state.metrics);
    let request = axum::http::Request::builder()
        .uri("/events?kinds=watch_paths")
        .header(header::AUTHORIZATION, format!("Bearer {TEST_TOKEN}"))
        .body(Body::empty())
        .unwrap();
    let response = crate::api::rest::router(state)
        .oneshot(request)
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    metrics.notify(Notice::Root {
        root: "/r".into(),
        state: RootState::Ready,
        entries: 1,
    });
    metrics.notify(Notice::WatchPaths {
        roots: vec!["/w".into()],
    });
    let mut body = response.into_body().into_data_stream();
    let frame = tokio::time::timeout(std::time::Duration::from_secs(5), body.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let text = String::from_utf8_lossy(&frame);
    assert!(text.starts_with("data: "), "{text}");
    assert!(
        text.contains(r#""kind":"watch_paths""#) && text.contains("/w"),
        "{text}"
    );
}
