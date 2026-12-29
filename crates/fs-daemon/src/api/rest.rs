//! REST API server - Axum 0.7 + tower-http.
//!
//! Routes:
//!   GET  /search?q=&limit=&offset=
//!   GET  /stats
//!   POST /reindex  { "full": bool }
//!   GET  /health
//!   GET  /file?path=
//!   POST /open     { "path": "..." }
//!   GET    /watch_paths
//!   GET    /events[?kinds=watch_paths,root,applied]   server-sent events
//!   GET    /session             who the caller is
//!   POST   /session             signs a browser in: a cookie for what it sent
//!   DELETE /session             signs it out
//!   POST   /watch_paths         { "path": "..." }  (token)
//!   DELETE /watch_paths?path=[&forget=true]       (token)
//!   GET    /config[?key=]                         (token)
//!   PUT    /config              TOML text          (token)
//!   PATCH  /config              { "key": "...", "value": "<TOML>" }  (token)
//!   DELETE /config?key=                           (token)
//!   POST   /config/reload       applies the file after an edit by hand (token)
//!   POST /terminal              a ticket for a shell, where api.terminal is on (token)
//!   GET  /terminal/ws?ticket=   the shell, over a WebSocket

use std::sync::{Arc, atomic::Ordering};

use axum::http::HeaderValue;
use axum::{
    Extension, Json, Router,
    extract::{Query, State},
    http::StatusCode,
    middleware::from_fn_with_state,
    response::IntoResponse,
    routing::{get, post},
};
use serde::{Deserialize, Serialize};
use tokio::sync::{RwLock, watch};
use tower_http::cors::{AllowHeaders, AllowMethods, AllowOrigin, CorsLayer};

use crate::api::archive::ArchiveRegistry;
use crate::api::auth::Caller;
use crate::config::Config;
use crate::indexer::crawler::IndexMetrics;
use crate::query::{evaluator, parser};
use crate::scheduler::{ArchiveSemaphores, ClientRateLimiter, SchedulerMetrics};
use crate::store::{FileRecord, FileStore, tantivy_store::TantivyStore};

use super::dto::archive_entry_opt;
use super::open::{extract_and_open, open_with_os};

// ---------------------------------------------------------------------------
// Shared state
// ---------------------------------------------------------------------------

/// Cancelled as the server answering a request stops, so the streams it sends
/// end and its graceful shutdown can finish.
#[derive(Clone)]
pub struct ServerStop(pub tokio_util::sync::CancellationToken);

#[derive(Clone)]
pub struct AppState {
    pub store: Arc<FileStore>,
    pub tantivy: Arc<TantivyStore>,
    pub config: Arc<RwLock<Config>>,
    pub metrics: Arc<IndexMetrics>,
    pub reindex_tx: watch::Sender<bool>,
    pub archive_registry: Arc<ArchiveRegistry>,
    pub archive_semaphores: Arc<ArchiveSemaphores>,
    pub scheduler_metrics: Arc<SchedulerMetrics>,
    pub rate_limiter: Arc<ClientRateLimiter>,
    pub watch_list: Arc<crate::watch_list::WatchList>,
}

// ---------------------------------------------------------------------------
// Response types
// ---------------------------------------------------------------------------

#[derive(Serialize)]
pub struct SearchHit {
    pub path: String,
    pub name: String,
    pub size_bytes: u64,
    pub mtime: i64,
    #[serde(rename = "type")]
    pub kind: &'static str,
    pub score: f32,
    pub snippet: Option<String>,
    pub archive_path: Option<String>,
    pub archive_entry: Option<String>,
}

#[derive(Serialize)]
pub struct SearchApiResponse {
    pub result: Vec<SearchHit>,
    pub total: usize,
    pub took_ms: u64,
    pub mode: &'static str,
}

#[derive(Serialize)]
pub struct StatsApiResponse {
    pub total_files: u64,
    pub total_dirs: u64,
    pub content_indexed: u64,
    pub archive_entries_indexed: u64,
    pub archives_crawled: u64,
    pub events_processed: u64,
    pub last_crawl_secs: u64,
}

#[derive(Serialize)]
struct HealthResponse {
    status: &'static str,
    /// How a client signs in, so a page can ask before anything else.
    sign_in: SignIn,
}

#[derive(Serialize)]
struct SignIn {
    /// `api.auth_mode = "all"`: nothing but `/health` and the page without it.
    required: bool,
    /// A bearer token is set.
    token: bool,
    /// A user name and password are taken: this computer's (`api.os_login`) or fsd's own
    /// (`api.http_user`).
    password: bool,
}

