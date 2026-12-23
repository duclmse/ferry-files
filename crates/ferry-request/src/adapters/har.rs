//! HAR (HTTP Archive, `.har`) import/export adapter.
//!
//! A HAR file is a JSON log of every request a browser (or a tool like
//! Charles/Postman) captured during a session — [`HarAdapter::import`] turns
//! that capture into a runnable [`TestCase`] list, filtering out the noise a
//! browser generates that isn't part of "the API calls a person cared about"
//! (static assets, analytics beacons) and redacting captured credentials by
//! default.
//!
//! Unlike the other adapters, HAR is fundamentally a *capture* format, not
//! something hand-authored — [`HarAdapter::export`]/[`HarAdapter::export_entries`]
//! exist for completeness (so a run can be handed to someone as
//! a `.har` they can open in Chrome DevTools) but a `TestCase` alone carries
//! no response, so that path can only ever produce a HAR with placeholder
//! (status `0`, empty) responses. Real responses require
//! [`HarAdapter::export_entries`], fed by the caller from actual run results.

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

use super::postman::urlencodestr;
use crate::protocol::ProtocolRequest;
use crate::types::{HttpRequest, TestCase};

// --- Error -------------------------------------------------------------------

/// Errors from the HAR adapter.
#[derive(Debug, thiserror::Error)]
pub enum HarError {
    #[error("HAR JSON parse error: {0}")]
    Parse(String),
    #[error("HAR log has no entries")]
    Empty,
}

// --- Import serde types (HAR 1.2) --------------------------------------------

#[derive(Debug, Clone, Deserialize)]
struct HarFile {
    log: HarLog,
}

#[derive(Debug, Clone, Deserialize)]
struct HarLog {
    #[serde(default)]
    creator: Option<HarCreator>,
    #[serde(default)]
    pages: Vec<HarPage>,
    #[serde(default)]
    entries: Vec<HarEntry>,
}

