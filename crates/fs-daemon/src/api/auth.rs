//! Who is calling REST and gRPC: a client with the bearer token, fsd's own
//! user with its password (`api.http_user`), a user of this computer who
//! signed in with their password (`api.os_login`), or nobody in particular.
//!
//! The token and fsd's own user may do anything. A signed-in administrator (or the account fsd
//! runs as) may too; any other user may only search, read the stats and
//! watch paths, and follow change notices, and doesn't see other users'
//! home folders (`api/privacy.rs`). Passwords are taken only from this
//! computer: fsd has no TLS, so from anywhere else they would cross the
//! network in the clear.

// Tonic fixes the interceptor signature, so its large error type is unavoidable.
#![allow(clippy::result_large_err)]

use std::net::IpAddr;
use std::sync::Arc;

#[cfg(feature = "http")]
use axum::{
    Json,
    extract::{ConnectInfo, Request, State},
    http::{
        HeaderMap, HeaderValue, Method, StatusCode,
        header::{AUTHORIZATION, WWW_AUTHENTICATE},
    },
    middleware::Next,
    response::{IntoResponse, Response},
};
#[cfg(feature = "grpc")]
use tokio::sync::RwLock;

use crate::api::os_login::{LOGINS, Login, LoginError, Settings};
use crate::api::privacy::Hidden;
#[cfg(feature = "http")]
use crate::api::rest::{AppState, ErrorResponse};
#[cfg(feature = "grpc")]
use crate::config::Config;
use crate::config::{ApiConfig, AuthMode};

/// Who made a request, as the auth layer found.
#[derive(Debug, Clone)]
pub enum Caller {
    /// No credentials: only where `api.auth_mode` lets anyone in.
    Anonymous,
    Token,
    User(Arc<Login>),
    /// fsd's own user (`api.http_user`), by its name: as the token.
    Account(String),
}

impl Caller {
    /// A signed-in user who is neither an administrator nor fsd's own
    /// account: searches only, and not in other users' home folders.
    pub fn limited(&self) -> bool {
        matches!(self, Caller::User(u) if !u.admin && !u.own)
    }

