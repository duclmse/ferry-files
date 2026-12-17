//! A database server reached through an SFTP connection: the computer's `ssh -L` forwards a
//! port on this computer to the database, as the server sees it. The tunnel lasts as long as the
//! session; its password comes from the keychain the way the SFTP connection's does.

use super::{Applied, Edit, Full, Node, Opened, Page, Query, Result, Session, Structure, TableRef};
use crate::servers::sftp::{ssh_failed, Address};
use std::net::{Ipv4Addr, SocketAddr, TcpListener};
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// How long `ssh` gets to log in and start listening.
const WAIT: Duration = Duration::from_secs(20);

pub struct Tunnel {
    child: Child,
    /// Where the database is reached on this computer.
    pub local: SocketAddr,
}

/// "host:port" for `-L`, with an IPv6 address in brackets.
fn target(host: &str, port: u16) -> Result<String> {
    let host = host.trim();
    if host.is_empty() || host.starts_with('-') || host.contains(char::is_whitespace) {
        return Err("Type the database server's name, as the SSH server knows it.".into());
    }
    Ok(if host.contains(':') {
        format!("[{}]:{port}", host.trim_matches(['[', ']']))
    } else {
        format!("{host}:{port}")
    })
}

/// A port nobody's listening on. Another program could take it before `ssh` does; then `ssh`
/// stops (`ExitOnForwardFailure`) and that's said.
fn free_port() -> Result<u16> {
    TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .and_then(|l| l.local_addr())
        .map(|a| a.port())
        .map_err(|e| format!("Couldn't find a free port on this computer: {e}"))
}

/// Something listens on `port` (it can't be taken). Checked this way, not by connecting, so the
/// database doesn't see a connection that sends nothing.
fn taken(port: u16) -> bool {
    TcpListener::bind((Ipv4Addr::LOCALHOST, port)).is_err()
}

impl Tunnel {
    /// Starts `ssh` through `via` to `host:port` and waits until it's forwarding.
    pub fn open(via: &Address, host: &str, port: u16) -> Result<Tunnel> {
        let to = target(host, port)?;
        let local = free_port()?;
        Tunnel::start(via, via.forward(local, &to), local, &to, taken)
    }

