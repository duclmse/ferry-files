//! A database driver for Ferry: MySQL and MariaDB servers.
//!
//! Ferry starts it as `ferry-db-mysql serve` and speaks `ferry_db_protocol` with it. Put the
//! built executable in Ferry's drivers folder (Settings > Databases) and turn it on there.
//!
//! A session holds two connections: one runs the SQL typed in the query box, so `USE`,
//! variables and transactions carry from one statement to the next, and its results are read
//! from the server as they're paged through; the other browses the tree, tables and edits.

mod session;
mod sqltext;
mod value;

use ferry_db_protocol::{Driver, DriverInfo, Field, Result, Session};
use mysql::{Conn, DriverError, Opts, OptsBuilder, SslOpts};
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Duration;

fn main() {
    if std::env::args().nth(1).as_deref() != Some("serve") {
        eprintln!(
            "This is a database driver for Ferry. Ferry starts it as `ferry-db-mysql serve`."
        );
        std::process::exit(2);
    }
    if let Err(e) = ferry_db_protocol::serve(Mysql) {
        eprintln!("ferry-db-mysql: {e}");
        std::process::exit(1);
    }
}

struct Mysql;

impl Driver for Mysql {
    fn info(&self) -> DriverInfo {
        let f = Field::new;
        DriverInfo {
            name: "mysql".into(),
            title: "MySQL / MariaDB".into(),
            fields: vec![
                f("host", "Server", "text", "localhost"),
                f("port", "Port", "number", "3306"),
                f("database", "Database", "text", ""),
                f("user", "User", "text", "root"),
                f("password", "Password", "secret", ""),
                Field {
                    choices: [
                        ("auto", "Checked, except on this computer"),
                        ("verify", "Required, certificate checked"),
                        ("require", "Required, certificate not checked"),
                        ("prefer", "When the server offers it"),
                        ("off", "Off"),
                    ]
                    .map(|(v, t)| (v.to_string(), t.to_string()))
                    .into(),
                    ..f("tls", "TLS", "choice", "auto")
                },
                f("ca", "CA certificate", "file", ""),
            ],
        }
    }

    fn connect(&self, fields: &HashMap<String, String>, allow: bool) -> Result<Box<dyn Session>> {
        let s = Settings::from_fields(fields)?;
        Ok(Box::new(session::MySession::open(&s, allow)?))
    }
}

/// How TLS is used.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Tls {
    /// Required, and the certificate checked against the usual roots or the CA file.
    Verify,
    /// Required, any certificate accepted.
    Require,
    /// Used when the server offers it, any certificate accepted.
    Prefer,
    Off,
}

#[derive(Clone, Debug)]
pub struct Settings {
    host: String,
    port: u16,
    database: String,
    user: String,
    password: String,
    tls: Tls,
    ca: Option<PathBuf>,
}

/// This computer: no network between, so TLS is only used when the server offers it. (An SSH
/// tunnel's end is here too: the tunnel is what's encrypted.)
fn is_local(host: &str) -> bool {
    matches!(host, "localhost" | "127.0.0.1" | "::1" | "[::1]")
}

impl Settings {
    fn from_fields(f: &HashMap<String, String>) -> Result<Settings> {
        let get = |k: &str| f.get(k).map(|v| v.trim().to_string()).unwrap_or_default();
        let host = Some(get("host"))
            .filter(|h| !h.is_empty())
            .unwrap_or_else(|| "localhost".into());
        let port = match get("port").as_str() {
            "" => 3306,
            p => p
                .parse::<u16>()
                .ok()
                .filter(|&p| p > 0)
                .ok_or("The port is a number from 1 to 65535.")?,
        };
        let user = get("user");
        if user.is_empty() {
            return Err("Type the user to connect as.".into());
        }
        let tls = match get("tls").as_str() {
            "" | "auto" if is_local(&host) => Tls::Prefer,
            "" | "auto" | "verify" => Tls::Verify,
            "require" => Tls::Require,
            "prefer" => Tls::Prefer,
            "off" => Tls::Off,
            t => return Err(format!("“{t}” isn't a TLS setting this driver knows.")),
        };
        let ca = Some(get("ca")).filter(|c| !c.is_empty()).map(PathBuf::from);
        if let Some(ca) = &ca {
            if !ca.is_file() {
                return Err(format!("There's no CA certificate at {}.", ca.display()));
            }
        }
        Ok(Settings {
            host,
            port,
            database: get("database"),
            user,
            // Not trimmed: spaces may be part of it.
            password: f.get("password").cloned().unwrap_or_default(),
            tls,
            ca,
        })
    }