/// Who a caller is, as `/session` says.
#[derive(Serialize)]
struct Who {
    /// "token", "user" or "anonymous".
    who: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    name: Option<String>,
    /// May change files (the token, or an administrator).
    may_change: bool,
}

impl Who {
    fn of(caller: &crate::api::auth::Caller) -> Self {
        use crate::api::auth::Caller;
        match caller {
            Caller::Anonymous => Who {
                who: "anonymous",
                name: None,
                may_change: false,
            },
            Caller::Token => Who {
                who: "token",
                name: None,
                may_change: true,
            },
            Caller::Account(name) => Who {
                who: "account",
                name: Some(name.clone()),
                may_change: true,
            },
            Caller::User(u) => Who {
                who: "user",
                name: Some(u.name.clone()),
                may_change: !caller.limited(),
            },
        }
    }
}

#[derive(Serialize)]
struct ReindexAccepted {
    accepted: bool,
}

#[derive(Serialize)]
pub struct ErrorResponse {
    pub error: String,
}

fn api_error(status: StatusCode, msg: impl Into<String>) -> impl IntoResponse {
    (status, Json(ErrorResponse { error: msg.into() }))
}

// ---------------------------------------------------------------------------
// Router builder
// ---------------------------------------------------------------------------

pub fn router(state: AppState) -> Router {
    let mut r = Router::new()
        .route("/search", get(search_handler))
        .route("/stats", get(stats_handler))
        .route("/reindex", post(reindex_handler))
        .route("/metrics", get(metrics_handler))
        .route("/file", get(file_handler))
        .route("/open", post(open_handler))
        .route("/watch_paths", get(watch_paths_handler))
        .route("/events", get(events_handler))
        .route(
            "/session",
            get(session_get).post(session_post).delete(session_delete),
        )
        .merge(watch_changes(state.clone()))
        .merge(config_routes(state.clone()))
        .merge(crate::api::fs::router(state.clone()))
        .merge(crate::api::terminal::router(state.clone()));

    if state.archive_registry.is_enabled() {
        r = r.merge(crate::api::archive::router(state.clone()));
    }

    // After the layer, so health probes need no token.
    r.route_layer(from_fn_with_state(
        state.clone(),
        crate::api::auth::identify_caller,
    ))
    .route("/health", get(health_handler))
    // Its ticket is the sign-in.
    .route("/terminal/ws", get(crate::api::terminal::socket))
    .fallback(web_page)
    .with_state(state)
}

/// A file of fsd's own web page, built from the repo's `web/` folder (`npm run build` and
/// `npm run wasm` there write them here, and build.rs when they're missing). A browser keeps it and asks each
/// time whether it's still the one (no-cache, 304 while it is), and gets it gzipped when it takes
/// that, made the first time it's asked for.
struct Embedded {
    body: &'static [u8],
    kind: &'static str,
    tag: std::sync::OnceLock<String>,
    gzip: std::sync::OnceLock<Vec<u8>>,
}

/// The page, one HTML file. Built by build.rs when it's missing; a note saying so when it couldn't
/// be.
static PAGE: Embedded = Embedded::new(include_bytes!(env!("FSD_PAGE")), "text/html; charset=utf-8");
/// ferry-logic in WebAssembly, which the page compiles as it downloads: apart from the page, a
/// change to the page alone doesn't send it again. Built by build.rs when it's missing; empty
/// when it couldn't be.
static WASM: Embedded = Embedded::new(include_bytes!(env!("FSD_WASM")), "application/wasm");

impl Embedded {
    const fn new(body: &'static [u8], kind: &'static str) -> Self {
        Self {
            body,
            kind,
            tag: std::sync::OnceLock::new(),
            gzip: std::sync::OnceLock::new(),
        }
    }

    fn tag(&self) -> &str {
        self.tag
            .get_or_init(|| blake3::hash(self.body).to_hex()[..16].to_owned())
    }

