//! A database driver for Ferry: Redis and Valkey servers.
//!
//! Ferry starts it as `ferry-db-redis serve` and speaks `ferry_db_protocol` with it. Put the
//! built executable in Ferry's drivers folder (Settings > Databases) and turn it on there.
//!
//! Each numbered database is a schema (db0, db1, …) with one table, `keys`: a row per key, with
//! its type, time to live, size and value. Its filter is a key pattern (`user:*`), as SCAN takes
//! it. The query box runs one command at a time, typed as for redis-cli.

mod cmdline;
mod render;
mod session;

use ferry_db_protocol::{Driver, DriverInfo, Field, Result, Session};
use redis::{
    Client, Connection, ConnectionAddr, IntoConnectionInfo, ProtocolVersion, RedisConnectionInfo,
    TlsCertificates,
};
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Duration;

fn main() {
    if std::env::args().nth(1).as_deref() != Some("serve") {
        eprintln!(
            "This is a database driver for Ferry. Ferry starts it as `ferry-db-redis serve`."
        );
        std::process::exit(2);
    }
    // redis takes rustls without choosing its cryptography: ring, as Ferry's own TLS uses.
    let _ = rustls::crypto::ring::default_provider().install_default();
    if let Err(e) = ferry_db_protocol::serve(Redis) {
        eprintln!("ferry-db-redis: {e}");
        std::process::exit(1);
    }
}

struct Redis;

impl Driver for Redis {
    fn info(&self) -> DriverInfo {
        let f = Field::new;
        DriverInfo {
            name: "redis".into(),
            title: "Redis / Valkey".into(),
            fields: vec![
                f("host", "Server", "text", "localhost"),
                f("port", "Port", "number", "6379"),
                f("user", "User (if it has users)", "text", ""),
                f("password", "Password", "secret", ""),
                Field {
                    choices: [
                        ("off", "Off"),
                        ("verify", "On, certificate checked"),
                        ("require", "On, certificate not checked"),
                    ]
                    .map(|(v, t)| (v.to_string(), t.to_string()))
                    .into(),
                    ..f("tls", "TLS", "choice", "off")
                },
                f("ca", "CA certificate", "file", ""),
            ],
        }
    }

    fn connect(&self, fields: &HashMap<String, String>, allow: bool) -> Result<Box<dyn Session>> {
        let s = Settings::from_fields(fields)?;
        Ok(Box::new(session::RedisSession::open(&s, allow)?))
    }
}

/// How TLS is used. Redis doesn't offer it on its plain port: a server has TLS on its port or
/// not, so there's no "when the server offers it".
#[derive(Clone, Copy, Debug, PartialEq)]
enum Tls {
    Off,
    Verify,
    /// Any certificate accepted.
    Require,
}

#[derive(Clone, Debug)]
pub struct Settings {
    host: String,
    port: u16,
    user: String,
    password: String,
    tls: Tls,
    ca: Option<PathBuf>,
}

impl Settings {
    fn from_fields(f: &HashMap<String, String>) -> Result<Settings> {
        let get = |k: &str| f.get(k).map(|v| v.trim().to_string()).unwrap_or_default();
        let host = Some(get("host"))
            .filter(|h| !h.is_empty())
            .unwrap_or_else(|| "localhost".into());
        let port = match get("port").as_str() {
            "" => 6379,
            p => p
                .parse::<u16>()
                .ok()
                .filter(|&p| p > 0)
                .ok_or("The port is a number from 1 to 65535.")?,
        };
        let tls = match get("tls").as_str() {
            "" | "off" => Tls::Off,
            "verify" => Tls::Verify,
            "require" => Tls::Require,
            t => return Err(format!("“{t}” isn't a TLS setting this driver knows.")),
        };
        let ca = Some(get("ca")).filter(|c| !c.is_empty()).map(PathBuf::from);
        if ca.is_some() && tls == Tls::Off {
            return Err("A CA certificate is for TLS: turn TLS on, or leave it empty.".into());
        }
        Ok(Settings {
            // IPv6 addresses come without brackets.
            host: host.trim_matches(['[', ']']).to_string(),
            port,
            user: get("user"),
            // Not trimmed: spaces may be part of it.
            password: f.get("password").cloned().unwrap_or_default(),
            tls,
            ca,
        })
    }