#[derive(Debug, Clone, Deserialize)]
struct HarCreator {
    name: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct HarPage {
    id: String,
    title: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct HarEntry {
    #[serde(default)]
    pageref: Option<String>,
    request: HarRequest,
    #[serde(default)]
    response: Option<HarResponse>,
    /// Chrome DevTools non-standard extension (`"xhr"`, `"fetch"`,
    /// `"document"`, `"stylesheet"`, `"script"`, `"image"`, `"font"`, ...).
    /// Absent for Firefox/Safari/Charles captures — see [`is_static_asset`].
    #[serde(rename = "_resourceType", default)]
    resource_type: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct HarRequest {
    method: String,
    url: String,
    #[serde(default)]
    headers: Vec<HarHeader>,
    #[serde(rename = "postData", default)]
    post_data: Option<HarPostData>,
}

#[derive(Debug, Clone, Deserialize)]
struct HarHeader {
    name: String,
    value: String,
}

#[derive(Debug, Clone, Deserialize)]
struct HarPostData {
    #[serde(rename = "mimeType", default)]
    mime_type: String,
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    params: Vec<HarPostParam>,
}

#[derive(Debug, Clone, Deserialize)]
struct HarPostParam {
    name: String,
    #[serde(default)]
    value: Option<String>,
    #[serde(rename = "fileName", default)]
    file_name: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct HarResponse {
    #[serde(default)]
    content: Option<HarContent>,
}

#[derive(Debug, Clone, Deserialize)]
struct HarContent {
    #[serde(rename = "mimeType", default)]
    mime_type: String,
}

// --- Import options ------------------------------------------------------

/// Options controlling which HAR entries become [`TestCase`]s and how header
/// values are sanitized. `Default::default()` gives the out-of-the-box
/// behavior: keep only XHR/fetch/document-shaped requests (or, when the
/// capture lacks Chrome's `_resourceType` field, entries that don't look like
/// static assets by extension/MIME type), and redact `Authorization`/`Cookie`
/// header values.
#[derive(Debug, Clone)]
pub struct HarImportOptions {
    /// Only keep entries whose URL contains one of these substrings (e.g.
    /// `"api.example.com"`). Empty = no host filtering.
    pub host_filter: Vec<String>,
    /// Only keep entries whose `_resourceType` is in this set, when the
    /// capture provides it. `None` disables `_resourceType`-based filtering
    /// (falls straight through to the static-asset heuristic).
    pub resource_types: Option<HashSet<String>>,
    /// Bypass all asset filtering and keep every entry (subject only to
    /// `host_filter`). Default: `false`.
    pub include_static_assets: bool,
    /// Replace `Authorization`/`Cookie` header values with `{{authorization}}`
    /// / `{{cookie}}` placeholders instead of importing captured credentials
    /// verbatim. Default: `true`.
    pub redact_credentials: bool,
}

impl Default for HarImportOptions {
    fn default() -> Self {
        Self {
            host_filter: Vec::new(),
            resource_types: Some(
                ["xhr", "fetch", "document"]
                    .iter()
                    .map(|s| s.to_string())
                    .collect(),
            ),
            include_static_assets: false,
            redact_credentials: true,
        }
    }
}

// --- Public types ------------------------------------------------------------

/// A parsed HAR capture.
pub struct HarCollection {
    pub name: String,
    pub tests: Vec<TestCase>,
    /// Non-fatal notices from the import (redacted headers, entries dropped
    /// by filtering) — callers should surface these, e.g. print to stderr.
    pub warnings: Vec<String>,
}

/// One request/response pair to serialize into a HAR log — see
/// [`HarAdapter::export_entries`]. This crate sends nothing and has no answers of
/// its own, so the caller builds this from
/// whatever request/response data it actually has.
#[derive(Debug, Clone)]
pub struct HarExportEntry {
    /// ISO-8601 timestamp, e.g. `"2026-08-21T12:00:00.000Z"`.
    pub started_date_time: String,
    pub time_ms: f64,
    pub method: String,
    pub url: String,
    pub request_headers: Vec<(String, String)>,
    pub request_body: Option<String>,
    /// `0` when no response is available (e.g. exporting bare `TestCase`s).
    pub status: u16,
    pub response_headers: Vec<(String, String)>,
    pub response_body: Option<String>,
}

// --- Adapter -----------------------------------------------------------------

/// HAR import/export adapter.
pub struct HarAdapter;

impl HarAdapter {
    /// Parse a HAR JSON document with the default [`HarImportOptions`].
    pub fn import(content: &str) -> Result<HarCollection, HarError> {
        Self::import_with_options(content, HarImportOptions::default())
    }

    /// Parse a HAR JSON document into a [`HarCollection`], applying `opts` to
    /// filter entries and sanitize headers.
    pub fn import_with_options(
        content: &str,
        opts: HarImportOptions,
    ) -> Result<HarCollection, HarError> {
        // Browsers / editors sometimes emit a UTF-8 BOM, which serde_json rejects.
        let content = content.strip_prefix('\u{feff}').unwrap_or(content);
        let file: HarFile =
            serde_json::from_str(content).map_err(|e| HarError::Parse(e.to_string()))?;
        if file.log.entries.is_empty() {
            return Err(HarError::Empty);
        }

        let total = file.log.entries.len();
        let mut warnings: Vec<String> = Vec::new();
        let mut redacted = 0usize;
        let mut tests: Vec<TestCase> = Vec::new();

        for entry in &file.log.entries {
            if !should_keep(entry, &opts) {
                continue;
            }
            let (mut headers, n_redacted) =
                clean_headers(&entry.request.headers, opts.redact_credentials);
            redacted += n_redacted;
            let body = resolve_body(&entry.request.post_data, &mut headers);

            tests.push(TestCase {
                name: entry_name(entry, &file.log.pages),
                request: ProtocolRequest::Http(HttpRequest {
                    url: entry.request.url.clone(),
                    method: entry.request.method.to_uppercase(),
                    headers,
                    body,
                }),
                ..Default::default()
            });
        }

        dedupe_names(&mut tests);

        if tests.len() < total {
            warnings.push(format!(
                "kept {} of {} captured request(s) after filtering (static assets and non-matching \
                 hosts are skipped by default — use --har-include-assets / --har-host to adjust)",
                tests.len(),
                total
            ));
        }
        if redacted > 0 {
            warnings.push(format!(
                "redacted {} Authorization/Cookie header value(s) — captured credentials were not \
                 imported verbatim; supply real values via -p authorization=... / -p cookie=..., or \
                 re-import with --har-keep-credentials",
                redacted
            ));
        }

        let name = file
            .log
            .creator
            .as_ref()
            .and_then(|c| c.name.clone())
            .map(|n| format!("{} capture", n))
            .unwrap_or_else(|| "HAR Import".to_string());

        Ok(HarCollection {
            name,
            tests,
            warnings,
        })
    }

    /// Serialize bare [`TestCase`]s to a HAR log. Since a `TestCase` carries
    /// no response, every entry gets a placeholder response (`status: 0`,
    /// empty body) — prefer [`HarAdapter::export_entries`] when real
    /// response data is available (e.g. after an actual run).
    pub fn export(name: &str, tests: &[TestCase]) -> String {
        let entries: Vec<HarExportEntry> = tests
            .iter()
            .map(|tc| {
                let req = tc.request.as_http();
                HarExportEntry {
                    started_date_time: "1970-01-01T00:00:00.000Z".to_string(),
                    time_ms: 0.0,
                    method: req.map(|r| r.method.clone()).unwrap_or_default(),
                    url: req.map(|r| r.url.clone()).unwrap_or_default(),
                    request_headers: req.map(|r| r.headers.clone()).unwrap_or_default(),
                    request_body: req.and_then(|r| r.body.clone()),
                    status: 0,
                    response_headers: Vec::new(),
                    response_body: None,
                }
            })
            .collect();
        Self::export_entries(name, &entries)
    }

    /// Serialize fully-populated request/response pairs to a HAR 1.2 JSON
    /// document. `name` becomes the single HAR "page" title all entries
    /// reference (visible as the page/group name in HAR viewers).
    pub fn export_entries(name: &str, entries: &[HarExportEntry]) -> String {
        let page_started = entries
            .first()
            .map(|e| e.started_date_time.clone())
            .unwrap_or_else(|| "1970-01-01T00:00:00.000Z".to_string());

        let out = HarOut {
            log: HarOutLog {
                version: "1.2".to_string(),
                creator: HarOutCreator {
                    name: "Ferry".to_string(),
                    version: env!("CARGO_PKG_VERSION").to_string(),
                },
                pages: vec![HarOutPage {
                    started_date_time: page_started,
                    id: "page_1".to_string(),
                    title: name.to_string(),
                    page_timings: serde_json::json!({}),
                }],
                entries: entries
                    .iter()
                    .map(|e| build_out_entry(e, "page_1"))
                    .collect(),
            },
        };
        serde_json::to_string_pretty(&out).unwrap_or_default()
    }
}

// --- Import: filtering --------------------------------------------------

/// Extensions/MIME prefixes treated as "not an API call" when a capture
/// lacks Chrome's `_resourceType` field (Firefox/Safari/Charles HARs).
const ASSET_EXTS: &[&str] = &[
    "js", "css", "png", "jpg", "jpeg", "gif", "svg", "ico", "woff", "woff2", "ttf", "eot", "map",
    "mp4", "webm", "webp",
];

fn is_static_asset(entry: &HarEntry) -> bool {
    let path = entry
        .request
        .url
        .split('?')
        .next()
        .unwrap_or(&entry.request.url);
    let ext = path.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    if ASSET_EXTS.contains(&ext.as_str()) {
        return true;
    }
    let mime = entry
        .response
        .as_ref()
        .and_then(|r| r.content.as_ref())
        .map(|c| c.mime_type.to_ascii_lowercase())
        .unwrap_or_default();
    mime.starts_with("text/css")
        || mime.starts_with("image/")
        || mime.starts_with("font/")
        || mime.starts_with("video/")
        || mime.contains("javascript")
}

fn should_keep(entry: &HarEntry, opts: &HarImportOptions) -> bool {
    if !opts.host_filter.is_empty()
        && !opts
            .host_filter
            .iter()
            .any(|h| entry.request.url.contains(h))
    {
        return false;
    }
    if opts.include_static_assets {
        return true;
    }
    match (&opts.resource_types, &entry.resource_type) {
        (Some(set), Some(rt)) => set.contains(rt),
        _ => !is_static_asset(entry),
    }
}

// --- Import: headers ------------------------------------------------------

/// Headers dropped on import — HTTP/2 pseudo-headers and anything the
/// runner's own fetch call recomputes, which would otherwise fight it.
const DROP_HEADERS: &[&str] = &[
    "content-length",
    "host",
    "connection",
    "accept-encoding",
    "keep-alive",
    "transfer-encoding",
];

/// True for headers that commonly carry credentials and so are redacted on import.
fn is_sensitive_header(lname: &str) -> bool {
    matches!(lname, "authorization" | "proxy-authorization" | "cookie")
        || lname.contains("token")
        || lname.contains("api-key")
        || lname.contains("apikey")
        || lname.contains("secret")
}

/// Returns the cleaned headers and the number of values that were redacted.
fn clean_headers(raw: &[HarHeader], redact: bool) -> (Vec<(String, String)>, usize) {
    let mut redacted = 0usize;
    let headers = raw
        .iter()
        .filter(|h| !h.name.starts_with(':'))
        .filter(|h| !DROP_HEADERS.contains(&h.name.to_ascii_lowercase().as_str()))
        .map(|h| {
            let lname = h.name.to_ascii_lowercase();
            if redact && is_sensitive_header(&lname) {
                redacted += 1;
                (h.name.clone(), redacted_placeholder(&lname))
            } else {
                (h.name.clone(), h.value.clone())
            }
        })
        .collect();
    (headers, redacted)
}

/// `{{name}}` placeholder; non-identifier characters become `_` so the `.http`
/// variable parser (alphanumeric and `_` only) can read it back.
fn redacted_placeholder(lname: &str) -> String {
    let ident: String = lname
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    format!("{{{{{ident}}}}}")
}

// --- Import: body ---------------------------------------------------------

fn resolve_body(
    post_data: &Option<HarPostData>,
    headers: &mut Vec<(String, String)>,
) -> Option<String> {
    let pd = post_data.as_ref()?;

    if !pd.params.is_empty() {
        if pd.params.iter().any(|p| p.file_name.is_some()) {
            let parts: Vec<String> = pd
                .params
                .iter()
                .map(|p| match &p.file_name {
                    Some(fname) => format!(
                        "# file upload: {} ({}) - original bytes not captured by HAR, re-attach manually",
                        p.name, fname
                    ),
                    None => format!("{}={}", p.name, p.value.clone().unwrap_or_default()),
                })
                .collect();
            return Some(parts.join("\n"));
        }

        // The body is emitted urlencoded, so the Content-Type must say so (a
        // captured `multipart/form-data` header would no longer match the body).
        let urlencoded_ct = "application/x-www-form-urlencoded".to_string();
        match headers
            .iter_mut()
            .find(|(k, _)| k.eq_ignore_ascii_case("content-type"))
        {
            Some((_, v)) => {
                if !v
                    .to_ascii_lowercase()
                    .starts_with("application/x-www-form-urlencoded")
                {
                    *v = urlencoded_ct;
                }
            }
            None => headers.push(("Content-Type".to_string(), urlencoded_ct)),
        }
        let encoded = pd
            .params
            .iter()
            .map(|p| {
                format!(
                    "{}={}",
                    urlencodestr(&p.name),
                    urlencodestr(p.value.as_deref().unwrap_or(""))
                )
            })
            .collect::<Vec<_>>()
            .join("&");
        return Some(encoded);
    }

    pd.text
        .as_deref()
        .filter(|t| !t.is_empty())
        .map(|t| pretty_print_if_json(t, &pd.mime_type))
}

fn pretty_print_if_json(text: &str, mime_type: &str) -> String {
    if mime_type.to_ascii_lowercase().contains("json")
        && let Ok(v) = serde_json::from_str::<serde_json::Value>(text)
        && let Ok(pretty) = serde_json::to_string_pretty(&v)
    {
        return pretty;
    }
    text.to_string()
}

// --- Import: naming --------------------------------------------------------

/// The path+query-free portion of a URL, e.g. `https://api.example.com/users?x=1`
/// -> `/users`. Falls back to `/` when the URL has no path segment at all.
fn url_path(url: &str) -> &str {
    let after_scheme = url.split("://").nth(1).unwrap_or(url);
    let path = match after_scheme.find('/') {
        Some(i) => &after_scheme[i..],
        None => "/",
    };
    let path = path.split('?').next().unwrap_or(path);
    if path.is_empty() {
        "/"
    } else {
        path
    }
}

fn entry_name(entry: &HarEntry, pages: &[HarPage]) -> String {
    let path = url_path(&entry.request.url);
    let method = entry.request.method.to_uppercase();
    let page_title = entry
        .pageref
        .as_deref()
        .and_then(|pr| pages.iter().find(|p| p.id == pr))
        .and_then(|p| p.title.as_deref())
        .filter(|t| !t.is_empty());

    match page_title {
        Some(title) => format!("{}: {} {}", title, method, path),
        None => format!("{} {}", method, path),
    }
}

fn dedupe_names(tests: &mut [TestCase]) {
    let mut seen: HashMap<String, usize> = HashMap::new();
    for tc in tests.iter_mut() {
        let count = seen.entry(tc.name.clone()).or_insert(0);
        *count += 1;
        if *count > 1 {
            tc.name = format!("{} ({})", tc.name, count);
        }
    }
}

// --- Export serde types -------------------------------------------------

#[derive(Debug, Serialize)]
struct HarOut {
    log: HarOutLog,
}

#[derive(Debug, Serialize)]
struct HarOutLog {
    version: String,
    creator: HarOutCreator,
    pages: Vec<HarOutPage>,
    entries: Vec<HarOutEntry>,
}

#[derive(Debug, Serialize)]
struct HarOutCreator {
    name: String,
    version: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct HarOutPage {
    started_date_time: String,
    id: String,
    title: String,
    page_timings: serde_json::Value,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct HarOutEntry {
    pageref: String,
    started_date_time: String,
    time: f64,
    request: HarOutRequest,
    response: HarOutResponse,
    cache: serde_json::Value,
    timings: HarOutTimings,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct HarOutRequest {
    method: String,
    url: String,
    http_version: String,
    cookies: Vec<serde_json::Value>,
    headers: Vec<HarOutHeader>,
    query_string: Vec<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    post_data: Option<HarOutPostData>,
    headers_size: i64,
    body_size: i64,
}

#[derive(Debug, Serialize)]
struct HarOutHeader {
    name: String,
    value: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct HarOutPostData {
    mime_type: String,
    text: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct HarOutResponse {
    status: u16,
    status_text: String,
    http_version: String,
    cookies: Vec<serde_json::Value>,
    headers: Vec<HarOutHeader>,
    content: HarOutContent,
    redirect_url: String,
    headers_size: i64,
    body_size: i64,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct HarOutContent {
    size: i64,
    mime_type: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    text: Option<String>,
}

#[derive(Debug, Serialize)]
struct HarOutTimings {
    blocked: f64,
    dns: f64,
    connect: f64,
    send: f64,
    wait: f64,
    receive: f64,
    ssl: f64,
}

fn response_content_type(headers: &[(String, String)]) -> Option<String> {
    headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("content-type"))
        .map(|(_, v)| v.clone())
}

fn build_out_entry(e: &HarExportEntry, page_id: &str) -> HarOutEntry {
    let post_data = e.request_body.as_ref().map(|body| HarOutPostData {
        mime_type: response_content_type(&e.request_headers)
            .unwrap_or_else(|| "text/plain".to_string()),
        text: body.clone(),
    });
    let resp_size = e
        .response_body
        .as_ref()
        .map(|b| b.len() as i64)
        .unwrap_or(-1);

    HarOutEntry {
        pageref: page_id.to_string(),
        started_date_time: e.started_date_time.clone(),
        time: e.time_ms,
        request: HarOutRequest {
            method: e.method.clone(),
            url: e.url.clone(),
            http_version: "HTTP/1.1".to_string(),
            cookies: Vec::new(),
            headers: e
                .request_headers
                .iter()
                .map(|(k, v)| HarOutHeader {
                    name: k.clone(),
                    value: v.clone(),
                })
                .collect(),
            query_string: Vec::new(),
            post_data,
            headers_size: -1,
            body_size: e
                .request_body
                .as_ref()
                .map(|b| b.len() as i64)
                .unwrap_or(-1),
        },
        response: HarOutResponse {
            status: e.status,
            status_text: String::new(),
            http_version: "HTTP/1.1".to_string(),
            cookies: Vec::new(),
            headers: e
                .response_headers
                .iter()
                .map(|(k, v)| HarOutHeader {
                    name: k.clone(),
                    value: v.clone(),
                })
                .collect(),
            content: HarOutContent {
                size: resp_size,
                mime_type: response_content_type(&e.response_headers)
                    .unwrap_or_else(|| "text/plain".to_string()),
                text: e.response_body.clone(),
            },
            redirect_url: String::new(),
            headers_size: -1,
            body_size: resp_size,
        },
        cache: serde_json::json!({}),
        timings: HarOutTimings {
            blocked: -1.0,
            dns: -1.0,
            connect: -1.0,
            send: 0.0,
            wait: e.time_ms,
            receive: 0.0,
            ssl: -1.0,
        },
    }
}

// --- Tests -------------------------------------------------------------------
#[cfg(test)]
#[path = "har_tests.rs"]
mod tests;