    /// What this caller isn't shown.
    pub fn hidden(&self) -> Hidden {
        match self {
            Caller::User(u) if self.limited() => Hidden::for_home(u.home.as_deref()),
            _ => Hidden::none(),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Denied {
    /// A change asked for, or the token sent, with no token set and
    /// signing in off.
    NoTokenConfigured,
    Missing,
    BadToken,
    Malformed,
    LoginOff,
    NotLoopback,
    BadLogin,
    Busy,
    Unavailable(String),
    NotAdmin,
}

impl Denied {
    fn message(&self, s: &AuthSettings) -> String {
        match self {
            Denied::NoTokenConfigured => {
                "this is disabled: set api.auth_token_hash, api.http_user, or api.os_login = true"
                    .into()
            }
            Denied::Missing if s.os_login || s.account.is_some() => {
                "sign in: send the bearer token, or a user name and password of this computer"
                    .into()
            }
            Denied::Missing => "missing bearer token".into(),
            Denied::BadToken => "invalid bearer token".into(),
            Denied::Malformed => {
                "the authorization header is neither a bearer token nor Basic credentials".into()
            }
            Denied::LoginOff => {
                "signing in with a user name and password is off (api.os_login); send the bearer token"
                    .into()
            }
            Denied::NotLoopback => {
                "a user name and password are taken only from this computer unless fsd uses TLS \
                 (api.tls_cert and api.tls_key); send the bearer token instead"
                    .into()
            }
            Denied::BadLogin => "wrong user name or password".into(),
            Denied::Busy => "too many sign-ins at once; try again in a moment".into(),
            Denied::Unavailable(why) => format!("passwords can't be checked: {why}"),
            Denied::NotAdmin => {
                "only an administrator may do this (root or api.admin_group on Unix, \
                 Administrators on Windows), or a client with the bearer token"
                    .into()
            }
        }
    }

    #[cfg(feature = "http")]
    fn status(&self) -> StatusCode {
        match self {
            Denied::NoTokenConfigured | Denied::NotLoopback | Denied::NotAdmin => {
                StatusCode::FORBIDDEN
            }
            Denied::Busy | Denied::Unavailable(_) => StatusCode::SERVICE_UNAVAILABLE,
            _ => StatusCode::UNAUTHORIZED,
        }
    }

    #[cfg(feature = "grpc")]
    fn grpc(&self, s: &AuthSettings) -> tonic::Status {
        let message = self.message(s);
        match self {
            Denied::NoTokenConfigured | Denied::NotLoopback | Denied::NotAdmin => {
                tonic::Status::permission_denied(message)
            }
            Denied::Busy | Denied::Unavailable(_) => tonic::Status::unavailable(message),
            _ => tonic::Status::unauthenticated(message),
        }
    }
}

/// The part of `[api]` that decides who a caller is, copied out of the
/// config lock so a password check doesn't hold it.
#[derive(Debug, Clone)]
pub struct AuthSettings {
    mode: AuthMode,
    token_hash: Option<String>,
    os_login: bool,
    /// The servers take TLS only, so a password from another computer
    /// doesn't travel in the clear.
    tls: bool,
    login: Settings,
    /// fsd's own user: its name and its password's hash.
    account: Option<(String, String)>,
}

impl AuthSettings {
    /// What a browser's session depends on (`api/session.rs`).
    #[cfg(feature = "http")]
    pub fn session_now(&self) -> crate::api::session::Now<'_> {
        crate::api::session::Now {
            token_hash: self.token_hash.as_deref(),
            os_login: self.os_login,
            account_hash: self.account.as_ref().map(|a| a.1.as_str()),
        }
    }

    /// How a client may sign in, for `/health`: whether it must, and with
    /// what.
    #[cfg(feature = "http")]
    pub fn sign_in(&self) -> (bool, bool, bool) {
        (
            self.mode == AuthMode::All,
            self.token_hash.is_some(),
            self.os_login || self.account.is_some(),
        )
    }
}

impl From<&ApiConfig> for AuthSettings {
    fn from(api: &ApiConfig) -> Self {
        Self {
            mode: api.auth_mode,
            token_hash: api.auth_token_hash.clone(),
            os_login: api.os_login,
            tls: api.tls().is_some(),
            login: Settings {
                pam_service: api.pam_service.clone(),
                admin_group: api.admin_group.clone(),
            },
            account: api.account().map(|(u, h)| (u.to_owned(), h.to_owned())),
        }
    }
}

impl AuthSettings {
    /// Whether `user` is fsd's own user's name.
    fn is_account(&self, user: &str) -> bool {
        self.account.as_ref().is_some_and(|(name, _)| name == user)
    }
}

/// The last password fsd's own user signed in with, as a digest with the hash it matched, so a
/// client sending it on every call isn't checked with argon2 (slow on purpose) each time.
struct AccountMemory(std::sync::Mutex<Option<(String, blake3::Hash)>>);

static ACCOUNT: AccountMemory = AccountMemory(std::sync::Mutex::new(None));

impl AccountMemory {
    fn digest(user: &str, password: &str) -> blake3::Hash {
        blake3::hash(format!("{user}\0{password}").as_bytes())
    }

    /// Whether `user` signed in with `password` against the hash set now.
    fn remembered(&self, s: &AuthSettings, user: &str, password: &str) -> bool {
        let Some((_, hash)) = &s.account else {
            return false;
        };
        let seen = self.0.lock().unwrap_or_else(|e| e.into_inner());
        // blake3::Hash compares in constant time.
        seen.as_ref()
            .is_some_and(|(h, d)| h == hash && *d == Self::digest(user, password))
    }

    fn remember(&self, s: &AuthSettings, user: &str, password: &str) {
        if let Some((_, hash)) = &s.account {
            *self.0.lock().unwrap_or_else(|e| e.into_inner()) =
                Some((hash.clone(), Self::digest(user, password)));
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Presented {
    Nothing,
    Bearer(String),
    Basic { user: String, password: String },
    Malformed,
}

/// Reads an `authorization` value. The scheme's case doesn't matter
/// (RFC 9110).
fn presented(header: Option<&str>) -> Presented {
    use base64::Engine;
    let Some(header) = header else {
        return Presented::Nothing;
    };
    let (scheme, rest) = header.split_once(' ').unwrap_or((header, ""));
    let rest = rest.trim();
    if scheme.eq_ignore_ascii_case("bearer") && !rest.is_empty() {
        return Presented::Bearer(rest.to_owned());
    }
    if !scheme.eq_ignore_ascii_case("basic") {
        return Presented::Malformed;
    }
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(rest)
        .ok()
        .and_then(|b| String::from_utf8(b).ok());
    match decoded.as_deref().and_then(|d| d.split_once(':')) {
        Some((user, password)) => Presented::Basic {
            user: user.to_owned(),
            password: password.to_owned(),
        },
        None => Presented::Malformed,
    }
}

fn check(token_hash: Option<&str>, token: &str) -> Result<(), Denied> {
    let expected = token_hash
        .and_then(|h| blake3::Hash::from_hex(h).ok())
        .ok_or(Denied::NoTokenConfigured)?;
    // blake3::Hash compares in constant time.
    if blake3::hash(token.as_bytes()) == expected {
        Ok(())
    } else {
        Err(Denied::BadToken)
    }
}

/// How long a refused sign-in from one address, for one reason, isn't logged again: a client
/// retrying every few seconds would fill the log.
const REFUSAL_QUIET: std::time::Duration = std::time::Duration::from_secs(60);

/// When each address was last logged as refused, and why.
type Refusals = std::collections::HashMap<(Option<IpAddr>, String), std::time::Instant>;
static REFUSALS: std::sync::Mutex<Option<Refusals>> = std::sync::Mutex::new(None);

/// Whether a refusal is a sign-in that failed (a wrong token or password, a header fsd can't
/// read): what a person setting up a client looks for in the log. Calls that send nothing
/// aren't, as a browser or a probe makes them all the time.
fn failed_sign_in(denied: &Denied) -> bool {
    !matches!(denied, Denied::Missing | Denied::NotAdmin | Denied::Busy)
}

/// Logs a failed sign-in from `from`, once a minute for each address and reason.
fn log_refused(s: &AuthSettings, from: Option<IpAddr>, denied: &Denied, now: std::time::Instant) {
    if !failed_sign_in(denied) || !first_refusal(from, &denied.message(s), now) {
        return;
    }
    let from = from.map_or_else(
        || "an unknown address".to_string(),
        |a| a.to_canonical().to_string(),
    );
    tracing::warn!("refused a sign-in from {from}: {}", denied.message(s));
}

/// Whether this address and reason weren't logged within `REFUSAL_QUIET` of `now`, noting them.
fn first_refusal(from: Option<IpAddr>, why: &str, now: std::time::Instant) -> bool {
    let mut seen = REFUSALS.lock().unwrap_or_else(|e| e.into_inner());
    let seen = seen.get_or_insert_with(Default::default);
    seen.retain(|_, at| now.saturating_duration_since(*at) < REFUSAL_QUIET);
    let key = (from, why.to_string());
    if seen.contains_key(&key) {
        return false;
    }
    seen.insert(key, now);
    true
}

/// Whether a peer is on this computer. An IPv4 address written as IPv6
/// (`::ffff:127.0.0.1`) counts.
fn is_loopback(ip: IpAddr) -> bool {
    ip.to_canonical().is_loopback()
}

enum Identified {
    Done(Result<Caller, Denied>),
    /// A password the system has to check: blocking.
    Check {
        user: String,
        password: String,
    },
}

/// Who sent `header`, as far as can be told without asking the system.
fn identify(s: &AuthSettings, header: Option<&str>, loopback: bool) -> Identified {
    let caller = match presented(header) {
        Presented::Nothing => Ok(Caller::Anonymous),
        Presented::Bearer(token) => check(s.token_hash.as_deref(), &token).map(|()| Caller::Token),
        Presented::Malformed => Err(Denied::Malformed),
        // fsd's own user, from anywhere: its password is fsd's alone, as the token is.
        Presented::Basic { user, password } if s.is_account(&user) => {
            if ACCOUNT.remembered(s, &user, &password) {
                Ok(Caller::Account(user))
            } else {
                return Identified::Check { user, password };
            }
        }
        Presented::Basic { .. } if !s.os_login && s.account.is_some() => Err(Denied::BadLogin),
        Presented::Basic { .. } if !s.os_login => Err(Denied::LoginOff),
        Presented::Basic { .. } if !loopback && !s.tls => Err(Denied::NotLoopback),
        Presented::Basic { user, password } => {
            match LOGINS.remembered(&user, &password, &s.login) {
                Some(login) => Ok(Caller::User(login)),
                None => return Identified::Check { user, password },
            }
        }
    };
    Identified::Done(caller)
}

/// Checks a password with the system, or fsd's own user's against its hash. Blocking.
fn login(s: &AuthSettings, user: &str, password: &str) -> Result<Caller, Denied> {
    if let Some((_, hash)) = s.account.as_ref().filter(|_| s.is_account(user)) {
        return if fs_protocol::password::verify(password, hash) {
            ACCOUNT.remember(s, user, password);
            Ok(Caller::Account(user.to_owned()))
        } else {
            Err(Denied::BadLogin)
        };
    }
    LOGINS
        .verify(user, password, &s.login)
        .map(Caller::User)
        .map_err(|e| match e {
            LoginError::Refused => Denied::BadLogin,
            LoginError::Busy => Denied::Busy,
            LoginError::Unavailable(why) => {
                tracing::warn!("api.os_login: {why}");
                Denied::Unavailable(why)
            }
        })
}

/// Who may be let in at all under `api.auth_mode`.
fn admitted(s: &AuthSettings, caller: Caller) -> Result<Caller, Denied> {
    if s.mode == AuthMode::All && matches!(caller, Caller::Anonymous) {
        Err(Denied::Missing)
    } else {
        Ok(caller)
    }
}

/// For what changes files, the watch paths or the config: the token or an
/// administrator, in every `api.auth_mode`.
fn may_change(s: &AuthSettings, caller: &Caller) -> Result<(), Denied> {
    match caller {
        Caller::Token | Caller::Account(_) => Ok(()),
        Caller::User(_) if caller.limited() => Err(Denied::NotAdmin),
        Caller::User(_) => Ok(()),
        Caller::Anonymous if s.token_hash.is_none() && !s.os_login && s.account.is_none() => {
            Err(Denied::NoTokenConfigured)
        }
        Caller::Anonymous => Err(Denied::Missing),
    }
}

/// The REST routes a limited user may call: searching and reading the
/// state of the index. Reading or opening files is left out, as fsd may
/// read what the user can't.
#[cfg(feature = "http")]
fn limited_user_may(method: &Method, path: &str) -> bool {
    // Signing in and out of a browser session too.
    path == "/session"
        || method == Method::GET
            && matches!(
                path,
                "/search" | "/stats" | "/metrics" | "/watch_paths" | "/events"
            )
}

/// Whether a page's script, picture or player asks, rather than a person at an address or a
/// program like curl. For those a browser answers a `Basic` challenge with a password box of its
/// own, holding the request until it's closed, where fsd's page has its own sign-in.
#[cfg(feature = "http")]
fn asked_by_a_page(headers: &HeaderMap) -> bool {
    headers.contains_key(crate::api::session::HEADER)
        || headers
            .get("sec-fetch-mode")
            .is_some_and(|mode| mode != "navigate")
}

#[cfg(feature = "http")]
fn deny_rest(s: &AuthSettings, by_page: bool, denied: Denied) -> Response {
    let status = denied.status();
    let body = ErrorResponse {
        error: denied.message(s),
    };
    let mut response = (status, Json(body)).into_response();
    if status == StatusCode::UNAUTHORIZED {
        let challenge = if (s.os_login || s.account.is_some()) && !by_page {
            "Basic realm=\"fsd\", charset=\"UTF-8\""
        } else {
            "Bearer realm=\"fsd\""
        };
        response
            .headers_mut()
            .insert(WWW_AUTHENTICATE, HeaderValue::from_static(challenge));
    }
    response
}

/// Finds out who is calling, refuses whom `api.auth_mode` keeps out, keeps
/// limited users to their routes, and leaves the `Caller` in the request
/// for the handlers. On every route but `/health`.
#[cfg(feature = "http")]
pub async fn identify_caller(
    State(state): State<AppState>,
    mut request: Request,
    next: Next,
) -> Response {
    let s = AuthSettings::from(&state.config.read().await.api);
    let by_page = asked_by_a_page(request.headers());
    let peer = request
        .extensions()
        .get::<ConnectInfo<std::net::SocketAddr>>()
        .map(|c| c.0.ip());
    // No connect info (a test serving the router itself): not this computer.
    let loopback = peer.is_some_and(is_loopback);
    let header = request
        .headers()
        .get(AUTHORIZATION)
        .and_then(|v| v.to_str().ok());
    // A browser signed in earlier (`api/session.rs`), when it sends nothing else.
    let session = header
        .is_none()
        .then(|| crate::api::session::usable_cookie(request.method(), request.headers()))
        .flatten()
        .and_then(|id| crate::api::session::SESSIONS.find(&id, &s.session_now()));
    let caller = match session
        .map(|c| Identified::Done(Ok(c)))
        .unwrap_or_else(|| identify(&s, header, loopback))
    {
        Identified::Done(caller) => caller,
        Identified::Check { user, password } => {
            let settings = s.clone();
            tokio::task::spawn_blocking(move || login(&settings, &user, &password))
                .await
                .unwrap_or_else(|_| Err(Denied::Unavailable("the check stopped".into())))
        }
    };
    let caller = match caller.and_then(|c| admitted(&s, c)) {
        Ok(c) => c,
        Err(denied) => {
            log_refused(&s, peer, &denied, std::time::Instant::now());
            return deny_rest(&s, by_page, denied);
        }
    };
    if caller.limited() && !limited_user_may(request.method(), request.uri().path()) {
        return deny_rest(&s, by_page, Denied::NotAdmin);
    }
    request.extensions_mut().insert(caller);
    next.run(request).await
}

/// Guards routes that change files, the watch paths or the config, whatever
/// `api.auth_mode` is: the token or an administrator.
#[cfg(feature = "http")]
pub async fn require_token(
    State(state): State<AppState>,
    request: Request,
    next: Next,
) -> Response {
    let s = AuthSettings::from(&state.config.read().await.api);
    let by_page = asked_by_a_page(request.headers());
    let caller = match request.extensions().get::<Caller>() {
        Some(caller) => Ok(caller.clone()),
        // A router mounted without `identify_caller`: the token alone.
        None => {
            let header = request
                .headers()
                .get(AUTHORIZATION)
                .and_then(|v| v.to_str().ok());
            match identify(&s, header, false) {
                Identified::Done(caller) => caller,
                Identified::Check { .. } => Err(Denied::NotLoopback),
            }
        }
    };
    match caller.and_then(|c| may_change(&s, &c)) {
        Ok(()) => next.run(request).await,
        Err(denied) => deny_rest(&s, by_page, denied),
    }
}

/// The caller the gRPC interceptor found; anonymous when none ran.
#[cfg(feature = "grpc")]
pub fn grpc_caller<T>(request: &tonic::Request<T>) -> Caller {
    request
        .extensions()
        .get::<Caller>()
        .cloned()
        .unwrap_or(Caller::Anonymous)
}

/// For gRPC calls that change things, as REST's `require_token`.
#[cfg(feature = "grpc")]
pub fn grpc_may_change(api: &ApiConfig, caller: &Caller) -> Result<(), tonic::Status> {
    let s = AuthSettings::from(api);
    may_change(&s, caller).map_err(|d| d.grpc(&s))
}

/// For gRPC calls a limited user may not make.
#[cfg(feature = "grpc")]
pub fn grpc_not_limited(api: &ApiConfig, caller: &Caller) -> Result<(), tonic::Status> {
    if caller.limited() {
        Err(Denied::NotAdmin.grpc(&AuthSettings::from(api)))
    } else {
        Ok(())
    }
}

/// Runs a password check from synchronous code inside the runtime: on a
/// multi-threaded runtime the worker hands its other tasks on while it waits.
#[cfg(feature = "grpc")]
fn blocking<T>(f: impl FnOnce() -> T) -> T {
    use tokio::runtime::{Handle, RuntimeFlavor};
    match Handle::try_current() {
        Ok(h) if h.runtime_flavor() == RuntimeFlavor::MultiThread => tokio::task::block_in_place(f),
        _ => f(),
    }
}

#[cfg(feature = "grpc")]
fn grpc_identify(
    s: &AuthSettings,
    header: Option<&str>,
    peer: Option<IpAddr>,
) -> Result<Caller, tonic::Status> {
    let loopback = peer.is_some_and(is_loopback);
    let caller = match identify(s, header, loopback) {
        Identified::Done(caller) => caller,
        Identified::Check { user, password } => blocking(|| login(s, &user, &password)),
    };
    caller.and_then(|c| admitted(s, c)).map_err(|d| {
        log_refused(s, peer, &d, std::time::Instant::now());
        d.grpc(s)
    })
}

/// Builds the interceptor for gRPC services. It leaves the `Caller` in the
/// request's extensions for the methods.
///
/// Interceptors are synchronous, so the config lock can only be tried. It is
/// held just for the swap during a config change, and clients retry
/// `UNAVAILABLE`. A password the system has to check blocks this worker
/// (`block_in_place`) until it's done; remembered sign-ins don't.
#[cfg(feature = "grpc")]
pub fn grpc_interceptor(
    config: Arc<RwLock<Config>>,
) -> impl Fn(tonic::Request<()>) -> Result<tonic::Request<()>, tonic::Status> + Clone {
    move |mut request| {
        let s = AuthSettings::from(
            &config
                .try_read()
                .map_err(|_| tonic::Status::unavailable("config is reloading"))?
                .api,
        );
        let peer = request.remote_addr().map(|a| a.ip());
        let header = request
            .metadata()
            .get("authorization")
            .and_then(|v| v.to_str().ok());
        let caller = grpc_identify(&s, header, peer)?;
        request.extensions_mut().insert(caller);
        Ok(request)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(mode: AuthMode, os_login: bool) -> AuthSettings {
        AuthSettings::from(&ApiConfig {
            auth_mode: mode,
            auth_token_hash: Some(blake3::hash(b"secret").to_hex().to_string()),
            os_login,
            ..ApiConfig::default()
        })
    }

    fn basic(user: &str, password: &str) -> String {
        use base64::Engine;
        let creds = base64::engine::general_purpose::STANDARD.encode(format!("{user}:{password}"));
        format!("Basic {creds}")
    }

    fn user(admin: bool, own: bool) -> Caller {
        Caller::User(Arc::new(Login {
            name: "ann".into(),
            admin,
            home: Some("/home/ann".into()),
            own,
        }))
    }

    fn done(i: Identified) -> Result<Caller, Denied> {
        match i {
            Identified::Done(r) => r,
            Identified::Check { user, .. } => panic!("would check {user}'s password"),
        }
    }

    #[test]
    fn headers_read_as_a_token_basic_credentials_or_nothing() {
        assert_eq!(presented(None), Presented::Nothing);
        assert_eq!(
            presented(Some("Bearer abc")),
            Presented::Bearer("abc".into())
        );
        assert_eq!(
            presented(Some("bearer abc")),
            Presented::Bearer("abc".into())
        );
        assert_eq!(
            presented(Some(&basic("ann", "pa:ss word"))),
            Presented::Basic {
                user: "ann".into(),
                password: "pa:ss word".into()
            }
        );
        assert_eq!(presented(Some("Basic !!!")), Presented::Malformed);
        assert_eq!(
            presented(Some("Basic YW5u")),
            Presented::Malformed,
            "no colon"
        );
        assert_eq!(presented(Some("Bearer")), Presented::Malformed);
        assert_eq!(presented(Some("secret")), Presented::Malformed);
        assert_eq!(presented(Some("Digest x")), Presented::Malformed);
    }

    #[test]
    fn check_tells_a_bad_token_from_a_missing_configuration() {
        let hash = blake3::hash(b"secret").to_hex().to_string();
        assert_eq!(check(Some(&hash), "secret"), Ok(()));
        assert_eq!(check(Some(&hash), "nope"), Err(Denied::BadToken));
        assert_eq!(check(None, "secret"), Err(Denied::NoTokenConfigured));
        assert!(failed_sign_in(&Denied::BadToken));
        assert!(!failed_sign_in(&Denied::Missing));
        assert_eq!(
            check(Some("not-hex"), "secret"),
            Err(Denied::NoTokenConfigured)
        );
    }

    #[test]
    fn passwords_come_from_other_computers_over_tls() {
        let tls = AuthSettings::from(&ApiConfig {
            os_login: true,
            tls_cert: Some("/c.pem".into()),
            tls_key: Some("/k.pem".into()),
            ..ApiConfig::default()
        });
        assert!(matches!(
            identify(&tls, Some(&basic("ann", "pw")), false),
            Identified::Check { .. }
        ));
    }

    #[test]
    fn passwords_are_taken_only_from_this_computer_and_only_when_on() {
        let on = settings(AuthMode::All, true);
        let off = settings(AuthMode::All, false);
        let header = basic("ann", "pw");
        assert_eq!(
            done(identify(&off, Some(&header), true)).unwrap_err(),
            Denied::LoginOff
        );
        assert_eq!(
            done(identify(&on, Some(&header), false)).unwrap_err(),
            Denied::NotLoopback
        );
        assert!(matches!(
            identify(&on, Some(&header), true),
            Identified::Check { .. }
        ));
        assert!(matches!(
            done(identify(&on, Some("Bearer secret"), false)),
            Ok(Caller::Token)
        ));
        assert_eq!(
            done(identify(&on, Some("Bearer wrong"), true)).unwrap_err(),
            Denied::BadToken
        );
    }

    #[test]
    fn fsds_own_user_signs_in_from_anywhere_with_its_password() {
        let s = AuthSettings::from(&ApiConfig {
            http_user: Some("ferry".into()),
            http_password_hash: Some(fs_protocol::password::hash("pw").unwrap()),
            ..ApiConfig::default()
        });
        let Identified::Check { user, password } = identify(&s, Some(&basic("ferry", "pw")), false)
        else {
            panic!("a password the hash has to check");
        };
        assert!(matches!(
            login(&s, &user, &password),
            Ok(Caller::Account(_))
        ));
        // Remembered now, so the next call isn't hashed again.
        assert!(matches!(
            done(identify(&s, Some(&basic("ferry", "pw")), false)),
            Ok(Caller::Account(_))
        ));
        assert!(may_change(&s, &Caller::Account("ferry".into())).is_ok());
        assert_eq!(login(&s, "ferry", "wrong").unwrap_err(), Denied::BadLogin);
        // Another name, with passwords of this computer off.
        assert_eq!(
            done(identify(&s, Some(&basic("ann", "pw")), true)).unwrap_err(),
            Denied::BadLogin
        );
        #[cfg(feature = "http")]
        assert!(s.sign_in().2, "/health says a password is taken");
    }

    #[test]
    fn the_loopback_test_takes_mapped_ipv4() {
        let ip = |s: &str| s.parse::<IpAddr>().unwrap();
        assert!(is_loopback(ip("127.0.0.1")));
        assert!(is_loopback(ip("::1")));
        assert!(is_loopback(ip("::ffff:127.0.0.1")));
        assert!(!is_loopback(ip("192.168.1.2")));
        assert!(!is_loopback(ip("::ffff:192.168.1.2")));
    }

    #[test]
    fn anyone_is_let_in_only_in_writes_mode() {
        let writes = settings(AuthMode::Writes, true);
        let all = settings(AuthMode::All, true);
        assert!(admitted(&writes, Caller::Anonymous).is_ok());
        assert_eq!(
            admitted(&all, Caller::Anonymous).unwrap_err(),
            Denied::Missing
        );
        assert!(admitted(&all, user(false, false)).is_ok());
    }

    #[test]
    fn changes_need_the_token_or_an_administrator() {
        let s = settings(AuthMode::Writes, true);
        assert!(may_change(&s, &Caller::Token).is_ok());
        assert!(may_change(&s, &user(true, false)).is_ok());
        assert!(may_change(&s, &user(false, true)).is_ok());
        assert_eq!(
            may_change(&s, &user(false, false)).unwrap_err(),
            Denied::NotAdmin
        );
        assert_eq!(
            may_change(&s, &Caller::Anonymous).unwrap_err(),
            Denied::Missing
        );
        let nothing = AuthSettings::from(&ApiConfig::default());
        assert_eq!(
            may_change(&nothing, &Caller::Anonymous).unwrap_err(),
            Denied::NoTokenConfigured
        );
    }

    #[test]
    fn only_a_limited_user_has_folders_hidden() {
        assert!(Caller::Token.hidden().is_none());
        assert!(Caller::Anonymous.hidden().is_none());
        assert!(user(true, false).hidden().is_none());
        assert!(user(false, true).hidden().is_none());
        assert!(!user(false, false).hidden().is_none());
    }

    #[cfg(feature = "http")]
    #[test]
    fn a_limited_user_may_only_search_and_read_the_index_state() {
        for path in ["/search", "/stats", "/metrics", "/watch_paths", "/events"] {
            assert!(limited_user_may(&Method::GET, path), "{path}");
        }
        for path in ["/file", "/config", "/fs/read", "/archive/list", "/search/x"] {
            assert!(!limited_user_may(&Method::GET, path), "{path}");
        }
        assert!(!limited_user_may(&Method::POST, "/reindex"));
        assert!(!limited_user_may(&Method::POST, "/open"));
        assert!(!limited_user_may(&Method::POST, "/watch_paths"));
    }

    #[cfg(feature = "http")]
    #[test]
    fn a_refusal_asks_for_basic_only_when_signing_in_is_on() {
        let on = deny_rest(&settings(AuthMode::All, true), false, Denied::Missing);
        assert_eq!(on.status(), StatusCode::UNAUTHORIZED);
        let challenge = |r: &Response| {
            r.headers()
                .get(WWW_AUTHENTICATE)
                .and_then(|v| v.to_str().ok())
                .map(str::to_owned)
        };
        assert!(challenge(&on).is_some_and(|c| c.starts_with("Basic")));
        let off = deny_rest(&settings(AuthMode::All, false), false, Denied::BadToken);
        assert!(challenge(&off).is_some_and(|c| c.starts_with("Bearer")));
        let refused = deny_rest(&settings(AuthMode::All, true), false, Denied::NotLoopback);
        assert_eq!(refused.status(), StatusCode::FORBIDDEN);
        assert!(challenge(&refused).is_none());
        let by_page = deny_rest(&settings(AuthMode::All, true), true, Denied::Missing);
        assert!(challenge(&by_page).is_some_and(|c| c.starts_with("Bearer")));
    }

    #[cfg(feature = "grpc")]
    #[test]
    fn grpc_lets_anyone_in_only_in_writes_mode() {
        let writes = settings(AuthMode::Writes, false);
        let all = settings(AuthMode::All, false);
        assert!(grpc_identify(&writes, None, None).is_ok());
        assert_eq!(
            grpc_identify(&all, None, None).unwrap_err().code(),
            tonic::Code::Unauthenticated
        );
        assert!(grpc_identify(&all, Some("Bearer secret"), None).is_ok());
        assert_eq!(
            grpc_identify(&writes, Some("Bearer nope"), None)
                .unwrap_err()
                .code(),
            tonic::Code::Unauthenticated,
            "a wrong token is refused even where none is needed"
        );
    }

    #[cfg(feature = "grpc")]
    #[test]
    fn grpc_changes_need_the_token_or_an_administrator() {
        let api = ApiConfig {
            auth_token_hash: Some(blake3::hash(b"secret").to_hex().to_string()),
            ..ApiConfig::default()
        };
        assert_eq!(
            grpc_may_change(&api, &Caller::Anonymous)
                .unwrap_err()
                .code(),
            tonic::Code::Unauthenticated
        );
        assert!(grpc_may_change(&api, &Caller::Token).is_ok());
        assert_eq!(
            grpc_may_change(&api, &user(false, false))
                .unwrap_err()
                .code(),
            tonic::Code::PermissionDenied
        );
        assert_eq!(
            grpc_may_change(&ApiConfig::default(), &Caller::Anonymous)
                .unwrap_err()
                .code(),
            tonic::Code::PermissionDenied
        );
    }

    /// A client sending a wrong token over and over is logged once a minute for each address
    /// and reason, not on every call.
    #[test]
    fn a_refusal_is_logged_once_a_minute() {
        let ip = |s: &str| s.parse::<IpAddr>().unwrap();
        let now = std::time::Instant::now();
        let from = Some(ip("192.0.2.7"));
        assert!(first_refusal(from, "a-refusal-test", now));
        assert!(!first_refusal(
            from,
            "a-refusal-test",
            now + std::time::Duration::from_secs(30)
        ));
        assert!(first_refusal(Some(ip("192.0.2.8")), "a-refusal-test", now));
        assert!(first_refusal(from, "a-refusal-test-other", now));
        assert!(first_refusal(from, "a-refusal-test", now + REFUSAL_QUIET));
    }
}