    /// Runs `ssh`, made by `Address::forward(local, to)`, and waits until it's forwarding:
    /// `taken(local)` twice in a row, as a process Ferry is starting just then holds a copy of
    /// the socket that found the port for a few milliseconds, before `ssh` listens.
    fn start(
        via: &Address,
        mut ssh: std::process::Command,
        local: u16,
        to: &str,
        taken: impl Fn(u16) -> bool,
    ) -> Result<Tunnel> {
        let mut child = ssh
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("Couldn't start ssh: {e}"))?;
        // Read as it comes, so a chatty ssh never fills the pipe.
        let said = Arc::new(Mutex::new(String::new()));
        if let Some(err) = child.stderr.take() {
            let said = said.clone();
            std::thread::spawn(move || {
                use std::io::BufRead;
                for line in std::io::BufReader::new(err).lines().map_while(|l| l.ok()) {
                    let mut s = said.lock().unwrap_or_else(|e| e.into_inner());
                    s.push_str(&line);
                    s.push('\n');
                }
            });
        }
        let mut t = Tunnel {
            child,
            local: SocketAddr::from((Ipv4Addr::LOCALHOST, local)),
        };
        let started = Instant::now();
        let mut before = false;
        loop {
            if let Ok(Some(_)) = t.child.try_wait() {
                // Its last words, once the reader has them.
                std::thread::sleep(Duration::from_millis(100));
                let said = said.lock().unwrap_or_else(|e| e.into_inner()).clone();
                return Err(failed(via, to, &said));
            }
            let now = taken(local);
            if now && before {
                return Ok(t);
            }
            before = now;
            if started.elapsed() > WAIT {
                return Err(format!(
                    "{} took too long to open the tunnel. Try again, or connect without SSH.",
                    via.text()
                ));
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    /// `ssh` is still running.
    fn alive(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }
}

impl Drop for Tunnel {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn failed(via: &Address, to: &str, said: &str) -> String {
    if said.contains("forwarding") || said.contains("cannot listen") {
        format!(
            "{} wouldn't forward to {to}. Its sshd may not allow it (AllowTcpForwarding).",
            via.text()
        )
    } else {
        ssh_failed(via, said)
    }
}

/// A session reached through a tunnel, which closes with it.
pub struct Tunneled {
    pub s: Box<dyn Session>,
    pub t: Mutex<Tunnel>,
}

impl Tunneled {
    /// Says so when the tunnel is what broke.
    fn check<T>(&self, r: Result<T>) -> Result<T> {
        r.map_err(|e| {
            if self.t.lock().unwrap_or_else(|e| e.into_inner()).alive() {
                e
            } else {
                "The SSH tunnel closed. Reconnect to open it again.".into()
            }
        })
    }
}

impl Session for Tunneled {
    fn tree(&self, at: &[String]) -> Result<Vec<Node>> {
        self.check(self.s.tree(at))
    }
    fn structure(&self, table: &TableRef) -> Result<Structure> {
        self.check(self.s.structure(table))
    }
    fn count(&self, table: &TableRef) -> Result<u64> {
        self.check(self.s.count(table))
    }
    fn open(&self, query: Query, rows: usize) -> Result<Opened> {
        self.check(self.s.open(query, rows))
    }
    fn fetch(&self, cursor: u32, rows: usize) -> Result<Page> {
        self.check(self.s.fetch(cursor, rows))
    }
    fn close_cursor(&self, cursor: u32) {
        self.s.close_cursor(cursor)
    }
    fn cell(&self, cursor: u32, row: u64, col: usize) -> Result<Full> {
        self.check(self.s.cell(cursor, row, col))
    }
    fn cancel(&self) {
        self.s.cancel()
    }
    fn apply(&self, cursor: u32, edits: Vec<Edit>, dry_run: bool) -> Result<Applied> {
        self.check(self.s.apply(cursor, edits, dry_run))
    }
    fn export(&self, query: Query, format: super::export::Format, to: &Path) -> Result<u64> {
        self.check(self.s.export(query, format, to))
    }
    fn backs_up(&self) -> bool {
        self.s.backs_up()
    }
    fn file(&self) -> Option<PathBuf> {
        self.s.file()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_target_is_one_argument() {
        assert_eq!(target("db", 5432).unwrap(), "db:5432");
        assert_eq!(target("::1", 5432).unwrap(), "[::1]:5432");
        assert_eq!(target("[fe80::1]", 1).unwrap(), "[fe80::1]:1");
        assert!(target("-oProxyCommand=x", 1).is_err());
        assert!(target("a b", 1).is_err());
    }

    #[test]
    fn a_port_listened_on_is_taken() {
        let l = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = l.local_addr().unwrap().port();
        assert!(taken(port));
        drop(l);
        // A process another test is starting holds a copy of the socket for a few milliseconds.
        let dropped = Instant::now();
        while taken(port) {
            assert!(dropped.elapsed() < Duration::from_secs(5), "still taken");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    /// A port taken for a moment isn't `ssh` listening yet.
    #[cfg(unix)]
    #[test]
    fn a_port_taken_for_a_moment_is_not_the_tunnel() {
        let via = Address::parse("nobody@127.0.0.1:1").unwrap();
        let mut ssh = std::process::Command::new("sleep");
        ssh.arg("60");
        let checks = std::cell::Cell::new(0);
        let seen = [true, false, true, true];
        let taken = |_| {
            checks.set(checks.get() + 1);
            seen[checks.get() - 1]
        };
        assert!(Tunnel::start(&via, ssh, 1, "db:5432", taken).is_ok());
        assert_eq!(checks.get(), seen.len());
    }

    /// `ssh` that can't reach its server says so, rather than waiting.
    #[test]
    fn an_unreachable_server_is_said() {
        let via = Address::parse("nobody@127.0.0.1:1").unwrap();
        let e = Tunnel::open(&via, "localhost", 5432).err().unwrap();
        assert!(e.contains("127.0.0.1:1"), "{e}");
    }

    /// Through a real `ssh` to a server given as FERRY_TEST_SSH ("user@host:port"), logging in
    /// with the key in FERRY_TEST_SSH_KEY, forwarding to a little echo server here. Known hosts
    /// go to a scratch file, not ~/.ssh/known_hosts.
    #[test]
    #[ignore = "needs an SSH server: FERRY_TEST_SSH and FERRY_TEST_SSH_KEY"]
    fn a_tunnel_forwards() {
        use std::io::{Read, Write};
        let server = std::env::var("FERRY_TEST_SSH").unwrap();
        let key = std::env::var("FERRY_TEST_SSH_KEY").ok();
        let via = Address::with_login(&server, key, None).unwrap();
        let echo = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let echo_port = echo.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for c in echo.incoming().flatten() {
                let mut c = c;
                let mut b = [0u8; 64];
                let n = c.read(&mut b).unwrap_or(0);
                let _ = c.write_all(&b[..n]);
            }
        });
        let known = tempfile::NamedTempFile::new().unwrap();
        let to = target("127.0.0.1", echo_port).unwrap();
        let local = free_port().unwrap();
        let made = via.forward(local, &to);
        let mut ssh = std::process::Command::new(made.get_program());
        ssh.arg("-o")
            .arg(format!("UserKnownHostsFile={}", known.path().display()))
            .args(made.get_args());
        let t = Tunnel::start(&via, ssh, local, &to, taken).unwrap();
        let mut c = std::net::TcpStream::connect(t.local).unwrap();
        c.write_all(b"hello").unwrap();
        let mut got = [0u8; 5];
        c.read_exact(&mut got).unwrap();
        assert_eq!(&got, b"hello");
        let pid = t.child.id();
        drop(t);
        // Its ssh is gone with it.
        let alive = std::process::Command::new("kill")
            .args(["-0", &pid.to_string()])
            .status()
            .unwrap();
        assert!(!alive.success());
    }
}
