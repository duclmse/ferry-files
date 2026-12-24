//! fsd on another computer, as a read-only drive. fsd's REST API (`api.rest_port`, 7700 unless
//! changed) lists folders and serves files at `/fs/read`, gives Windows' drives at `/fs/drives`
//! and the folders it indexes at `/watch_paths`, and `/search` searches its index, so the filter
//! box searches below the folder as on an Everything server.
//!
//! fsd's REST API answers only on its own computer unless `api.rest_bind` says otherwise. With
//! `api.auth_mode = "all"` it wants a login on every request: its token, or with `api.os_login` a
//! user name and password of its computer, kept in the keychain. Files are only read: fsd's routes that change files aren't used, so
//! nothing on the other computer changes without the backups `Device` keeps for every write.
//!
//! Paths are the app's: "/home/me" from a Mac or Linux, "/C:/Users/me" from Windows, whose
//! drives are in "/".

use crate::device::{Result, Transport, basename, dirname, err};
use crate::servers::web;
use crate::*;
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use serde::Deserialize;
use std::io::Read;
use std::time::{Duration, Instant};

/// "http://host:7700" from what was typed: "pc", "pc:8080" or a full address, with the path a
/// web server in front of it gives it, if any ("https://nas/fsd").
fn base_url(server: &str) -> std::result::Result<String, String> {
    let s = server.trim().trim_end_matches('/');
    if s.is_empty() {
        return Err("Type the address of a computer running Ferry.".into());
    }
    let (scheme, rest) = match s.split_once("://") {
        Some((sc, rest)) if sc == "http" || sc == "https" => (sc, rest),
        Some(_) => return Err("A Ferry server's address starts with http:// or https://.".into()),
        None => ("http", s),
    };
    // No port: fsd's own.
    let (host_port, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
    let has_port = host_port
        .rsplit_once(':')
        .is_some_and(|(h, p)| !h.ends_with(':') && p.parse::<u16>().is_ok());
    Ok(if has_port {
        format!("{scheme}://{rest}")
    } else {
        format!("{scheme}://{host_port}:{DEFAULT_PORT}{path}")
    })
}

/// The port fsd's REST API listens on unless its `api.rest_port` says otherwise.
const DEFAULT_PORT: u16 = 7700;

/// The app's "/C:/Users/me" as Windows' "C:\Users\me" (a drive as "C:\"); other paths as they are.
pub(super) fn native(path: &str) -> String {
    let p = path.trim_start_matches('/');
    let b = p.as_bytes();
    if b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b.len() == 2 || b[2] == b'/')
    {
        let w = p.replace('/', "\\");
        if w.len() == 2 { format!("{w}\\") } else { w }
    } else {
        path.to_string()
    }
}

/// fsd's path ("C:\Users\me" or "/home/me") as the app's ("/C:/Users/me" or "/home/me").
pub(super) fn app_path_of(native: &str) -> String {
    let b = native.as_bytes();
    if b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':' {
        let p = native.replace('\\', "/");
        let p = p.trim_end_matches('/');
        format!("/{p}")
    } else if native.len() > 1 {
        native.trim_end_matches('/').to_string()
    } else {
        native.to_string()
    }
}

/// Whether the app's `path` is a Windows drive ("/C:").
pub(super) fn is_drive(path: &str) -> bool {
    let b = path.as_bytes();
    b.len() == 3 && b[0] == b'/' && b[1].is_ascii_alphabetic() && b[2] == b':'
}

/// An item of a folder, as `/fs/read` lists it.
#[derive(Deserialize)]
struct Listed {
    name: String,
    is_dir: bool,
    #[serde(default)]
    size: Option<u64>,
    #[serde(default)]
    mtime_secs: i64,
}

/// A drive, as `/fs/drives` gives it (only on Windows).
#[derive(Deserialize)]
pub(super) struct Drive {
    pub(super) letter: String,
}

