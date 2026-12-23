//! The list of server connections (Settings > Connections): SFTP, WebDAV, FTP, Everything and fsd
//! servers, S3 buckets, SMB shares and NFS exports. Each has a type, an address and how it logs in;
//! a password is kept under the connection's id (`secrets`), never here.
//!
//! The list is kept in a file (`load`, `save`). `connect` connects one, or mounts a share.

use crate::devices::connect::Info;
use crate::servers::smb::SmbMount;
use crate::state::AppState;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ConnKind {
    Sftp,
    Smb,
    Nfs,
    #[serde(rename = "webdav")]
    WebDav,
    Ftp,
    S3,
    Everything,
    /// fsd's REST API on another computer.
    Fsd,
}

impl ConnKind {
    /// As the connection form lists them: Ferry's own first, the others by their labels.
    pub const ALL: [ConnKind; 8] = [
        ConnKind::Fsd,
        ConnKind::Everything,
        ConnKind::Ftp,
        ConnKind::Nfs,
        ConnKind::S3,
        ConnKind::Sftp,
        ConnKind::Smb,
        ConnKind::WebDav,
    ];

    /// What the backend calls it in a device's `transport` ("sftp").
    pub fn key(self) -> &'static str {
        match self {
            ConnKind::Sftp => "sftp",
            ConnKind::Smb => "smb",
            ConnKind::Nfs => "nfs",
            ConnKind::WebDav => "webdav",
            ConnKind::Ftp => "ftp",
            ConnKind::S3 => "s3",
            ConnKind::Everything => "everything",
            ConnKind::Fsd => "fsd",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            ConnKind::Sftp => "SFTP",
            ConnKind::Smb => "SMB",
            ConnKind::Nfs => "NFS",
            ConnKind::WebDav => "WebDAV",
            ConnKind::Ftp => "FTP",
            ConnKind::S3 => "S3",
            ConnKind::Everything => "Everything",
            ConnKind::Fsd => "Ferry",
        }
    }

    /// Mounted by the system (a folder on the computer) rather than connected by the app.
    pub fn mounted(self) -> bool {
        matches!(self, ConnKind::Smb | ConnKind::Nfs)
    }

    /// Reached at a web address, typed whole ("https://nas:8443/dav"): `Conn::set_web_address`.
    pub fn web(self) -> bool {
        matches!(self, ConnKind::WebDav | ConnKind::S3 | ConnKind::Fsd)
    }
}

/// The port fsd's REST API listens on unless its `api.rest_port` says otherwise.
pub const FSD_PORT: u16 = 7700;
/// The port fsd's gRPC API listens on unless its `api.grpc_port` says otherwise.
pub const FSD_GRPC_PORT: u16 = 7701;

/// How a connection logs in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Auth {
    /// SFTP: this computer's ssh keys and settings. SMB: the system asks. Everything: no login.
    #[default]
    System,
    /// A user name and a saved password (`secrets`). fsd: its token, kept there too.
    Password,
    /// SFTP only: a key file, with its passphrase saved when it has one.
    Key,
    /// fsd only, where `Password` is its token: a user name and password of fsd's computer.
    Account,
}

/// One connection in the list.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Conn {
    /// Its id, also the name its password is kept under (`secrets`).
    pub id: String,
    pub kind: ConnKind,
    /// The server, without user or port ("nas", "10.0.0.2", or a host from ~/.ssh/config).
    pub host: String,
    #[serde(default)]
    pub port: Option<u16>,
    #[serde(default)]
    pub user: String,
    /// SMB: the shared folder. NFS: the exported folder ("export/photos"). WebDAV: the folder's
    /// path on the server. S3: the bucket. fsd: the path it's at, behind another web server.
    #[serde(default)]
    pub share: String,
    /// WebDAV, S3 and fsd: https rather than http. FTP: FTPS (TLS) rather than plain FTP.
    #[serde(default)]
    pub tls: bool,
    /// With `tls`: accept a certificate that isn't signed by a known authority, the first
    /// time, and remember it.
    #[serde(default)]
    pub trust: bool,
    /// S3: the region ("us-east-1"; "auto" for Cloudflare R2).
    #[serde(default)]
    pub region: String,
    /// SMB: the Windows domain or workgroup, when the server wants one.
    #[serde(default)]
    pub domain: String,
    #[serde(default)]
    pub auth: Auth,
    /// SFTP with `Auth::Key`: the key file.
    #[serde(default)]
    pub key_file: String,
    /// A password (or passphrase) is saved.
    #[serde(default)]
    pub saved: bool,
    /// The name it was given, if any ("Home NAS"): shown in place of its address.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub label: String,
    /// fsd only: through its gRPC API (`api.grpc_port`, 7701), which also changes files, rather
    /// than its REST API, which Ferry only reads.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub grpc: bool,
}