    fn client(&self, protocol: ProtocolVersion) -> Result<Client> {
        let addr = match self.tls {
            Tls::Off => ConnectionAddr::Tcp(self.host.clone(), self.port),
            Tls::Verify | Tls::Require => ConnectionAddr::TcpTls {
                host: self.host.clone(),
                port: self.port,
                insecure: self.tls == Tls::Require,
                tls_params: None,
            },
        };
        let mut redis = RedisConnectionInfo::default().set_protocol(protocol);
        if !self.user.is_empty() {
            redis = redis.set_username(&self.user);
        }
        if !self.password.is_empty() {
            redis = redis.set_password(&self.password);
        }
        let info = addr
            .into_connection_info()
            .map_err(|e| e.to_string())?
            .set_redis_settings(redis);
        match &self.ca {
            Some(ca) => {
                let root = std::fs::read(ca).map_err(|e| {
                    format!("Couldn't read the CA certificate {}: {e}", ca.display())
                })?;
                Client::build_with_tls(
                    info,
                    TlsCertificates {
                        client_tls: None,
                        root_cert: Some(root),
                    },
                )
            }
            None => Client::open(info),
        }
        .map_err(|e| self.connect_error(&e))
    }

    /// A client and its first connection: RESP3 when the server speaks it (Redis 6 and later),
    /// so hashes come back as maps; else RESP2.
    fn connect(&self) -> Result<(Client, Connection)> {
        let client = self.client(ProtocolVersion::RESP3)?;
        match client.get_connection_with_timeout(Duration::from_secs(15)) {
            Ok(c) => Ok((client, c)),
            Err(e) if e.to_string().to_ascii_uppercase().contains("HELLO") => {
                let client = self.client(ProtocolVersion::RESP2)?;
                let c = client
                    .get_connection_with_timeout(Duration::from_secs(15))
                    .map_err(|e| self.connect_error(&e))?;
                Ok((client, c))
            }
            Err(e) => Err(self.connect_error(&e)),
        }
    }

    /// Why connecting failed, in words that say what to check.
    fn connect_error(&self, e: &redis::RedisError) -> String {
        let at = format!("{}:{}", self.host, self.port);
        let text = e.to_string();
        if e.is_connection_refusal() {
            return format!(
                "Nothing answered at {at}. Check the server and port, and that Redis is running."
            );
        }
        if e.is_timeout() {
            return format!("{at} didn't answer. Check the server and port, and the network.");
        }
        match e.code() {
            Some("WRONGPASS") => return "The server refused the user or password.".into(),
            Some("NOAUTH") => {
                return "The server needs a password. Type it, and the user if it has users."
                    .into();
            }
            _ => {}
        }
        if e.kind() == redis::ErrorKind::AuthenticationFailed {
            return "The server refused the user or password.".into();
        }
        let lower = text.to_ascii_lowercase();
        if lower.contains("certificate") || lower.contains("tls") || lower.contains("handshake") {
            return format!(
                "TLS failed: {text}. If you trust this server, choose “On, certificate not \
                 checked” under TLS, or give its CA certificate. If the server has no TLS on this \
                 port, turn TLS off."
            );
        }
        if lower.contains("lookup") || lower.contains("resolve") || lower.contains("no such host") {
            return format!("Couldn't find the server “{}”. Check its name.", self.host);
        }
        session::plain(e)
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
        let s = Settings::from_fields(&fields(&[])).unwrap();
        assert_eq!(
            (s.host.as_str(), s.port, s.tls),
            ("localhost", 6379, Tls::Off)
        );
        let s = Settings::from_fields(&fields(&[("host", "[::1]"), ("tls", "verify")])).unwrap();
        assert_eq!((s.host.as_str(), s.tls), ("::1", Tls::Verify));
        assert!(Settings::from_fields(&fields(&[("port", "0")])).is_err());
        assert!(Settings::from_fields(&fields(&[("tls", "prefer")])).is_err());
        assert!(Settings::from_fields(&fields(&[("ca", "/x.pem")])).is_err());
    }

    #[test]
    fn the_form_names_host_and_port_for_ssh_tunnels() {
        let keys: Vec<String> = Redis.info().fields.into_iter().map(|f| f.key).collect();
        assert!(keys.contains(&"host".to_string()) && keys.contains(&"port".to_string()));
    }
}