/// A disk and its space, as `/fs/volumes` gives it.
#[derive(Deserialize)]
struct Volume {
    path: String,
    name: String,
    total_bytes: u64,
    free_bytes: u64,
}

/// The places to show, named: the drives, then the folders indexed that aren't one of them. The
/// root has no name of its own, so it's "/".
pub(super) fn places_of(drives: Vec<Drive>, roots: &[String]) -> Vec<(String, String)> {
    let mut places: Vec<(String, String)> = drives
        .into_iter()
        .map(|d| {
            let letter = d.letter.trim_end_matches(['\\', '/']).to_string();
            (letter.clone(), format!("/{letter}"))
        })
        .collect();
    places.sort();
    for r in roots {
        let path = app_path_of(r);
        if !places.iter().any(|(_, p)| *p == path) {
            let name = match basename(&path) {
                "" => "/",
                name => name,
            };
            places.push((name.to_string(), path));
        }
    }
    places
}

/// What `/watch_paths` says.
#[derive(Deserialize)]
struct Roots {
    watch_paths: Vec<String>,
}

/// A name `/search` found.
#[derive(Deserialize)]
struct Hit {
    path: String,
    name: String,
    #[serde(default)]
    size_bytes: u64,
    #[serde(default)]
    mtime: i64,
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    archive_path: Option<String>,
}

#[derive(Deserialize)]
struct Searched {
    result: Vec<Hit>,
}

/// The reason fsd gave with an error, in its `{"error": …}` answer.
fn fsd_reason(res: web::Response) -> Option<String> {
    web::text(res)
        .ok()
        .and_then(|b| serde_json::from_str::<serde_json::Value>(&b).ok())
        .and_then(|v| v["error"].as_str().map(str::to_string))
}

/// `what` and, after it, the reason fsd gave, when it gave one.
fn with_reason(what: String, why: Option<String>) -> String {
    match why {
        Some(why) => format!("{what} It says: {why}."),
        None => what,
    }
}

pub(super) fn entry(name: String, path: String, dir: bool, size: u64, mtime: i64) -> Entry {
    Entry {
        hidden: name.starts_with('.'),
        name,
        path,
        dir,
        size: if dir { 0 } else { size },
        mtime,
    }
}

fn agent_config() -> ureq::config::Config {
    web::config()
        .timeout_connect(Some(Duration::from_secs(3)))
        .timeout_global(Some(Duration::from_secs(60)))
        .build()
}

/// A query value, encoded.
fn enc(s: &str) -> String {
    utf8_percent_encode(s, NON_ALPHANUMERIC).to_string()
}

/// Most names one search gives.
pub(super) const FIND_MAX: usize = 1000;
/// How long a folder listing is reused for its pages and for looking up the files in it.
const KEEP: Duration = Duration::from_secs(10);

/// What fsd is given to say who asks.
pub enum Login {
    None,
    Token(String),
    /// A user name and password of fsd's computer.
    Account(String, String),
}

impl Login {
    /// The Authorization header.
    pub(super) fn header(&self) -> Option<String> {
        use base64::Engine;
        match self {
            Login::None => None,
            Login::Token(t) if t.trim().is_empty() => None,
            Login::Token(t) => Some(format!("Bearer {}", t.trim())),
            Login::Account(user, password) => Some(format!(
                "Basic {}",
                base64::engine::general_purpose::STANDARD.encode(format!("{user}:{password}"))
            )),
        }
    }
}

pub struct FsdRemote {
    base: String,
    /// Take its certificate whoever signed it.
    trust: bool,
    /// The Authorization header, when there's a login.
    auth: Option<String>,
    /// The places shown under it in the sidebar: Windows' drives, then the folders fsd indexes.
    places: Mutex<Vec<(String, String)>>,
    /// Whether it runs on Windows: it has drives.
    windows: bool,
    /// The last folder listed, for its pages and `stat` of the files in it.
    last: Mutex<Option<(String, Vec<Entry>, Instant)>>,
}