/// What connecting gave: a device, or a share mounted as a folder on the computer.
#[derive(Clone, Debug)]
pub enum Connected {
    Device(Info),
    Mounted(SmbMount),
}

impl Conn {
    /// A new connection of `kind`, with an id of its own.
    pub fn new(kind: ConnKind) -> Conn {
        let ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or_default();
        let mut c = Conn {
            id: format!("c{ms}"),
            kind,
            host: String::new(),
            port: None,
            user: String::new(),
            share: String::new(),
            tls: false,
            trust: false,
            region: String::new(),
            domain: String::new(),
            auth: Auth::System,
            key_file: String::new(),
            saved: false,
            label: String::new(),
            grpc: false,
        };
        c.set_kind(kind);
        c
    }

    /// Changes its type, and what goes with it: how it logs in, and https for WebDAV and S3.
    pub fn set_kind(&mut self, kind: ConnKind) {
        self.kind = kind;
        self.grpc &= kind == ConnKind::Fsd;
        self.tls = matches!(kind, ConnKind::WebDav | ConnKind::S3);
        if kind == ConnKind::S3 {
            self.auth = Auth::Password;
        } else if self.auth == Auth::Key && kind != ConnKind::Sftp {
            self.auth = Auth::System;
        } else if self.auth == Auth::Account && kind != ConnKind::Fsd {
            self.auth = Auth::Password;
        }
    }

    /// "https://host:port", for the kinds at a web address; fsd's with its own port when none
    /// is kept, as the backend names it.
    fn web_base(&self) -> String {
        let own = (self.kind == ConnKind::Fsd).then_some(if self.grpc {
            FSD_GRPC_PORT
        } else {
            FSD_PORT
        });
        let port = self.port.or(own);
        let port = port.map(|p| format!(":{p}")).unwrap_or_default();
        format!(
            "{}://{}{port}",
            if self.tls { "https" } else { "http" },
            self.host
        )
    }

    /// Its web address as the form shows it, "https://nas:8443/dav": no bucket for S3, whose
    /// requests are signed for an address without a folder. Empty while there's no server.
    pub fn web_address(&self) -> String {
        if self.host.is_empty() {
            return String::new();
        }
        let base = self.web_base();
        let base = match base.strip_suffix(":443") {
            Some(b) if self.tls => b,
            _ => &base,
        };
        match self.kind {
            ConnKind::S3 => base.to_string(),
            _ if self.share.is_empty() => base.to_string(),
            _ => format!("{base}/{}", self.share),
        }
    }