    fn gzip(&self) -> &[u8] {
        self.gzip.get_or_init(|| {
            use std::io::Write;
            let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::best());
            gz.write_all(self.body).expect("writing to memory");
            gz.finish().expect("writing to memory")
        })
    }

    fn respond(&'static self, headers: &axum::http::HeaderMap) -> axum::response::Response {
        use axum::http::header;
        let gzip = headers
            .get_all(header::ACCEPT_ENCODING)
            .iter()
            .filter_map(|v| v.to_str().ok())
            .any(|v| v.split(',').any(|e| e.trim().starts_with("gzip")));
        // The gzipped copy's tag ends in `-gz`, as it's other bytes.
        let tag = format!("\"{}{}\"", self.tag(), if gzip { "-gz" } else { "" });
        let kept = headers
            .get_all(header::IF_NONE_MATCH)
            .iter()
            .filter_map(|v| v.to_str().ok())
            .flat_map(|v| v.split(','))
            .map(|t| t.trim().trim_start_matches("W/"))
            .any(|t| t == "*" || t == tag);
        let fixed = [
            (header::CONTENT_TYPE, self.kind.to_owned()),
            (header::VARY, "Accept-Encoding".to_owned()),
            (header::CACHE_CONTROL, "no-cache".to_owned()),
            (header::ETAG, tag),
        ];
        if kept {
            return (StatusCode::NOT_MODIFIED, fixed).into_response();
        }
        if gzip {
            let encoding = [(header::CONTENT_ENCODING, "gzip")];
            return (fixed, encoding, self.gzip()).into_response();
        }
        (fixed, self.body).into_response()
    }
}

/// The paths no API route takes: a file of `api.web_dir`, `index.html` for a
/// folder; with no folder set, fsd's own page at `/` and its `/logic.wasm`. Read from the config
/// each time, so a change of folder applies at once. Outside the token layer,
/// as a page loads before it can send one. `..` can't leave the folder
/// (`ServeDir` refuses it), but a link inside it is followed: what's in the
/// folder is the operator's to choose.
async fn web_page(
    State(state): State<AppState>,
    request: axum::extract::Request,
) -> axum::response::Response {
    let dir = state.config.read().await.api.web_dir.clone();
    let Some(dir) = dir else {
        let file = match request.uri().path() {
            "/" | "/index.html" => Some(&PAGE),
            "/logic.wasm" if !WASM.body.is_empty() => Some(&WASM),
            _ => None,
        };
        let read = matches!(
            *request.method(),
            axum::http::Method::GET | axum::http::Method::HEAD
        );
        return match file {
            Some(file) if read => file.respond(request.headers()),
            _ => api_error(StatusCode::NOT_FOUND, "Not found").into_response(),
        };
    };
    match tower::ServiceExt::oneshot(tower_http::services::ServeDir::new(dir), request).await {
        Ok(r) => r.into_response(),
        Err(never) => match never {},
    }
}

/// Builds the CORS policy from `api.rest_cors_origins`. An empty list adds no
/// CORS headers, so browsers keep cross-origin pages from reading responses.
pub fn cors_layer(origins: &[String]) -> CorsLayer {
    if origins.iter().any(|o| o == "*") {
        return CorsLayer::permissive();
    }
    if origins.is_empty() {
        return CorsLayer::new();
    }
    let allowed: Vec<HeaderValue> = origins
        .iter()
        .filter_map(|origin| match HeaderValue::from_str(origin) {
            Ok(value) => Some(value),
            Err(e) => {
                tracing::warn!("ignoring invalid CORS origin {origin:?}: {e}");
                None
            }
        })
        .collect();
    CorsLayer::new()
        .allow_origin(AllowOrigin::list(allowed))
        .allow_methods(AllowMethods::mirror_request())
        .allow_headers(AllowHeaders::mirror_request())
        // A page reading a file in parts needs its size and version, which scripts can't see
        // from another origin unless named.
        .expose_headers([axum::http::header::CONTENT_RANGE, axum::http::header::ETAG])
}

// ---------------------------------------------------------------------------
// Handlers
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
pub struct SearchParams {
    q: Option<String>,
    limit: Option<usize>,
    offset: Option<usize>,
}