impl FsdRemote {
    /// Connects to the fsd at `server`: it must answer. `login` goes with every request.
    pub fn open(server: &str, login: &Login, trust: bool) -> std::result::Result<Self, String> {
        let base = base_url(server)?;
        let mut fsd = FsdRemote {
            base,
            trust,
            auth: login.header(),
            places: Mutex::new(vec![]),
            windows: false,
            last: Mutex::new(None),
        };
        let places = fsd.find_places()?;
        fsd.windows = places.iter().any(|(_, p)| is_drive(p));
        *fsd.places.lock().unwrap_or_else(|e| e.into_inner()) = places;
        Ok(fsd)
    }

    pub fn base(&self) -> &str {
        &self.base
    }

    /// What went wrong talking to fsd, in words that say what to do.
    fn failed(&self, e: web::Error) -> String {
        let base = &self.base;
        match e {
            web::Error::Status(401, res) => {
                let what = match &self.auth {
                    Some(a) if a.starts_with("Basic ") => format!(
                        "Ferry at {base} didn't take the user name and password. Check them in \
                         Settings > Connections, and that its api.os_login is on."
                    ),
                    Some(_) => format!(
                        "Ferry at {base} didn't take the token. Check it in Settings > \
                         Connections: a new token made there replaces the old one."
                    ),
                    None => format!(
                        "Ferry at {base} wants you to sign in. Choose how in Settings > Connections."
                    ),
                };
                with_reason(what, fsd_reason(*res))
            }
            web::Error::Status(404, _) => {
                format!("Ferry at {base} doesn't have that, or it was built without its REST API.")
            }
            web::Error::Status(code, res) => {
                match fsd_reason(*res) {
                    Some(why) => format!("Ferry at {base} answered with error {code}: {why}."),
                    None => format!("Ferry at {base} answered with error {code}."),
                }
            }
            web::Error::Transport(t) => web::insecure(&t, base).unwrap_or_else(|| {
                format!("Can't reach Ferry at {base}. Its REST API answers other computers only when api.rest_bind lets it.")
            }),
        }
    }

    fn get(
        &self,
        route: &str,
        range: Option<(u64, u64)>,
    ) -> std::result::Result<web::Response, web::Error> {
        let agent = web::agent(agent_config(), &self.base, self.trust);
        let mut req = agent.get(&format!("{}{route}", self.base));
        if let Some(a) = &self.auth {
            req = req.header("Authorization", a);
        }
        if let Some((start, len)) = range {
            req = req.header("Range", format!("bytes={start}-{}", start + len.max(1) - 1));
        }
        web::checked(req.call())
    }

    fn json<T: serde::de::DeserializeOwned>(&self, route: &str) -> std::result::Result<T, String> {
        let res = self.get(route, None).map_err(|e| self.failed(e))?;
        let body = web::text(res).map_err(|e| format!("Couldn't read Ferry's answer: {e}"))?;
        serde_json::from_str(&body).map_err(|_| {
            format!(
                "Ferry at {} answered something else. Is the address its REST API?",
                self.base
            )
        })
    }

    fn file_route(path: &str) -> String {
        format!("/fs/read?path={}", enc(&native(path)))
    }

    fn find_places(&self) -> std::result::Result<Vec<(String, String)>, String> {
        let drives: Vec<Drive> = self.json("/fs/drives")?;
        let roots: Roots = self.json("/watch_paths")?;
        Ok(places_of(drives, &roots.watch_paths))
    }