    /// The options for a connection, TLS on or off. `found_rows` makes an UPDATE count the rows
    /// it matched rather than those it changed, so saving a value as it was still finds its row.
    fn opts(&self, ssl: Option<SslOpts>, found_rows: bool, init: &[&str]) -> Opts {
        // IPv6 addresses go in brackets.
        let host = if self.host.contains(':') && !self.host.starts_with('[') {
            format!("[{}]", self.host)
        } else {
            self.host.clone()
        };
        let mut b = OptsBuilder::new()
            .ip_or_hostname(Some(host))
            .tcp_port(self.port)
            .user(Some(&self.user))
            .pass(Some(&self.password).filter(|p| !p.is_empty()))
            .db_name(Some(&self.database).filter(|d| !d.is_empty()))
            // Otherwise a connection to 127.0.0.1 moves to the socket the server names, which
            // through an SSH tunnel would be another server's, on this computer.
            .prefer_socket(false)
            .tcp_connect_timeout(Some(Duration::from_secs(15)))
            .ssl_opts(ssl)
            .init(init.to_vec());
        if found_rows {
            b = b.additional_capabilities(mysql::consts::CapabilityFlags::CLIENT_FOUND_ROWS);
        }
        b.into()
    }

    fn ssl(&self, check: bool) -> SslOpts {
        let ssl = SslOpts::default().with_root_cert_path(self.ca.clone());
        if check {
            ssl
        } else {
            ssl.with_danger_accept_invalid_certs(true)
                .with_danger_skip_domain_validation(true)
        }
    }

    /// Opens a connection; also says whether it uses TLS, so others to the same server do too.
    fn connect(&self, found_rows: bool, init: &[&str]) -> Result<(Conn, Option<SslOpts>)> {
        let attempt = |ssl: Option<SslOpts>| {
            Conn::new(self.opts(ssl.clone(), found_rows, init)).map(|c| (c, ssl))
        };
        let r = match self.tls {
            Tls::Off => attempt(None),
            Tls::Verify => attempt(Some(self.ssl(true))),
            Tls::Require => attempt(Some(self.ssl(false))),
            Tls::Prefer => match attempt(Some(self.ssl(false))) {
                Err(mysql::Error::DriverError(DriverError::TlsNotSupported)) => attempt(None),
                r => r,
            },
        };
        r.map_err(|e| self.connect_error(&e))
    }

    /// Why connecting failed, in words that say what to check.
    fn connect_error(&self, e: &mysql::Error) -> String {
        let at = format!("{}:{}", self.host, self.port);
        let unreachable = |kind: std::io::ErrorKind, what: &str| match kind {
            std::io::ErrorKind::ConnectionRefused => format!(
                "Nothing answered at {at}. Check the server and port, and that MySQL is running."
            ),
            std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock => {
                format!("{at} didn't answer. Check the server and port, and the network.")
            }
            _ if what.contains("lookup") || what.contains("resolve") || what.contains("host") => {
                format!("Couldn't find the server “{}”. Check its name.", self.host)
            }
            _ => format!("Couldn't connect to {at}: {what}."),
        };
        match e {
            mysql::Error::IoError(io) => unreachable(io.kind(), &io.to_string()),
            mysql::Error::DriverError(DriverError::CouldNotConnect(Some((_, what, kind)))) => {
                unreachable(*kind, what)
            }
            mysql::Error::DriverError(DriverError::ConnectTimeout) => {
                unreachable(std::io::ErrorKind::TimedOut, "")
            }
            mysql::Error::MySqlError(m) if m.code == 1045 => {
                "The server refused the user or password.".into()
            }
            mysql::Error::MySqlError(m) if m.code == 1049 => format!(
                "There's no database called “{}” on the server.",
                self.database
            ),
            mysql::Error::DriverError(DriverError::TlsNotSupported) => {
                "The server doesn't offer TLS. Choose “When the server offers it” or Off under \
                 TLS, or turn TLS on in the server."
                    .into()
            }
            mysql::Error::TlsError(t) => format!(
                "TLS failed: {t}. If you trust this server, choose “Required, certificate not \
                 checked” under TLS, or give its CA certificate."
            ),
            e => session::plain(e),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fields(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn settings_come_from_the_form() {
        let s = Settings::from_fields(&fields(&[("user", "me"), ("port", "")])).unwrap();
        assert_eq!(
            (s.host.as_str(), s.port, s.tls),
            ("localhost", 3306, Tls::Prefer)
        );
        let s =
            Settings::from_fields(&fields(&[("user", "me"), ("host", "db.example.com")])).unwrap();
        assert_eq!(s.tls, Tls::Verify);
        assert!(Settings::from_fields(&fields(&[("user", "")])).is_err());
        assert!(Settings::from_fields(&fields(&[("user", "me"), ("port", "99999")])).is_err());
        assert!(Settings::from_fields(&fields(&[("user", "me"), ("tls", "maybe")])).is_err());
        let s = Settings::from_fields(&fields(&[("user", "me"), ("password", " pw ")])).unwrap();
        assert_eq!(s.password, " pw ");
    }

    #[test]
    fn the_form_names_host_and_port_for_ssh_tunnels() {
        let keys: Vec<String> = Mysql.info().fields.into_iter().map(|f| f.key).collect();
        assert!(keys.contains(&"host".to_string()) && keys.contains(&"port".to_string()));
    }
}