    /// Takes a web address typed whole: https or not, the server, its port and the path. Without
    /// "https://" or "http://" it's https, but http for fsd, which doesn't do https itself.
    pub fn set_web_address(&mut self, text: &str) -> Result<(), &'static str> {
        let t = text.trim();
        let (tls, rest) = match t.split_once("://") {
            None => (self.kind != ConnKind::Fsd, t),
            Some((scheme, rest)) => match (scheme.to_lowercase().as_str(), self.kind) {
                ("https", _) | ("webdavs" | "davs", ConnKind::WebDav) => (true, rest),
                ("http", _) | ("webdav" | "dav", ConnKind::WebDav) => (false, rest),
                _ => return Err("The address starts with https:// or http://."),
            },
        };
        let rest = rest.split(['?', '#']).next().unwrap_or_default();
        let (server, path) = rest.split_once('/').unwrap_or((rest, ""));
        if server.contains('@') {
            return Err("Leave the user name out of the address: it goes under Sign in with.");
        }
        let (host, port) = split_port(server).ok_or("The port is a number from 1 to 65535.")?;
        let path = path.trim_matches('/');
        if self.kind == ConnKind::S3 {
            if !path.is_empty() {
                return Err("S3's address has no folder. The bucket goes in its own box.");
            }
        } else {
            self.share = path.to_string();
        }
        (self.tls, self.host) = (tls, host.to_string());
        // https with no port means 443; fsd kept with none is on its own.
        self.port = port.or((tls && self.kind == ConnKind::Fsd).then_some(443));
        Ok(())
    }

    /// The address the backend knows it by: "http://pc:8080", "me@box:2222", "smb://nas/Photos",
    /// "https://cloud/remote.php/dav", "me@ftp.host:2121", "https://s3.host/bucket".
    pub fn addr(&self) -> String {
        let port = self.port.map(|p| format!(":{p}")).unwrap_or_default();
        match self.kind {
            ConnKind::WebDav | ConnKind::Fsd if self.share.is_empty() => self.web_base(),
            ConnKind::WebDav | ConnKind::S3 | ConnKind::Fsd => {
                format!("{}/{}", self.web_base(), self.share)
            }
            ConnKind::Ftp if self.auth == Auth::Password && !self.user.is_empty() => {
                format!("{}@{}{port}", self.user, self.host)
            }
            ConnKind::Ftp => format!("{}{port}", self.host),
            ConnKind::Everything => format!("http://{}{port}", self.host),
            ConnKind::Sftp if self.user.is_empty() => format!("{}{port}", self.host),
            ConnKind::Sftp => format!("{}@{}{port}", self.user, self.host),
            // A user without a saved password goes in the address, so the system asks for theirs.
            ConnKind::Smb if !self.user.is_empty() && self.auth == Auth::System => {
                format!("smb://{}@{}{port}/{}", self.user, self.host, self.share)
            }
            ConnKind::Smb => format!("smb://{}{port}/{}", self.host, self.share),
            ConnKind::Nfs => format!("nfs://{}/{}", self.host, self.share),
        }
    }

    /// As it's shown: "me@box:2222", "nas/Photos", "pc:8080".
    pub fn name(&self) -> String {
        let port = self.port.map(|p| format!(":{p}")).unwrap_or_default();
        let user = if self.user.is_empty() {
            String::new()
        } else {
            format!("{}@", self.user)
        };
        match self.kind {
            ConnKind::Smb => format!("{user}{}{port}/{}", self.host, self.share),
            ConnKind::Nfs => format!("{}:/{}", self.host, self.share),
            ConnKind::WebDav | ConnKind::Fsd if !self.share.is_empty() => {
                format!("{user}{}{port}/{}", self.host, self.share)
            }
            // The user here is the access key: not shown.
            ConnKind::S3 => format!("{}{port}/{}", self.host, self.share),
            _ => format!("{user}{}{port}", self.host),
        }
    }

    /// As the sidebar shows it: the name it was given, else its address as `name` gives it.
    pub fn title(&self) -> String {
        match self.label.trim() {
            "" => self.name(),
            l => l.to_string(),
        }
    }

    /// The id of the password to log in with, when one is saved and used.
    fn secret(&self) -> Option<String> {
        (self.saved && self.auth != Auth::System).then(|| self.id.clone())
    }

    /// What's wrong with it before trying to connect, if anything.
    pub fn problem(&self) -> Option<&'static str> {
        if self.host.trim().is_empty()
            || self
                .host
                .contains(|c: char| c.is_whitespace() || "/\\@".contains(c))
            || self.host.starts_with('-')
        {
            return Some("Enter the server's name or address, without a user or folder.");
        }
        if self.kind == ConnKind::Smb && self.share.trim().is_empty() {
            return Some("Enter the shared folder's name.");
        }
        if self.kind == ConnKind::Nfs && self.share.trim().trim_matches('/').is_empty() {
            return Some("Enter the exported folder, like /export/photos.");
        }
        if self.kind == ConnKind::S3 && (self.share.trim().is_empty() || self.share.contains('/')) {
            return Some("Enter the bucket's name.");
        }
        if self.kind == ConnKind::S3 && self.user.trim().is_empty() {
            return Some("Enter the access key ID.");
        }
        let wants_user = match self.auth {
            Auth::Password => !matches!(self.kind, ConnKind::Sftp | ConnKind::Fsd),
            Auth::Account => true,
            _ => false,
        };
        if wants_user && self.user.trim().is_empty() {
            return Some("Enter the user name to log in with.");
        }
        // fsd refuses a password from another computer, but only once it has crossed the network
        // unencrypted.
        if self.auth == Auth::Account && !self.tls && !is_this_computer(&self.host) {
            return Some(
                "A Ferry server takes a user name and password only on its own computer, or over https. Use its token.",
            );
        }
        if self.grpc && !self.share.trim_matches('/').is_empty() {
            return Some("Ferry's gRPC API has no folder in its address: leave it out.");
        }
        if self.auth == Auth::Key && self.key_file.trim().is_empty() {
            return Some("Enter the key file's path, like ~/.ssh/id_ed25519.");
        }
        None
    }

    /// A new connection from an address typed in Settings > Connections ("me@box:2222",
    /// "smb://nas/Photos", "https://cloud/remote.php/dav", "nas:/export/photos"): its type guessed
    /// from it, and its parts filled in.
    pub fn from_address(text: &str) -> Conn {
        let (kind, tls) = kind_and_tls(text);
        let mut c = Conn::new(kind);
        let (user, host, port, share) = split_address(text);
        (c.user, c.host, c.port, c.share) = (user, host, port, share);
        match kind {
            ConnKind::WebDav => (c.tls, c.share) = (tls, split_path(text)),
            ConnKind::Ftp => c.tls = tls,
            _ => {}
        }
        if kind == ConnKind::Ftp && !c.user.is_empty() {
            c.auth = Auth::Password;
        }
        c
    }

    /// Whether `text` is in its host, user name or share, or its name (ignoring case).
    pub fn matches(&self, text: &str) -> bool {
        let t = text.trim().to_lowercase();
        t.is_empty()
            || [&self.label, &self.host, &self.user, &self.share]
                .iter()
                .any(|f| f.to_lowercase().contains(&t))
            || self.name().to_lowercase().contains(&t)
    }

    /// What it logs in with, as Settings > Connections shows it.
    pub fn auth_label(&self) -> &'static str {
        match (self.kind, self.auth) {
            (ConnKind::Everything, Auth::System) => "No login",
            (ConnKind::Fsd, Auth::System) => "No login",
            (ConnKind::Fsd, Auth::Password) if self.saved => "Token saved",
            (ConnKind::Fsd, Auth::Password) => "Token not saved",
            (ConnKind::Sftp, Auth::System) => "ssh keys",
            (ConnKind::Smb, Auth::System) => "System asks",
            (ConnKind::Nfs, _) => "No login",
            (ConnKind::WebDav, Auth::System) => "No login",
            (ConnKind::Ftp, Auth::System) => "Anonymous",
            (ConnKind::S3, _) if self.saved => "Key saved",
            (ConnKind::S3, _) => "Key not saved",
            (_, Auth::Password | Auth::Account) if self.saved => "Password saved",
            (_, Auth::Password | Auth::Account) => "Password not saved",
            (_, Auth::Key) => "Key file",
        }
    }

    /// Whether the connected device `info` is this connection.
    pub fn is(&self, info: &Info) -> bool {
        info.transport == self.kind.key()
            && info
                .usb
                .as_deref()
                .and_then(|u| u.split_once(':'))
                .is_some_and(|(_, addr)| addr == self.addr())
    }
}