    fn places(&self) -> Vec<(String, String)> {
        self.places
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// The folder's items: kept for a moment, so its pages and lookups don't list it again.
    fn list(&self, path: &str, again: bool) -> Result<Vec<Entry>> {
        if !again {
            let kept = self
                .last
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .as_ref()
                .filter(|(p, _, at)| p == path && at.elapsed() < KEEP)
                .map(|(_, es, _)| es.clone());
            if let Some(es) = kept {
                return Ok(es);
            }
        }
        let entries: Vec<Entry> = if path == "/" && self.windows {
            self.places()
                .into_iter()
                .filter(|(_, p)| is_drive(p))
                .map(|(name, path)| entry(name, path, true, 0, 0))
                .collect()
        } else {
            let listed: Vec<Listed> = self.json(&Self::file_route(path)).map_err(DevError::Msg)?;
            let dir = path.trim_end_matches('/');
            listed
                .into_iter()
                .map(|l| {
                    let p = format!("{dir}/{}", l.name);
                    entry(l.name, p, l.is_dir, l.size.unwrap_or(0), l.mtime_secs)
                })
                .collect()
        };
        *self.last.lock().unwrap_or_else(|e| e.into_inner()) =
            Some((path.to_string(), entries.clone(), Instant::now()));
        Ok(entries)
    }

    fn open_file(&self, path: &str, range: Option<(u64, u64)>) -> Result<web::Response> {
        self.get(&Self::file_route(path), range)
            .map_err(|e| DevError::Msg(self.failed(e)))
    }

    /// Names under `dir` (any depth) that fsd's index has for `text`: up to `max`, and whether
    /// that's all of them.
    fn find(
        &self,
        dir: &str,
        text: &str,
        regex: bool,
        case: bool,
        typed: bool,
        max: usize,
    ) -> Result<(Vec<Entry>, bool)> {
        let query = search_query(dir, text, regex, case, typed, self.windows);
        let under = under(dir);
        let route = format!("/search?q={}&limit={max}", enc(&query));
        let found: Searched = self.json(&route).map_err(DevError::Msg)?;
        let all = found.result.len() < max;
        Ok((
            found
                .result
                .into_iter()
                .filter(|h| h.archive_path.is_none())
                .map(|h| {
                    let path = app_path_of(&h.path);
                    entry(h.name, path, h.kind == "dir", h.size_bytes, h.mtime)
                })
                .filter(|e| e.path.starts_with(&under))
                .collect(),
            all,
        ))
    }
}

impl Transport for FsdRemote {
    fn kind(&self) -> &'static str {
        "fsd"
    }

    fn label(&self) -> String {
        self.base
            .trim_start_matches("http://")
            .trim_start_matches("https://")
            .trim_end_matches(&format!(":{DEFAULT_PORT}"))
            .to_string()
    }

    fn default_dir(&self) -> String {
        self.places()
            .into_iter()
            .find(|(_, p)| !is_drive(p))
            .or_else(|| self.places().into_iter().next())
            .map(|(_, p)| p)
            .unwrap_or_else(|| "/".into())
    }

    fn quick_dirs(&self) -> Vec<(String, String)> {
        self.places()
    }

    fn listdir(&self, path: &str) -> Result<Vec<Entry>> {
        self.list(path, true)
    }

    fn listdir_page(
        &self,
        path: &str,
        offset: u64,
        count: u64,
        sort: (&str, bool),
    ) -> Option<Result<(Vec<Entry>, u64)>> {
        // fsd lists a whole folder at once: the first page lists it, the others reuse it.
        let mut all = match self.list(path, offset == 0) {
            Ok(es) => es,
            Err(e) => return Some(Err(e)),
        };
        let by_name = |a: &Entry, b: &Entry| {
            b.dir
                .cmp(&a.dir)
                .then_with(|| crate::device::name_order(&a.name, &b.name))
        };
        match sort.0 {
            "size" => all.sort_by(|a, b| {
                b.dir
                    .cmp(&a.dir)
                    .then(a.size.cmp(&b.size))
                    .then_with(|| by_name(a, b))
            }),
            "date" => all.sort_by(|a, b| {
                b.dir
                    .cmp(&a.dir)
                    .then(a.mtime.cmp(&b.mtime))
                    .then_with(|| by_name(a, b))
            }),
            _ => all.sort_by(by_name),
        }
        if !sort.1 {
            // Folders stay first.
            let split = all.iter().position(|e| !e.dir).unwrap_or(all.len());
            all[..split].reverse();
            all[split..].reverse();
        }
        let total = all.len() as u64;
        Some(Ok((
            all.into_iter()
                .skip(offset as usize)
                .take(count as usize)
                .collect(),
            total,
        )))
    }

