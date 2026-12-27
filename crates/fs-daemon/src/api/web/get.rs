//! A web address asked for, on a blocking thread: redirects followed one by one, each connection
//! made only to an address `address` lets through.

use std::fmt;
use std::io::Read;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use ureq::unversioned::resolver::{DefaultResolver, ResolvedSocketAddrs, Resolver};
use ureq::unversioned::transport::{DefaultConnector, NextTimeout};
use ureq::{Error, http};
use url::Url;

use super::address;

/// Finds a server's addresses by its name and port.
type Lookup = Arc<dyn Fn(&str, u16) -> Vec<SocketAddr> + Send + Sync>;

/// How the network is used. Only tests change it: nothing in the config opens the refused
/// addresses.
#[derive(Clone)]
pub struct Net {
    /// Taken though `address::public` refuses them.
    allowed: Vec<SocketAddr>,
    /// Instead of the system's.
    lookup: Option<Lookup>,
    connect_within: Duration,
    byte_within: Duration,
}

impl Default for Net {
    fn default() -> Self {
        Net {
            allowed: Vec::new(),
            lookup: None,
            connect_within: Duration::from_secs(30),
            byte_within: Duration::from_secs(60),
        }
    }
}

#[cfg(test)]
impl Net {
    pub fn for_tests(
        allowed: Vec<SocketAddr>,
        byte_within: Duration,
        lookup: impl Fn(&str, u16) -> Vec<SocketAddr> + Send + Sync + 'static,
    ) -> Self {
        Net {
            allowed,
            lookup: Some(Arc::new(lookup)),
            byte_within,
            ..Net::default()
        }
    }
}

impl fmt::Debug for Net {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Net").finish_non_exhaustive()
    }
}

/// ureq connects to what this gives and looks nothing up itself, so a name can't lead elsewhere
/// between the check and the connection.
impl Resolver for Net {
    fn resolve(
        &self,
        uri: &http::Uri,
        config: &ureq::config::Config,
        timeout: NextTimeout,
    ) -> Result<ResolvedSocketAddrs, Error> {
        let found: Vec<SocketAddr> = match &self.lookup {
            Some(lookup) => {
                let port = match uri.scheme_str() {
                    Some("https") => 443,
                    _ => 80,
                };
                lookup(
                    uri.host().unwrap_or_default(),
                    uri.port_u16().unwrap_or(port),
                )
            }
            None => match DefaultResolver::default().resolve(uri, config, timeout) {
                Ok(found) => found.iter().copied().collect(),
                Err(e @ Error::Timeout(_)) => return Err(e),
                Err(_) => return Err(Error::HostNotFound),
            },
        };
        let mut out = self.empty();
        let taken = |a: &SocketAddr| {
            self.allowed.contains(a) || (address::public(a.ip()) && !address::near(*a))
        };
        for a in found.into_iter().filter(taken).take(16) {
            out.push(a);
        }
        if out.is_empty() {
            Err(Error::HostNotFound)
        } else {
            Ok(out)
        }
    }
}

/// A file about to come.
pub struct Coming {
    /// Where it was found, the redirects followed.
    pub url: Url,
    /// Its `Content-Disposition`.
    pub disposition: Option<String>,
    /// How many bytes it says it has.
    pub size: Option<u64>,
    pub body: Box<dyn Read + Send>,
}

/// Asks for `url`: its file, or why there is none.
pub fn open(url: Url, net: &Net) -> Result<Coming, String> {
    let config = ureq::config::Config::builder()
        // A proxy would look the name up itself, past the check.
        .proxy(None)
        .max_redirects(0)
        .http_status_as_error(false)
        .user_agent(concat!("fsd/", env!("CARGO_PKG_VERSION")))
        // The bytes as they are kept: a compressed answer would be saved compressed.
        .accept_encoding("identity")
        .timeout_resolve(Some(net.connect_within))
        .timeout_connect(Some(net.connect_within))
        .timeout_send_request(Some(net.byte_within))
        .timeout_recv_response(Some(net.byte_within))
        .timeout_per_read(Some(net.byte_within))
        .build();
    let agent = ureq::Agent::with_parts(config, DefaultConnector::default(), net.clone());
    let mut url = url;
    for _ in 0..=address::REDIRECTS {
        let answer = agent.get(url.as_str()).call().map_err(|e| said(&e))?;
        let header = |name: &str| {
            let value = answer.headers().get(name)?;
            Some(String::from_utf8_lossy(value.as_bytes()).into_owned())
        };
        match answer.status().as_u16() {
            301 | 302 | 303 | 307 | 308 => {
                let to = header("location").ok_or("the server sends this on, but not where to")?;
                url = address::redirected(&url, &to)?;
            }
            200 | 203 => {
                let encoded = header("content-encoding")
                    .is_some_and(|e| !e.trim().eq_ignore_ascii_case("identity"));
                return Ok(Coming {
                    disposition: header("content-disposition"),
                    // ureq may unpack an encoded body, which then has another length.
                    size: header("content-length")
                        .filter(|_| !encoded)
                        .and_then(|l| l.trim().parse().ok()),
                    url,
                    body: Box::new(answer.into_body().into_reader()),
                });
            }
            _ => return Err(format!("the server answered {}", answer.status())),
        }
    }
    Err(format!(
        "the server sends this on more than {} times",
        address::REDIRECTS
    ))
}

/// What went wrong before the file came. Only public servers get this far, so what one answered
/// may be told.
fn said(e: &Error) -> String {
    match e {
        Error::HostNotFound => address::REFUSED.into(),
        Error::Timeout(_) => "the server took too long to answer".into(),
        Error::Tls(_) | Error::Rustls(_) => format!("no secure connection to the server: {e}"),
        Error::BadUri(_) | Error::Http(_) => "the web address can't be asked for".into(),
        e => format!("the server can't be reached: {e}"),
    }
}

/// Why a file stopped coming.
pub fn broke(e: &std::io::Error) -> String {
    let timed_out = e.kind() == std::io::ErrorKind::TimedOut
        || e.get_ref()
            .and_then(|e| e.downcast_ref::<Error>())
            .is_some_and(|e| matches!(e, Error::Timeout(_)));
    if timed_out {
        "the server stopped sending".into()
    } else {
        format!("the download broke off: {e}")
    }
}