/// Whether `host` names the computer Ferry runs on.
fn is_this_computer(host: &str) -> bool {
    // An IPv6 address is in brackets in a web address.
    let host = host.trim().trim_matches(['[', ']']);
    host.eq_ignore_ascii_case("localhost")
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
}

/// "host:port" split up, the port None when there is none ("[::1]" is an IPv6 address alone).
/// None when what's after the colon isn't a port.
fn split_port(server: &str) -> Option<(&str, Option<u16>)> {
    match server.rsplit_once(':') {
        Some((h, p)) if !p.ends_with(']') => {
            let port = p.parse::<u16>().ok().filter(|&p| p > 0)?;
            Some((h, Some(port)))
        }
        _ => Some((server, None)),
    }
}

/// "user@host:port" split up, from an address typed in Settings > Connections.
fn split_address(text: &str) -> (String, String, Option<u16>, String) {
    let t = text.trim().replace('\\', "/");
    let t = match t.split_once("://") {
        Some((_, rest)) => rest.to_string(),
        None => t.trim_start_matches('/').to_string(),
    };
    let (hostpart, share) = t.split_once('/').unwrap_or((&t, ""));
    let (user, hostport) = hostpart.rsplit_once('@').unwrap_or(("", hostpart));
    let (host, port) = split_port(hostport).unwrap_or_else(|| {
        // Not a port: left out.
        (hostport.rsplit_once(':').map_or(hostport, |(h, _)| h), None)
    });
    (
        user.to_string(),
        host.to_string(),
        port,
        share.split('/').next().unwrap_or_default().to_string(),
    )
}

/// The path after the server in a typed address ("https://cloud/remote.php/dav" → "remote.php/dav").
fn split_path(text: &str) -> String {
    let t = text.trim().replace('\\', "/");
    let t = t
        .split_once("://")
        .map_or(t.as_str(), |(_, rest)| rest)
        .trim_start_matches('/');
    t.split_once('/')
        .map(|(_, path)| path.trim_matches('/').to_string())
        .unwrap_or_default()
}