    fn stat(&self, path: &str) -> Result<Option<Entry>> {
        if path == "/" {
            return Ok(Some(entry(String::new(), "/".into(), true, 0, 0)));
        }
        let parent = dirname(path);
        let name = basename(path);
        let found = self.list(&parent, false)?.into_iter().find(|e| {
            if self.windows {
                e.name.eq_ignore_ascii_case(name)
            } else {
                e.name == name
            }
        });
        Ok(found)
    }

    fn read(&self, path: &str) -> Result<(Vec<u8>, String)> {
        let res = self.open_file(path, None)?;
        let mut data = vec![];
        web::reader(res)
            .read_to_end(&mut data)
            .map_err(|e| DevError::Msg(format!("Couldn't read {path} from Ferry: {e}")))?;
        let version = self
            .version(path)
            .ok()
            .flatten()
            .unwrap_or_else(|| format!("{}:0", data.len()));
        Ok((data, version))
    }

    fn read_range(&self, path: &str, start: u64, len: u64) -> Result<Vec<u8>> {
        let res = self.open_file(path, Some((start, len)))?;
        // fsd answers a range with 206; a 200 is the whole file, read up to `start` and dropped.
        let skip = if res.status() == 206 { 0 } else { start };
        let mut reader = web::reader(res);
        std::io::copy(&mut (&mut reader).take(skip), &mut std::io::sink())
            .map_err(|e| DevError::Msg(e.to_string()))?;
        let mut data = vec![];
        reader
            .take(len)
            .read_to_end(&mut data)
            .map_err(|e| DevError::Msg(format!("Couldn't read {path} from Ferry: {e}")))?;
        Ok(data)
    }

    fn version(&self, path: &str) -> Result<Option<String>> {
        Ok(self
            .stat(path)?
            .filter(|e| !e.dir)
            .map(|e| format!("{}:{}", e.size, e.mtime)))
    }

    /// Streamed a piece at a time.
    fn read_into(
        &self,
        path: &str,
        out: &mut dyn std::io::Write,
        read: &mut dyn FnMut(u64),
        stop: &std::sync::atomic::AtomicBool,
    ) -> Result<String> {
        let mut r = web::reader(self.open_file(path, None)?);
        let total =
            crate::device::pour_into(&mut r, out, &format!("{path} from Ferry"), read, stop)?;
        Ok(self
            .version(path)
            .ok()
            .flatten()
            .unwrap_or_else(|| format!("{total}:0")))
    }

    fn only_read(&self) -> bool {
        true
    }

    fn replace(&self, _: &str, _: &[u8], _: bool) -> Result<String> {
        read_only()
    }

    fn streams(&self) -> bool {
        true
    }

    fn delete(&self, _: &str, _: bool) -> Result<()> {
        read_only()
    }

    fn make_dir(&self, _: &str) -> Result<()> {
        read_only()
    }

    fn rename(&self, _: &str, _: &str) -> Result<()> {
        read_only()
    }

    /// Its disks, from `/fs/volumes`: none from an fsd without it.
    fn space(&self) -> Vec<crate::device::Space> {
        self.json::<Vec<Volume>>("/fs/volumes")
            .unwrap_or_default()
            .into_iter()
            .filter(|v| v.total_bytes > 0)
            .map(|v| crate::device::Space {
                path: app_path_of(&v.path),
                name: v.name,
                free: v.free_bytes,
                total: v.total_bytes,
            })
            .collect()
    }

    fn refresh(&self) {
        *self.last.lock().unwrap_or_else(|e| e.into_inner()) = None;
        if let Ok(p) = self.find_places() {
            *self.places.lock().unwrap_or_else(|e| e.into_inner()) = p;
        }
    }