async fn search_handler(
    State(state): State<AppState>,
    caller: Option<Extension<Caller>>,
    Query(params): Query<SearchParams>,
) -> impl IntoResponse {
    let q = match params.q {
        Some(q) if !q.is_empty() => q,
        _ => {
            return api_error(StatusCode::BAD_REQUEST, "missing query parameter 'q'")
                .into_response();
        }
    };

    // Single config lock - reads both macros and search limits in one pass.
    let (macros, default_limit) = {
        let cfg = state.config.read().await;
        (cfg.macros.clone(), cfg.search.default_limit)
    };

    let expr = match parser::parse(&q, &macros) {
        Ok(e) => e,
        Err(e) => return api_error(StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    };

    let mut plan = match evaluator::plan(&expr, &Default::default()) {
        Ok(p) => p,
        Err(e) => return api_error(StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    };
    plan.limit = Some(params.limit.unwrap_or(default_limit));
    plan.offset = params.offset.unwrap_or(0);
    if let Some(Extension(caller)) = caller {
        plan.sql_conditions.extend(caller.hidden().conditions());
    }

    let mode = eval_strategy_mode(&plan.strategy);

    match evaluator::execute_plan(plan, state.store, state.tantivy, state.config).await {
        Ok(result) => {
            let hits = result.hits.iter().map(file_record_to_hit).collect();
            Json(SearchApiResponse {
                result: hits,
                total: result.total,
                took_ms: result.took_ms,
                mode,
            })
            .into_response()
        }
        Err(e) => api_error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

async fn stats_handler(State(state): State<AppState>) -> impl IntoResponse {
    // All fields read from in-process atomics - no DB round-trip.
    let m = &state.metrics;
    Json(StatsApiResponse {
        total_files: m.total_files.load(Ordering::Relaxed),
        total_dirs: m.total_dirs.load(Ordering::Relaxed),
        content_indexed: m.content_indexed.load(Ordering::Relaxed),
        archive_entries_indexed: m.archive_entries_indexed.load(Ordering::Relaxed),
        archives_crawled: m.archives_crawled.load(Ordering::Relaxed),
        events_processed: m.events_processed.load(Ordering::Relaxed),
        last_crawl_secs: m.last_crawl_secs.load(Ordering::Relaxed),
    })
    .into_response()
}

#[derive(Deserialize)]
pub struct ReindexBody {
    #[serde(default)]
    full: bool,
}

async fn reindex_handler(
    State(state): State<AppState>,
    Json(body): Json<ReindexBody>,
) -> impl IntoResponse {
    let _ = state.reindex_tx.send(body.full);
    Json(ReindexAccepted { accepted: true })
}

/// Changing the watch paths needs the token whatever `api.auth_mode` is:
/// the daemon would index, and show the names of, whatever its account
/// can read.
fn watch_changes(state: AppState) -> Router<AppState> {
    Router::new()
        .route(
            "/watch_paths",
            post(watch_add_handler).delete(watch_remove_handler),
        )
        .route_layer(from_fn_with_state(state, crate::api::auth::require_token))
}

/// The config needs the token whatever `api.auth_mode` is: it may hold
/// passwords, and a change acts as the daemon's account.
fn config_routes(state: AppState) -> Router<AppState> {
    Router::new()
        .route(
            "/config",
            get(config_get_handler)
                .put(config_replace_handler)
                .patch(config_set_handler)
                .delete(config_unset_handler),
        )
        .route("/config/reload", post(config_reload_handler))
        .route_layer(from_fn_with_state(state, crate::api::auth::require_token))
}

#[derive(Deserialize)]
struct ConfigKeyParams {
    key: Option<String>,
}

#[derive(Deserialize)]
struct ConfigSetBody {
    key: String,
    /// A TOML value; text that is not one is taken as a string.
    value: String,
}

async fn config_get_handler(
    State(state): State<AppState>,
    Query(params): Query<ConfigKeyParams>,
) -> axum::response::Response {
    let got = state.watch_list.config().get(params.key.as_deref()).await;
    config_response(got)
}

async fn config_replace_handler(
    State(state): State<AppState>,
    text: String,
) -> axum::response::Response {
    use fs_protocol::ipc_protocol::ConfigChange;
    let applied = state
        .watch_list
        .config()
        .change(ConfigChange::Replace { text })
        .await;
    config_response(applied)
}

async fn config_set_handler(
    State(state): State<AppState>,
    Json(body): Json<ConfigSetBody>,
) -> axum::response::Response {
    use fs_protocol::ipc_protocol::ConfigChange;
    let change = ConfigChange::Set {
        key: body.key,
        value: body.value,
    };
    config_response(state.watch_list.config().change(change).await)
}

async fn config_reload_handler(State(state): State<AppState>) -> axum::response::Response {
    use fs_protocol::ipc_protocol::ConfigChange;
    config_response(state.watch_list.config().change(ConfigChange::Reload).await)
}

async fn config_unset_handler(
    State(state): State<AppState>,
    Query(params): Query<ConfigKeyParams>,
) -> axum::response::Response {
    use fs_protocol::ipc_protocol::ConfigChange;
    let Some(key) = params.key else {
        return api_error(StatusCode::BAD_REQUEST, "key is required").into_response();
    };
    config_response(
        state
            .watch_list
            .config()
            .change(ConfigChange::Unset { key })
            .await,
    )
}

fn config_response<T: Serialize>(
    answer: Result<T, crate::config_edit::ConfigError>,
) -> axum::response::Response {
    use crate::config_edit::ConfigError;
    match answer {
        Ok(body) => Json(body).into_response(),
        Err(e) => {
            let status = match e {
                ConfigError::Invalid(_) => StatusCode::BAD_REQUEST,
                ConfigError::NotFound(_) => StatusCode::NOT_FOUND,
                ConfigError::Refused(_) => StatusCode::FORBIDDEN,
                ConfigError::Io(_) => StatusCode::INTERNAL_SERVER_ERROR,
            };
            api_error(status, e.to_string()).into_response()
        }
    }
}

#[derive(Serialize)]
struct WatchPathsResponse {
    watch_paths: Vec<String>,
    /// False until a full crawl has finished once.
    crawled: bool,
    /// For a change: whether it changed anything.
    #[serde(skip_serializing_if = "Option::is_none")]
    changed: Option<bool>,
    /// For an add: the watch paths inside it, which it replaced.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    absorbed: Vec<String>,
    /// Each watch path's crawl, in `watch_paths` order.
    roots: Vec<RootJson>,
}

#[derive(Serialize)]
struct RootJson {
    path: String,
    /// "pending", "crawling", "ready" or "offline".
    state: &'static str,
    /// Entries its last or running crawl wrote.
    entries: u64,
    /// Unix seconds its last crawl started and finished here; 0 if none did.
    started: u64,
    finished: u64,
}

#[derive(Deserialize)]
struct WatchPathBody {
    path: String,
}

#[derive(Deserialize)]
struct WatchRemoveParams {
    path: String,
    /// Remove the path's entries from the index too.
    #[serde(default)]
    forget: bool,
}

async fn watch_paths_handler(State(state): State<AppState>) -> impl IntoResponse {
    let paths = state.config.read().await.watch_paths.clone();
    Json(watch_paths_response(&state, &paths, None))
}

fn watch_paths_response(
    state: &AppState,
    paths: &[std::path::PathBuf],
    changed: Option<bool>,
) -> WatchPathsResponse {
    let roots: Vec<RootJson> = state
        .metrics
        .roots(paths)
        .into_iter()
        .map(|r| RootJson {
            state: r.state.label(),
            entries: r.entries,
            started: r.started,
            finished: r.finished,
            path: r.path,
        })
        .collect();
    WatchPathsResponse {
        watch_paths: roots.iter().map(|r| r.path.clone()).collect(),
        crawled: state.metrics.last_crawl_secs.load(Ordering::Relaxed) != 0,
        changed,
        absorbed: Vec::new(),
        roots,
    }
}

async fn watch_add_handler(
    State(state): State<AppState>,
    Json(body): Json<WatchPathBody>,
) -> axum::response::Response {
    let changed = state.watch_list.add(&body.path).await;
    watch_change_response(&state, changed)
}

async fn watch_remove_handler(
    State(state): State<AppState>,
    Query(params): Query<WatchRemoveParams>,
) -> axum::response::Response {
    let changed = state.watch_list.remove(&params.path, params.forget).await;
    watch_change_response(&state, changed)
}

fn watch_change_response(
    state: &AppState,
    changed: Result<crate::watch_list::Outcome, crate::watch_list::WatchListError>,
) -> axum::response::Response {
    use crate::watch_list::WatchListError;
    match changed {
        Ok(o) => {
            let mut body = watch_paths_response(state, &o.watch_paths, Some(o.changed));
            body.absorbed = o
                .absorbed
                .iter()
                .map(|p| p.to_string_lossy().into_owned())
                .collect();
            Json(body).into_response()
        }
        Err(e) => {
            let status = match e {
                WatchListError::Invalid(_) => StatusCode::BAD_REQUEST,
                WatchListError::NotFound(_) => StatusCode::NOT_FOUND,
                WatchListError::KeptOut(_) => StatusCode::FORBIDDEN,
                WatchListError::Config(_) => StatusCode::INTERNAL_SERVER_ERROR,
            };
            api_error(status, e.to_string()).into_response()
        }
    }
}

#[derive(Deserialize)]
struct EventsParams {
    /// Comma-separated kinds: watch_paths, root, applied. All when absent.
    kinds: Option<String>,
}

/// Notices as server-sent events, one JSON object each, with a `kind`.
async fn events_handler(
    State(state): State<AppState>,
    caller: Option<Extension<Caller>>,
    stop: Option<Extension<ServerStop>>,
    Query(params): Query<EventsParams>,
) -> axum::response::Response {
    use axum::response::sse::{Event, KeepAlive, Sse};
    use fs_protocol::ipc_protocol::NoticeKind;
    use futures::StreamExt as _;
    let mut kinds = Vec::new();
    for k in params
        .kinds
        .iter()
        .flat_map(|s| s.split(','))
        .filter(|k| !k.is_empty())
    {
        match NoticeKind::parse(k) {
            Some(kind) => kinds.push(kind),
            None => {
                return api_error(StatusCode::BAD_REQUEST, format!("unknown kind: {k}"))
                    .into_response();
            }
        }
    }
    let hidden = caller.map(|Extension(c)| c.hidden()).unwrap_or_default();
    let rx = state.metrics.subscribe();
    let stream =
        futures::stream::unfold((rx, hidden, kinds), |(mut rx, hidden, kinds)| async move {
            while let Some(n) = crate::indexer::crawler::next_notice(&mut rx).await {
                let Some(n) = crate::api::privacy::notice_for(n, &hidden) else {
                    continue;
                };
                if n.wanted(&kinds) {
                    let event = Event::default()
                        .json_data(notice_json(&n))
                        .unwrap_or_default();
                    return Some((
                        Ok::<Event, std::convert::Infallible>(event),
                        (rx, hidden, kinds),
                    ));
                }
            }
            None
        });
    let stop = stop.map(|Extension(s)| s.0).unwrap_or_default();
    Sse::new(stream.take_until(stop.cancelled_owned()))
        .keep_alive(KeepAlive::default())
        .into_response()
}

/// A notice as REST and gRPC show it: a kind and flat fields.
pub(crate) fn notice_json(n: &fs_protocol::ipc_protocol::Notice) -> serde_json::Value {
    use fs_protocol::ipc_protocol::Notice;
    match n {
        Notice::WatchPaths { roots } => serde_json::json!({"kind": "watch_paths", "roots": roots}),
        Notice::Root {
            root,
            state,
            entries,
        } => {
            serde_json::json!({"kind": "root", "root": root, "state": state.label(), "entries": entries})
        }
        Notice::Applied { events, folders } => {
            serde_json::json!({"kind": "applied", "events": events, "folders": folders})
        }
        Notice::Lagged(missed) => serde_json::json!({"kind": "lagged", "missed": missed}),
    }
}

async fn health_handler(State(state): State<AppState>) -> impl IntoResponse {
    let s = crate::api::auth::AuthSettings::from(&state.config.read().await.api);
    let (required, token, password) = s.sign_in();
    Json(HealthResponse {
        status: "ok",
        sign_in: SignIn {
            required,
            token,
            password,
        },
    })
}

fn caller_of(caller: Option<Extension<crate::api::auth::Caller>>) -> crate::api::auth::Caller {
    caller
        .map(|Extension(c)| c)
        .unwrap_or(crate::api::auth::Caller::Anonymous)
}

async fn session_get(caller: Option<Extension<crate::api::auth::Caller>>) -> impl IntoResponse {
    Json(Who::of(&caller_of(caller)))
}

/// Signs a browser in with what it sent (the token, or a password), which the
/// auth layer checked: a cookie that stands for it (`api/session.rs`).
async fn session_post(
    State(state): State<AppState>,
    caller: Option<Extension<crate::api::auth::Caller>>,
) -> axum::response::Response {
    use crate::api::session::{SESSIONS, set_cookie};
    let caller = caller_of(caller);
    if matches!(caller, crate::api::auth::Caller::Anonymous) {
        return api_error(
            StatusCode::UNAUTHORIZED,
            "sign in: send the bearer token, or a user name and password",
        )
        .into_response();
    }
    let s = crate::api::auth::AuthSettings::from(&state.config.read().await.api);
    let id = SESSIONS.start(caller.clone(), &s.session_now());
    let mut response = Json(Who::of(&caller)).into_response();
    response
        .headers_mut()
        .insert(axum::http::header::SET_COOKIE, set_cookie(&id));
    response
}

async fn session_delete(headers: axum::http::HeaderMap) -> axum::response::Response {
    use crate::api::session::{SESSIONS, clear_cookie, cookie};
    if let Some(id) = cookie(&headers) {
        SESSIONS.end(&id);
    }
    let mut response = StatusCode::NO_CONTENT.into_response();
    response
        .headers_mut()
        .insert(axum::http::header::SET_COOKIE, clear_cookie());
    response
}

async fn metrics_handler(State(state): State<AppState>) -> impl IntoResponse {
    use axum::http::header::CONTENT_TYPE;
    let body = state.scheduler_metrics.prometheus_text();
    (
        [(CONTENT_TYPE, "text/plain; version=0.0.4; charset=utf-8")],
        body,
    )
}

#[derive(Deserialize)]
pub struct FileParams {
    path: Option<String>,
}

async fn file_handler(
    State(state): State<AppState>,
    Query(params): Query<FileParams>,
) -> impl IntoResponse {
    let path = match params.path {
        Some(p) if !p.is_empty() => p,
        _ => return api_error(StatusCode::BAD_REQUEST, "missing 'path' parameter").into_response(),
    };

    match state.store.get_by_path(&path) {
        Ok(Some(r)) => Json(file_record_to_hit(&r)).into_response(),
        Ok(None) => api_error(StatusCode::NOT_FOUND, "path not in index").into_response(),
        Err(e) => api_error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
pub struct OpenBody {
    path: String,
}

#[derive(Serialize)]
pub struct OpenResponse {
    opened: bool,
    temp_path: Option<String>,
}

async fn open_handler(
    State(state): State<AppState>,
    Json(body): Json<OpenBody>,
) -> impl IntoResponse {
    // Verify path exists in index.
    match state.store.get_by_path(&body.path) {
        Ok(None) => return api_error(StatusCode::BAD_REQUEST, "path not in index").into_response(),
        Err(e) => {
            return api_error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response();
        }
        Ok(Some(_)) => {}
    }

    if body.path.contains("!/") {
        match extract_and_open(&body.path).await {
            Ok(temp_path) => Json(OpenResponse {
                opened: true,
                temp_path: Some(temp_path),
            })
            .into_response(),
            Err(e) => api_error(StatusCode::BAD_REQUEST, e).into_response(),
        }
    } else {
        match open_with_os(&body.path).await {
            Ok(()) => Json(OpenResponse {
                opened: true,
                temp_path: None,
            })
            .into_response(),
            Err(e) => api_error(StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
        }
    }
}

// ---------------------------------------------------------------------------
// Mapping helpers
// ---------------------------------------------------------------------------

fn file_record_to_hit(r: &FileRecord) -> SearchHit {
    SearchHit {
        path: r.path.clone(),
        name: r.name.clone(),
        size_bytes: r.size_bytes,
        mtime: r.mtime,
        kind: if r.is_dir { "dir" } else { "file" },
        score: 0.0,
        snippet: None,
        archive_path: r.archive_path.clone(),
        archive_entry: archive_entry_opt(r),
    }
}

fn eval_strategy_mode(strategy: &evaluator::EvalStrategy) -> &'static str {
    match strategy {
        evaluator::EvalStrategy::IndexOnly => "exact",
        evaluator::EvalStrategy::ContentThenIndex => "content",
        evaluator::EvalStrategy::DupeSearch(_) => "dupes",
        evaluator::EvalStrategy::FuzzyFilter(_) => "fuzzy",
    }
}

// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn cors_follows_the_configured_origins() {
        use axum::{Router, body::Body, http::Request, routing::get};
        use tower::ServiceExt;

        async fn allowed(origins: &[&str], origin: &str) -> Option<String> {
            let origins: Vec<String> = origins.iter().map(|o| o.to_string()).collect();
            let app = Router::new()
                .route("/x", get(|| async { "ok" }))
                .layer(super::cors_layer(&origins));
            let request = Request::builder()
                .uri("/x")
                .header("origin", origin)
                .body(Body::empty())
                .unwrap();
            let response = app.oneshot(request).await.unwrap();
            response
                .headers()
                .get("access-control-allow-origin")
                .map(|v| v.to_str().unwrap().to_owned())
        }

        let site = "https://evil.example";
        let ui = "https://ui.example";
        assert_eq!(allowed(&[], site).await, None);
        assert_eq!(allowed(&[ui], site).await, None);
        assert_eq!(allowed(&[ui], ui).await.as_deref(), Some(ui));
        assert_eq!(allowed(&["*"], site).await.as_deref(), Some("*"));
    }

    #[tokio::test]
    async fn the_page_is_kept_by_browsers_and_checked_each_time() {
        use axum::http::{HeaderMap, HeaderValue, header};
        let ask = |pairs: &[(header::HeaderName, &str)]| {
            let mut h = HeaderMap::new();
            for (k, v) in pairs {
                h.append(k, HeaderValue::from_str(v).unwrap());
            }
            super::PAGE.respond(&h)
        };
        let plain = ask(&[]);
        assert_eq!(plain.status(), StatusCode::OK);
        assert_eq!(plain.headers()[header::CACHE_CONTROL], "no-cache");
        let tag = plain.headers()[header::ETAG].to_str().unwrap().to_owned();
        let gz = ask(&[(header::ACCEPT_ENCODING, "br, gzip")]);
        let gz_tag = gz.headers()[header::ETAG].to_str().unwrap().to_owned();
        assert_eq!(gz.headers()[header::CONTENT_ENCODING], "gzip");
        assert_ne!(tag, gz_tag);

        let again = ask(&[(header::IF_NONE_MATCH, &tag)]);
        assert_eq!(again.status(), StatusCode::NOT_MODIFIED);
        let body = axum::body::to_bytes(again.into_body(), usize::MAX)
            .await
            .unwrap();
        assert!(body.is_empty());
        let gz_again = ask(&[
            (header::ACCEPT_ENCODING, "gzip"),
            (header::IF_NONE_MATCH, &format!("\"old\", W/{gz_tag}")),
        ]);
        assert_eq!(gz_again.status(), StatusCode::NOT_MODIFIED);
        // The plain page's tag doesn't stand for the gzipped bytes.
        let other = ask(&[
            (header::ACCEPT_ENCODING, "gzip"),
            (header::IF_NONE_MATCH, &tag),
        ]);
        assert_eq!(other.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn the_pages_module_is_its_own_file() {
        use axum::http::{HeaderMap, HeaderValue, header};
        use std::io::Read as _;
        let mut h = HeaderMap::new();
        h.insert(header::ACCEPT_ENCODING, HeaderValue::from_static("gzip"));
        let wasm = super::WASM.respond(&h);
        assert_eq!(wasm.status(), StatusCode::OK);
        assert_eq!(wasm.headers()[header::CONTENT_TYPE], "application/wasm");
        assert_ne!(
            wasm.headers()[header::ETAG],
            super::PAGE.respond(&h).headers()[header::ETAG]
        );
        let gz = axum::body::to_bytes(wasm.into_body(), usize::MAX)
            .await
            .unwrap();
        let mut body = Vec::new();
        flate2::read::GzDecoder::new(&gz[..])
            .read_to_end(&mut body)
            .unwrap();
        assert!(body.starts_with(b"\0asm"));
    }

    #[tokio::test]
    async fn a_listed_origin_sees_a_files_size_and_version() {
        use axum::{Router, body::Body, http::Request, routing::get};
        use tower::ServiceExt;
        let ui = "https://ui.example";
        let app = Router::new()
            .route("/x", get(|| async { "ok" }))
            .layer(super::cors_layer(&[ui.to_owned()]));
        let request = Request::builder()
            .uri("/x")
            .header("origin", ui)
            .body(Body::empty())
            .unwrap();
        let response = app.oneshot(request).await.unwrap();
        let exposed = response.headers()["access-control-expose-headers"]
            .to_str()
            .unwrap()
            .to_ascii_lowercase();
        assert!(exposed.contains("content-range") && exposed.contains("etag"));
    }

    use super::*;
    use crate::query::evaluator::EvalStrategy;
    use crate::store::{DupeKind, FileRecord};

    fn make_record(path: &str, is_dir: bool, archive_path: Option<&str>) -> FileRecord {
        FileRecord {
            id: None,
            path: path.into(),
            name: path.rsplit('/').next().unwrap_or(path).into(),
            extension: Some("rs".into()),
            size_bytes: 4096,
            mtime: 1_700_000_000,
            ctime: 1_700_000_000,
            is_dir,
            is_hidden: false,
            is_symlink: false,
            attrib_bitmask: 0,
            content_indexed: false,
            tantivy_id: None,
            indexed_at: 0,
            archive_path: archive_path.map(str::to_string),
        }
    }

    #[test]
    fn file_record_to_hit_real_file() {
        let r = make_record("/home/user/main.rs", false, None);
        let hit = file_record_to_hit(&r);
        assert_eq!(hit.path, "/home/user/main.rs");
        assert_eq!(hit.name, "main.rs");
        assert_eq!(hit.kind, "file");
        assert_eq!(hit.score, 0.0);
        assert_eq!(hit.archive_path, None);
        assert_eq!(hit.archive_entry, None);
    }

    #[test]
    fn file_record_to_hit_directory() {
        let r = make_record("/home/user/src", true, None);
        let hit = file_record_to_hit(&r);
        assert_eq!(hit.kind, "dir");
    }

    #[test]
    fn file_record_to_hit_archive_entry() {
        let r = make_record(
            "/data/archive.zip!/src/main.rs",
            false,
            Some("/data/archive.zip"),
        );
        let hit = file_record_to_hit(&r);
        assert_eq!(hit.archive_path, Some("/data/archive.zip".into()));
        assert_eq!(hit.archive_entry, Some("src/main.rs".into()));
    }

    #[test]
    fn eval_strategy_mode_all_variants() {
        assert_eq!(eval_strategy_mode(&EvalStrategy::IndexOnly), "exact");
        assert_eq!(
            eval_strategy_mode(&EvalStrategy::ContentThenIndex),
            "content"
        );
        assert_eq!(
            eval_strategy_mode(&EvalStrategy::DupeSearch(DupeKind::Name)),
            "dupes"
        );
        assert_eq!(
            eval_strategy_mode(&EvalStrategy::FuzzyFilter("x".into())),
            "fuzzy"
        );
    }
}