/// The type a typed address suggests, and whether it says https or FTPS.
fn kind_and_tls(text: &str) -> (ConnKind, bool) {
    let t = text.trim().to_lowercase();
    let scheme = t.split_once("://").map_or("", |(s, _)| s);
    match scheme {
        "webdav" | "dav" => return (ConnKind::WebDav, false),
        "webdavs" | "davs" | "https" => return (ConnKind::WebDav, true),
        "ftp" => return (ConnKind::Ftp, false),
        "ftps" | "ftpes" => return (ConnKind::Ftp, true),
        "s3" => return (ConnKind::S3, true),
        "nfs" => return (ConnKind::Nfs, false),
        _ => {}
    }
    // "nas:/export/photos", as NFS writes it.
    if scheme.is_empty() && t.contains(":/") {
        return (ConnKind::Nfs, false);
    }
    let kind = if t.starts_with("smb:")
        || t.starts_with("\\\\")
        || (t.contains('/')
            && !t.starts_with("sftp:")
            && !t.starts_with("ssh:")
            && !t.starts_with("http"))
    {
        ConnKind::Smb
    } else if t.starts_with("http") {
        ConnKind::Everything
    } else {
        ConnKind::Sftp
    };
    (kind, false)
}

/// Connects `c` (mounts an SMB share or NFS export). Slow: on a background thread.
pub fn connect(st: &AppState, c: &Conn) -> Result<Connected, String> {
    use crate::servers::*;
    if let Some(p) = c.problem() {
        return Err(p.into());
    }
    let user = (c.auth == Auth::Password && !c.user.is_empty()).then(|| c.user.clone());
    let addr = c.addr();
    let trust = c.tls && c.trust;
    let info = match c.kind {
        ConnKind::Everything => everything::connect(st, &addr, user, c.secret())?,
        ConnKind::Fsd => {
            let user = (c.auth == Auth::Account).then(|| c.user.trim().to_string());
            if c.grpc {
                #[cfg(feature = "grpc")]
                {
                    fsd_grpc::connect(st, &addr, user, c.secret(), trust)?
                }
                #[cfg(not(feature = "grpc"))]
                return Err(
                    "This copy of Ferry was built without gRPC. Use the server's REST API instead."
                        .into(),
                );
            } else {
                fsd_remote::connect(st, &addr, user, c.secret(), trust)?
            }
        }
        ConnKind::Sftp => {
            let key = (c.auth == Auth::Key).then(|| c.key_file.clone());
            sftp::connect(st, &addr, key, c.secret())?
        }
        ConnKind::WebDav => webdav::connect(st, &addr, user, c.secret(), trust)?,
        ConnKind::Ftp => {
            let port = c.port.map(|p| format!(":{p}")).unwrap_or_default();
            let server = format!("{}{port}", c.host);
            ftp::connect(st, &server, c.tls, trust, user, c.secret())?
        }
        ConnKind::S3 => s3::connect(
            st,
            &c.web_base(),
            c.region.trim(),
            &c.share,
            &c.user,
            c.secret(),
            trust,
        )?,
        ConnKind::Smb => {
            let domain = Some(c.domain.clone());
            return smb::mount(&addr, user, domain, c.secret()).map(Connected::Mounted);
        }
        ConnKind::Nfs => {
            return smb::mount(&addr, None, None, None).map(Connected::Mounted);
        }
    };
    Ok(Connected::Device(info))
}

/// Tries `c` without keeping it: connects, then lets go at once. A password typed in its form
/// (`password`; empty: the one saved) is kept only meanwhile, sealed in Ferry's file under an id
/// of its own, as `ssh` asks the app for it by id. A share the system mounts isn't tried: that
/// would mount it.
pub fn test(st: &AppState, c: &Conn, password: &str) -> Result<(), String> {
    use crate::servers::secrets;
    if c.kind.mounted() {
        return Err("A share is tried by connecting it.".into());
    }
    if let Some(p) = c.problem() {
        return Err(p.into());
    }
    let mut c = c.clone();
    let typed = !password.is_empty() && c.auth != Auth::System;
    if typed {
        c.id = format!("{}-test", c.id);
        secrets::set(&c.id, password, secrets::Place::Ferry)?;
        c.saved = true;
    }
    let got = connect(st, &c);
    if typed {
        let _ = secrets::clear(&c.id);
    }
    match got {
        Ok(Connected::Device(info)) => {
            st.close(&[info.id]);
            Ok(())
        }
        Ok(Connected::Mounted(_)) => Ok(()),
        Err(e) if e.contains("already added") => {
            Err("It's connected already: disconnect it to try these settings.".into())
        }
        Err(e) => Err(e),
    }
}