    fn search(
        &self,
        dir: &str,
        text: &str,
        regex: bool,
        case: bool,
        typed: bool,
        max: usize,
    ) -> Option<Result<(Vec<Entry>, bool)>> {
        Some(self.find(dir, text, regex, case, typed, max.min(FIND_MAX)))
    }
}

/// fsd's query for `text` below `dir`: typed in its syntax, or a name to find (a regex, or
/// matching case). The folder is in quotes, a path anywhere in the path: what's found is checked
/// against `under` too.
pub(super) fn search_query(
    dir: &str,
    text: &str,
    regex: bool,
    case: bool,
    typed: bool,
    windows: bool,
) -> String {
    let term = if typed {
        // In < > so an | in it doesn't leave the folder out of one side.
        if dir == "/" {
            text.trim().to_string()
        } else {
            format!("<{}>", text.trim())
        }
    } else {
        let text = text.trim().replace('"', "");
        let case = if case { "case: " } else { "" };
        if regex {
            format!("{case}regex: \"{text}\"")
        } else {
            format!("{case}\"{text}\"")
        }
    };
    if dir == "/" {
        term
    } else {
        let sep = if windows { '\\' } else { '/' };
        format!("\"{}{sep}\" {term}", native(dir).trim_end_matches(sep))
    }
}

/// What the paths below `dir` start with.
pub(super) fn under(dir: &str) -> String {
    if dir == "/" {
        "/".to_string()
    } else {
        format!("{}/", dir.trim_end_matches('/'))
    }
}

fn read_only<T>() -> Result<T> {
    err(
        "Files on a computer reached through Ferry can only be read. Copy them to this computer to change them.",
    )
}

/// The login for `user`'s password, or a token, kept as `secret`.
pub(super) fn login(
    user: Option<String>,
    secret: Option<String>,
) -> std::result::Result<Login, String> {
    let kept = secret.as_deref().and_then(crate::servers::secrets::get);
    Ok(match (user, kept) {
        (Some(user), Some(password)) => Login::Account(user, password),
        (Some(_), None) => {
            return Err("No password is saved for it. Type it in Settings > Connections.".into());
        }
        (None, Some(token)) => Login::Token(token),
        (None, None) => Login::None,
    })
}

