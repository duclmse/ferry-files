//! Signed-in browsers. A page can't put the bearer token on what the browser
//! fetches by itself (a picture, a download, a video's ranges), so it signs
//! in once (`POST /session`, with the token or a password) and gets an
//! HttpOnly cookie that stands for that sign-in.
//!
//! The cookie is `SameSite=Strict`, but pages on other ports of this host
//! count as the same site. So a request that changes something is taken on
//! the cookie only with the `X-Fsd-Session` header, which a page of another
//! origin can't send unless fsd's CORS lets it (`api.rest_cors_origins`).
//! Sessions live in memory: a restart signs everyone out.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

use axum::http::{header::COOKIE, HeaderMap, HeaderValue, Method};

use crate::api::auth::Caller;

pub const COOKIE_NAME: &str = "fsd_session";
pub const HEADER: &str = "x-fsd-session";
/// Unused this long, a session ends.
const IDLE: Duration = Duration::from_secs(12 * 60 * 60);
/// Most sessions kept; the one unused longest goes first.
const MOST: usize = 1024;

struct Session {
    caller: Caller,
    /// The token's digest when it began, for a token's session (fsd's own
    /// user's password hash, for its): a new token or password ends it.
    token_hash: Option<String>,
    used: Instant,
}

pub struct Sessions {
    map: Mutex<HashMap<String, Session>>,
}

pub static SESSIONS: LazyLock<Sessions> = LazyLock::new(|| Sessions {
    map: Mutex::new(HashMap::new()),
});

/// What a session's sign-in still depends on in the running config.
pub struct Now<'a> {
    pub token_hash: Option<&'a str>,
    pub os_login: bool,
    /// fsd's own user's password hash: a new password ends its sessions.
    pub account_hash: Option<&'a str>,
}

impl Sessions {
    /// Begins a session for `caller`, who signed in; its id, for the cookie.
    pub fn start(&self, caller: Caller, now: &Now) -> String {
        let mut id = String::with_capacity(64);
        for _ in 0..2 {
            id.push_str(&uuid::Uuid::new_v4().simple().to_string());
        }
        let mut map = self.map.lock().unwrap_or_else(|e| e.into_inner());
        map.retain(|_, s| s.used.elapsed() < IDLE);
        if map.len() >= MOST {
            if let Some(oldest) = map
                .iter()
                .min_by_key(|(_, s)| s.used)
                .map(|(k, _)| k.clone())
            {
                map.remove(&oldest);
            }
        }
        map.insert(
            id.clone(),
            Session {
                token_hash: match &caller {
                    Caller::Account(_) => now.account_hash,
                    _ => now.token_hash,
                }
                .map(str::to_owned),
                caller,
                used: Instant::now(),
            },
        );
        id
    }

    /// Who session `id` signed in as, while its sign-in still holds: not
    /// idle too long, the same token, passwords still taken.
    pub fn find(&self, id: &str, now: &Now) -> Option<Caller> {
        let mut map = self.map.lock().unwrap_or_else(|e| e.into_inner());
        let s = map.get_mut(id)?;
        let holds = s.used.elapsed() < IDLE
            && match s.caller {
                Caller::Token => {
                    s.token_hash.is_some() && s.token_hash.as_deref() == now.token_hash
                }
                Caller::Account(_) => {
                    s.token_hash.is_some() && s.token_hash.as_deref() == now.account_hash
                }
                Caller::User(_) => now.os_login,
                Caller::Anonymous => false,
            };
        if !holds {
            map.remove(id);
            return None;
        }
        s.used = Instant::now();
        Some(s.caller.clone())
    }

    pub fn end(&self, id: &str) {
        self.map
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(id);
    }
}

/// The session cookie's value in `headers`.
pub fn cookie(headers: &HeaderMap) -> Option<String> {
    headers
        .get_all(COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|pair| pair.trim().split_once('='))
        .find(|(name, _)| *name == COOKIE_NAME)
        .map(|(_, value)| value.to_owned())
        .filter(|v| !v.is_empty())
}

/// The session cookie, when this request may be taken on it: reading, or
/// with the header another origin can't send.
pub fn usable_cookie(method: &Method, headers: &HeaderMap) -> Option<String> {
    let reads = matches!(*method, Method::GET | Method::HEAD);
    (reads || headers.contains_key(HEADER))
        .then(|| cookie(headers))
        .flatten()
}

pub fn set_cookie(id: &str) -> HeaderValue {
    HeaderValue::from_str(&format!(
        "{COOKIE_NAME}={id}; Path=/; HttpOnly; SameSite=Strict"
    ))
    .unwrap_or_else(|_| HeaderValue::from_static("fsd_session=; Path=/; Max-Age=0"))
}

pub fn clear_cookie() -> HeaderValue {
    HeaderValue::from_static("fsd_session=; Path=/; HttpOnly; SameSite=Strict; Max-Age=0")
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: Now = Now {
        token_hash: Some("abc"),
        os_login: false,
        account_hash: Some("hash"),
    };

    #[test]
    fn a_session_holds_while_its_token_does() {
        let sessions = Sessions {
            map: Mutex::new(HashMap::new()),
        };
        let id = sessions.start(Caller::Token, &NOW);
        assert!(matches!(sessions.find(&id, &NOW), Some(Caller::Token)));
        assert!(sessions.find("other", &NOW).is_none());
        let changed = Now {
            token_hash: Some("def"),
            ..NOW
        };
        assert!(sessions.find(&id, &changed).is_none());
        // Ended for good: the old token back doesn't bring it back.
        assert!(sessions.find(&id, &NOW).is_none());
        let id = sessions.start(Caller::Token, &NOW);
        sessions.end(&id);
        assert!(sessions.find(&id, &NOW).is_none());
    }

    #[test]
    fn an_accounts_session_ends_with_a_new_password() {
        let sessions = Sessions {
            map: Mutex::new(HashMap::new()),
        };
        let id = sessions.start(Caller::Account("ann".into()), &NOW);
        assert!(matches!(sessions.find(&id, &NOW), Some(Caller::Account(_))));
        let changed = Now {
            account_hash: Some("other"),
            ..NOW
        };
        assert!(sessions.find(&id, &changed).is_none());
    }

    #[test]
    fn a_change_is_taken_on_the_cookie_only_with_the_header() {
        let mut headers = HeaderMap::new();
        headers.insert(
            COOKIE,
            HeaderValue::from_static("a=1; fsd_session=xyz; b=2"),
        );
        assert_eq!(cookie(&headers).as_deref(), Some("xyz"));
        assert_eq!(
            usable_cookie(&Method::GET, &headers).as_deref(),
            Some("xyz")
        );
        assert_eq!(usable_cookie(&Method::POST, &headers), None);
        headers.insert(HEADER, HeaderValue::from_static("1"));
        assert_eq!(
            usable_cookie(&Method::POST, &headers).as_deref(),
            Some("xyz")
        );
    }
}