/// Where the connections are kept: with the app's data.
pub fn file() -> PathBuf {
    dirs::data_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("ferry-files")
        .join("connections.json")
}

/// The connections kept in `at`; none when there's no file yet.
pub fn load(at: &Path) -> Result<Vec<Conn>, String> {
    match std::fs::read(at) {
        Ok(b) => serde_json::from_slice(&b).map_err(|e| {
            format!(
                "The list of connections in {} can't be read: {e}",
                at.display()
            )
        }),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(vec![]),
        Err(e) => Err(format!("Can't read {}: {e}", at.display())),
    }
}

/// Keeps `list` in `at`: written beside it first, then put in its place, so a crash never
/// leaves half a list.
pub fn save(at: &Path, list: &[Conn]) -> Result<(), String> {
    if let Some(dir) = at.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("Can't make {}: {e}", dir.display()))?;
    }
    let text = serde_json::to_vec_pretty(list).map_err(|e| e.to_string())?;
    let new = at.with_extension("json.part");
    std::fs::write(&new, text).map_err(|e| format!("Can't write {}: {e}", new.display()))?;
    std::fs::rename(&new, at).map_err(|e| format!("Can't write {}: {e}", at.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ferry_comes_first_then_the_types_by_name() {
        let labels: Vec<&str> = ConnKind::ALL.iter().map(|k| k.label()).collect();
        assert_eq!(labels[0], "Ferry");
        let mut rest = labels[1..].to_vec();
        rest.sort_by_key(|l| l.to_lowercase());
        assert_eq!(labels[1..], rest[..]);
    }

    fn conn(kind: ConnKind, host: &str, user: &str, port: Option<u16>, share: &str) -> Conn {
        let mut c = Conn::new(kind);
        c.host = host.into();
        c.user = user.into();
        c.port = port;
        c.share = share.into();
        c
    }

    #[test]
    fn a_given_name_is_shown_and_found() {
        let mut c = conn(ConnKind::Sftp, "box", "me", None, "");
        assert_eq!(c.title(), "me@box");
        c.label = "Home box".into();
        assert_eq!(c.title(), "Home box");
        assert!(c.matches("home"));
        // Kept only when given, so older lists read the same.
        let saved = serde_json::to_string(&conn(ConnKind::Sftp, "box", "", None, "")).unwrap();
        assert!(!saved.contains("label"));
        let back: Conn = serde_json::from_str(&saved).unwrap();
        assert_eq!(back.label, "");
    }

    #[test]
    fn typed_addresses_fill_in_a_connection() {
        let c = Conn::from_address("me@box:2222");
        assert_eq!(
            (c.kind, c.user.as_str(), c.host.as_str(), c.port),
            (ConnKind::Sftp, "me", "box", Some(2222))
        );
        let c = Conn::from_address("smb://nas/Photos/2024");
        assert_eq!(
            (c.kind, c.host.as_str(), c.share.as_str()),
            (ConnKind::Smb, "nas", "Photos")
        );
        let c = Conn::from_address("\\\\nas\\Photos");
        assert_eq!((c.kind, c.share.as_str()), (ConnKind::Smb, "Photos"));
        let c = Conn::from_address("https://cloud/remote.php/dav/");
        assert_eq!(
            (c.kind, c.tls, c.share.as_str()),
            (ConnKind::WebDav, true, "remote.php/dav")
        );
        let c = Conn::from_address("ftps://me@ftp.host");
        assert_eq!(
            (c.kind, c.tls, c.auth),
            (ConnKind::Ftp, true, Auth::Password)
        );
        assert_eq!(Conn::from_address("nas:/export/photos").kind, ConnKind::Nfs);
        assert_eq!(
            Conn::from_address("http://pc:8080").kind,
            ConnKind::Everything
        );
        assert!(Conn::from_address("me@box").matches("BOX"));
        assert!(!Conn::from_address("me@box").matches("nas"));
    }

    #[test]
    fn addresses_are_the_web_views() {
        assert_eq!(
            conn(ConnKind::Sftp, "box", "me", Some(2222), "").addr(),
            "me@box:2222"
        );
        assert_eq!(
            conn(ConnKind::Smb, "nas", "", None, "Photos").addr(),
            "smb://nas/Photos"
        );
        assert_eq!(
            conn(ConnKind::WebDav, "cloud", "", None, "remote.php/dav").addr(),
            "https://cloud/remote.php/dav"
        );
        assert_eq!(
            conn(ConnKind::Fsd, "pc", "", None, "").addr(),
            "http://pc:7700"
        );
        assert_eq!(
            conn(ConnKind::Nfs, "nas", "", None, "export/photos").name(),
            "nas:/export/photos"
        );
    }

    #[test]
    fn a_web_address_is_typed_whole() {
        let typed = |kind, text: &str| {
            let mut c = Conn::new(kind);
            c.set_web_address(text).map(|()| c)
        };
        let c = typed(ConnKind::WebDav, " https://cloud:8443/remote.php/dav/ ").unwrap();
        assert_eq!(
            (c.tls, c.host.as_str(), c.port, c.share.as_str()),
            (true, "cloud", Some(8443), "remote.php/dav")
        );
        assert_eq!(c.web_address(), "https://cloud:8443/remote.php/dav");
        assert_eq!(c.web_address(), c.addr());
        // Each kind's own when it doesn't say.
        assert!(typed(ConnKind::WebDav, "cloud").unwrap().tls);
        let pc = typed(ConnKind::Fsd, "pc").unwrap();
        assert_eq!(
            (pc.addr().as_str(), pc.web_address().as_str()),
            ("http://pc:7700", "http://pc:7700")
        );
        // https means 443, behind another web server with its path; kept before without a port,
        // it was fsd's own and still is.
        let c = typed(ConnKind::Fsd, "HTTPS://nas/fsd").unwrap();
        assert_eq!(c.addr(), "https://nas:443/fsd");
        assert_eq!(c.web_address(), "https://nas/fsd");
        assert_eq!(c.name(), "nas:443/fsd");
        let mut old = conn(ConnKind::Fsd, "nas", "", None, "");
        old.tls = true;
        assert_eq!(old.web_address(), "https://nas:7700");
        let c = typed(ConnKind::WebDav, "http://[fe80::1]:8080/dav").unwrap();
        assert_eq!((c.host.as_str(), c.port), ("[fe80::1]", Some(8080)));
        assert_eq!(typed(ConnKind::Fsd, "[::1]").unwrap().host, "[::1]");
        // S3's bucket stays in its own box.
        let mut c = conn(ConnKind::S3, "s3.host", "", None, "bucket");
        assert_eq!(c.web_address(), "https://s3.host");
        c.set_web_address("http://minio:9000/").unwrap();
        assert_eq!(c.addr(), "http://minio:9000/bucket");
        for (kind, bad) in [
            (ConnKind::S3, "https://s3.host/bucket"),
            (ConnKind::WebDav, "ftp://cloud"),
            (ConnKind::Fsd, "dav://pc"),
            (ConnKind::WebDav, "https://me@cloud"),
            (ConnKind::WebDav, "cloud:99999"),
        ] {
            assert!(typed(kind, bad).is_err(), "{bad}");
        }
        assert_eq!(Conn::new(ConnKind::WebDav).web_address(), "");
        assert!(typed(ConnKind::WebDav, "").unwrap().problem().is_some());
    }

    #[test]
    fn https_to_a_port_that_only_does_http_says_so() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for mut s in listener.incoming().flatten() {
                let _ = s.read(&mut [0; 4096]);
                let _ = s.write_all(b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\n\r\n");
            }
        });
        let mut c = Conn::new(ConnKind::WebDav);
        c.set_web_address(&format!("https://127.0.0.1:{port}"))
            .unwrap();
        let e = connect(&AppState::default(), &c).err().unwrap();
        assert!(e.contains("doesn't speak https"), "{e}");
    }

    #[test]
    fn a_test_keeps_no_password_typed() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            use std::io::{Read, Write};
            for mut s in listener.incoming().flatten() {
                let _ = s.read(&mut [0; 4096]);
                let _ = s.write_all(b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\n\r\n");
            }
        });
        let mut c = Conn::new(ConnKind::WebDav);
        c.set_web_address(&format!("https://127.0.0.1:{port}"))
            .unwrap();
        c.auth = Auth::Password;
        c.user = "me".into();
        let st = AppState::default();
        assert!(test(&st, &c, "pw").is_err());
        assert_eq!(
            crate::servers::secrets::get(&format!("{}-test", c.id)),
            None
        );
        assert!(st.devs().is_empty(), "nothing stays connected");
        // Mounting isn't trying.
        let e = test(&st, &conn(ConnKind::Smb, "nas", "", None, "photos"), "")
            .err()
            .unwrap();
        assert!(e.contains("connecting it"), "{e}");
    }

    /// Settings' Connect button against a live fsd's gRPC API, as its form fills the connection
    /// in: `FERRY_FSD_GRPC` (the address typed) and `FERRY_FSD_TOKEN`, as for `fsd_grpc`'s live
    /// test. Its own certificate wants trusting; a wrong token is refused; nothing stays.
    #[cfg(feature = "grpc")]
    #[test]
    #[ignore]
    fn settings_tries_a_live_fsd_over_grpc() {
        let at = std::env::var("FERRY_FSD_GRPC").unwrap();
        let token = std::env::var("FERRY_FSD_TOKEN").unwrap();
        let st = AppState::default();
        let mut c = Conn::new(ConnKind::Fsd);
        c.grpc = true;
        c.set_web_address(&at).unwrap();
        c.auth = Auth::Password;
        assert_eq!(c.problem(), None);
        if c.tls {
            match test(&st, &c, &token) {
                Ok(()) => eprintln!("its certificate was taken without trusting it"),
                Err(e) => eprintln!("not trusted: {e}"),
            }
            c.trust = true;
        }
        test(&st, &c, &token).unwrap();
        let e = test(&st, &c, "wrong").err().unwrap();
        assert!(e.contains("didn't take the token"), "{e}");
        assert!(st.devs().is_empty(), "nothing stays connected");
        assert_eq!(
            crate::servers::secrets::get(&format!("{}-test", c.id)),
            None
        );
        // Typed without http:// it's plain, which a TLS server doesn't answer.
        if let Some(plain) = at.strip_prefix("https://") {
            c.set_web_address(plain).unwrap();
            let e = test(&st, &c, &token).err().unwrap();
            assert!(e.contains("starts with https://"), "{e}");
        }
    }

    #[test]
    fn problems_are_said_before_connecting() {
        assert!(conn(ConnKind::Sftp, "", "", None, "").problem().is_some());
        assert!(conn(ConnKind::Smb, "nas", "", None, "").problem().is_some());
        assert!(
            conn(ConnKind::S3, "s3.host", "", None, "bucket")
                .problem()
                .is_some()
        );
        assert_eq!(conn(ConnKind::Sftp, "box", "me", None, "").problem(), None);
    }

    #[test]
    fn fsd_takes_a_password_only_where_it_is_not_read_on_the_way() {
        let mut c = conn(ConnKind::Fsd, "localhost", "", None, "");
        c.auth = Auth::Account;
        assert!(c.problem().unwrap().contains("user name"));
        c.user = "ann".into();
        assert_eq!(c.problem(), None);
        c.host = "127.0.0.1".into();
        assert_eq!(c.problem(), None);
        c.host = "[::1]".into();
        assert_eq!(c.problem(), None);
        c.host = "pc".into();
        assert!(c.problem().unwrap().contains("Use its token"));
        c.tls = true;
        assert_eq!(c.problem(), None);
        // Its token may go to another computer.
        (c.tls, c.auth) = (false, Auth::Password);
        assert_eq!(c.problem(), None);
        // Another type has no such login.
        c.auth = Auth::Account;
        c.set_kind(ConnKind::WebDav);
        assert_eq!(c.auth, Auth::Password);
    }

    #[test]
    fn fsd_over_grpc_has_its_own_port_and_no_folder() {
        let mut c = conn(ConnKind::Fsd, "pc", "", None, "");
        assert_eq!(c.addr(), "http://pc:7700");
        c.grpc = true;
        assert_eq!(c.addr(), "http://pc:7701");
        c.set_web_address("https://pc:9000").unwrap();
        assert_eq!(c.addr(), "https://pc:9000");
        assert_eq!(c.problem(), None);
        c.set_web_address("http://pc/fsd").unwrap();
        assert!(c.problem().unwrap().contains("no folder"));
        // Kept only when on, so older lists read the same; another type drops it.
        let saved = serde_json::to_string(&conn(ConnKind::Fsd, "pc", "", None, "")).unwrap();
        assert!(!saved.contains("grpc"));
        c.set_kind(ConnKind::WebDav);
        assert!(!c.grpc);
    }

    #[test]
    fn the_list_is_kept_and_read_back() {
        let dir = tempfile::tempdir().unwrap();
        let at = dir.path().join("connections.json");
        assert_eq!(load(&at).unwrap(), vec![]);
        let list = vec![conn(ConnKind::Sftp, "box", "me", None, "")];
        save(&at, &list).unwrap();
        assert_eq!(load(&at).unwrap(), list);
        std::fs::write(&at, b"not json").unwrap();
        assert!(load(&at).unwrap_err().contains("can't be read"));
    }
}