/// Connects the fsd at `server` as a drive, with the password of `user` there, or its token,
/// kept in the keychain as `secret`.
/// Slow: it asks the server.
pub fn connect(
    st: &crate::state::AppState,
    server: &str,
    user: Option<String>,
    secret: Option<String>,
    trust: bool,
) -> std::result::Result<crate::devices::connect::Info, String> {
    let fsd = FsdRemote::open(server, &login(user, secret)?, trust)?;
    let (usb, taken) = (
        format!("fsd:{}", fsd.base()),
        format!("Ferry at {} is already added.", fsd.base()),
    );
    crate::servers::add_new(st, Device::new(Box::new(fsd)), usb, taken)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A token fsd refuses: the message says what to check, and fsd's reason after it.
    #[test]
    fn a_refused_token_gives_fsds_reason() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (mut c, _) = listener.accept().unwrap();
            let mut buf = [0u8; 4096];
            let _ = c.read(&mut buf);
            let body = r#"{"error":"invalid bearer token"}"#;
            let _ = write!(
                c,
                "HTTP/1.1 401 Unauthorized\r\ncontent-type: application/json\r\n\
                 content-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
        });
        let e = FsdRemote::open(
            &format!("127.0.0.1:{port}"),
            &Login::Token("old".into()),
            false,
        )
        .err()
        .unwrap();
        server.join().unwrap();
        assert!(e.contains("didn't take the token"), "{e}");
        assert!(e.ends_with("It says: invalid bearer token."), "{e}");
    }

    #[test]
    fn addresses() {
        assert_eq!(base_url("pc").unwrap(), "http://pc:7700");
        assert_eq!(base_url(" pc:8080/ ").unwrap(), "http://pc:8080");
        assert_eq!(base_url("https://nas").unwrap(), "https://nas:7700");
        assert_eq!(base_url("nas/fsd/").unwrap(), "http://nas:7700/fsd");
        assert_eq!(
            base_url("https://nas:443/fsd").unwrap(),
            "https://nas:443/fsd"
        );
        assert!(base_url("").is_err());
        assert!(base_url("ftp://pc").is_err());
    }

    #[test]
    fn paths() {
        assert_eq!(native("/C:"), "C:\\");
        assert_eq!(native("/C:/Users/me"), "C:\\Users\\me");
        assert_eq!(native("/home/me"), "/home/me");
        assert_eq!(native("/"), "/");
        assert_eq!(app_path_of("C:\\Users\\me"), "/C:/Users/me");
        assert_eq!(app_path_of("C:\\"), "/C:");
        assert_eq!(app_path_of("/home/me/"), "/home/me");
        assert_eq!(app_path_of("/"), "/");
    }

    #[test]
    fn every_place_has_a_name() {
        let pair = |n: &str, p: &str| (n.to_string(), p.to_string());
        assert_eq!(
            places_of(vec![], &["/".into(), "/home/me/".into()]),
            [pair("/", "/"), pair("me", "/home/me")]
        );
        let drives = ["D:\\", "C:\\"].map(|l| Drive { letter: l.into() });
        assert_eq!(
            places_of(drives.into(), &["C:\\".into(), "D:\\Photos".into()]),
            [
                pair("C:", "/C:"),
                pair("D:", "/D:"),
                pair("Photos", "/D:/Photos")
            ]
        );
    }

    #[test]
    fn logins_are_headers_as_fsd_reads_them() {
        assert_eq!(Login::None.header(), None);
        assert_eq!(Login::Token(" ".into()).header(), None);
        assert_eq!(
            Login::Token(" abc\n".into()).header().as_deref(),
            Some("Bearer abc")
        );
        assert_eq!(
            Login::Account("me".into(), "pw".into()).header().as_deref(),
            Some("Basic bWU6cHc=")
        );
    }

    /// Against a scratch fsd's REST API: FERRY_FSD_REST is its address, FERRY_FSD_DIR a folder
    /// it indexes, holding one.txt.
    #[test]
    #[ignore]
    fn reads_a_live_fsd() {
        let at = std::env::var("FERRY_FSD_REST").unwrap();
        let dir = std::env::var("FERRY_FSD_DIR").unwrap();
        let fsd = FsdRemote::open(&at, &Login::None, false).unwrap();
        assert!(fsd.quick_dirs().iter().any(|(_, p)| *p == dir));
        let names: Vec<String> = fsd
            .listdir(&dir)
            .unwrap()
            .into_iter()
            .map(|e| e.name)
            .collect();
        assert!(names.contains(&"one.txt".to_string()), "{names:?}");
        let (page, total) = fsd
            .listdir_page(&dir, 0, 1, ("name", true))
            .unwrap()
            .unwrap();
        assert_eq!((page.len(), total as usize), (1, names.len()));
        let one = format!("{dir}/one.txt");
        let (data, version) = fsd.read(&one).unwrap();
        let st = fsd.stat(&one).unwrap().unwrap();
        assert_eq!(st.size as usize, data.len());
        assert_eq!(version, format!("{}:{}", st.size, st.mtime));
        assert_eq!(fsd.read_range(&one, 1, 3).unwrap(), data[1..4].to_vec());
        let (found, all) = fsd.find(&dir, "one", false, false, false, 10).unwrap();
        assert!(
            all && found.iter().any(|e| e.path == one),
            "{:?}",
            found.iter().map(|e| &e.path).collect::<Vec<_>>()
        );
        assert!(fsd.replace(&one, b"x", true).is_err());
        assert!(fsd.stat(&format!("{dir}/nope")).unwrap().is_none());
    }
}
