//! The connection: TLS 1.3 over TCP, each computer known by the certificate it made for itself
//! (`Me`), as SSH knows hosts by their keys. No authority is asked and no name in a certificate is
//! believed: only its fingerprint counts. Sessions are never resumed, so a computer forgotten is
//! asked who it is each time.

use ring::digest::{SHA256, digest};
use std::io::{self, Read, Write};
use std::net::{Shutdown, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use suppaftp::rustls::{
    self, CertificateError, ClientConfig, ClientConnection, DigitallySignedStruct,
    DistinguishedName, Error, ServerConfig, ServerConnection, SignatureScheme, StreamOwned,
    client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    crypto::{CryptoProvider, verify_tls13_signature},
    pki_types::{CertificateDer, PrivatePkcs8KeyDer, ServerName, UnixTime},
    server::danger::{ClientCertVerified, ClientCertVerifier},
};

/// The protocol's version, agreed on in the handshake.
const ALPN: &[u8] = b"ferry-files/1";

/// A certificate's SHA-256.
pub type Print = [u8; 32];

pub fn print_of(cert: &[u8]) -> Print {
    digest(&SHA256, cert)
        .as_ref()
        .try_into()
        .expect("SHA-256 is 32 bytes")
}

/// This computer's certificate and its private key.
#[derive(Clone)]
pub struct Me {
    pub cert: Vec<u8>,
    pub key: Vec<u8>,
}

impl Me {
    pub fn new() -> Result<Self, String> {
        let made = rcgen::generate_simple_self_signed(vec!["ferry-files".to_string()])
            .map_err(|e| format!("Couldn't make this computer's certificate: {e}"))?;
        Ok(Me {
            cert: made.cert.der().to_vec(),
            key: made.signing_key.serialize_der(),
        })
    }

    pub fn print(&self) -> Print {
        print_of(&self.cert)
    }
}

type Allowed = Arc<dyn Fn(&Print) -> bool + Send + Sync>;

/// Takes the certificates `allowed` does, once their owner has proved it holds the key.
struct Known {
    allowed: Allowed,
    provider: Arc<CryptoProvider>,
}

impl std::fmt::Debug for Known {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Known")
    }
}

impl Known {
    fn check(&self, cert: &CertificateDer<'_>) -> Result<(), Error> {
        match (self.allowed)(&print_of(cert)) {
            true => Ok(()),
            false => Err(CertificateError::ApplicationVerificationFailure.into()),
        }
    }

    fn signed(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        verify_tls13_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn schemes(&self) -> Vec<SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

fn no_tls12() -> Error {
    Error::General("only TLS 1.3 is spoken here".into())
}

impl ServerCertVerifier for Known {
    fn verify_server_cert(
        &self,
        cert: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> Result<ServerCertVerified, Error> {
        self.check(cert).map(|_| ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        Err(no_tls12())
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        self.signed(message, cert, dss)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.schemes()
    }
}

impl ClientCertVerifier for Known {
    fn root_hint_subjects(&self) -> &[DistinguishedName] {
        &[]
    }

    fn verify_client_cert(
        &self,
        cert: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: UnixTime,
    ) -> Result<ClientCertVerified, Error> {
        self.check(cert).map(|_| ClientCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        Err(no_tls12())
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        self.signed(message, cert, dss)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.schemes()
    }
}

/// How long a connection may still take, and whether it's to stop. A thread of its own closes the
/// connection then: a socket's own timeouts leave it in an unknown state on Windows.
pub struct Watch {
    limit: Mutex<(Instant, Option<Duration>)>,
    stop: Mutex<Arc<AtomicBool>>,
    timed_out: AtomicBool,
    gone: AtomicBool,
}

impl Watch {
    /// Everything up to the next call is done within `d`, however it trickles in.
    pub fn within(&self, d: Duration) {
        *self.limit.lock().unwrap_or_else(|e| e.into_inner()) = (Instant::now() + d, None);
    }

    /// From now on it may take any time, with never `d` between two reads or writes.
    pub fn idle(&self, d: Duration) {
        *self.limit.lock().unwrap_or_else(|e| e.into_inner()) = (Instant::now() + d, Some(d));
    }

    fn alive(&self) {
        let mut l = self.limit.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(d) = l.1 {
            l.0 = Instant::now() + d;
        }
    }

    /// The flag that ends the connection from now on.
    pub fn stop_on(&self, stop: Arc<AtomicBool>) {
        *self.stop.lock().unwrap_or_else(|e| e.into_inner()) = stop;
    }

    pub fn stopped(&self) -> bool {
        let stop = self.stop.lock().unwrap_or_else(|e| e.into_inner());
        stop.load(Ordering::Relaxed)
    }

    /// What to say when the connection failed with `e`.
    pub fn why(&self, e: &io::Error) -> String {
        if self.stopped() {
            return "Stopped.".into();
        }
        if self.timed_out.load(Ordering::Relaxed) {
            return "The other computer didn't answer in time.".into();
        }
        if let Some(tls) = e.get_ref().and_then(|e| e.downcast_ref::<Error>()) {
            return match tls {
                Error::InvalidCertificate(_) => {
                    "Another computer answered in its place, or its Ferry was set up again. \
                     Forget it and pair again."
                        .into()
                }
                Error::AlertReceived(rustls::AlertDescription::AccessDenied) => NOT_PAIRED.into(),
                Error::AlertReceived(rustls::AlertDescription::NoApplicationProtocol) => {
                    "The Ferry there is another version. Update the older one.".into()
                }
                e => format!("The connection failed: {e}"),
            };
        }
        match e.kind() {
            io::ErrorKind::InvalidData => e.to_string(),
            io::ErrorKind::UnexpectedEof
            | io::ErrorKind::ConnectionReset
            | io::ErrorKind::ConnectionAborted
            | io::ErrorKind::BrokenPipe
            | io::ErrorKind::NotConnected => "The other computer closed the connection.".into(),
            _ => format!("The connection failed: {e}"),
        }
    }
}

pub const NOT_PAIRED: &str = "That computer doesn't know this one. To pair, open Nearby computers \
                              in Ferry on both, then press Pair on one.";

/// The TCP connection, its time watched.
pub struct Sock {
    tcp: TcpStream,
    pub watch: Arc<Watch>,
}

impl Sock {
    pub fn new(tcp: TcpStream, limit: Duration, stop: Arc<AtomicBool>) -> io::Result<Self> {
        let _ = tcp.set_nodelay(true);
        let watch = Arc::new(Watch {
            limit: Mutex::new((Instant::now() + limit, None)),
            stop: Mutex::new(stop),
            timed_out: AtomicBool::new(false),
            gone: AtomicBool::new(false),
        });
        let (w, other) = (watch.clone(), tcp.try_clone()?);
        std::thread::Builder::new()
            .name("nearby-watch".into())
            .spawn(move || {
                while !w.gone.load(Ordering::Relaxed) {
                    let late = Instant::now() > w.limit.lock().unwrap_or_else(|e| e.into_inner()).0;
                    if late || w.stopped() {
                        w.timed_out.store(late, Ordering::Relaxed);
                        let _ = other.shutdown(Shutdown::Both);
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(100));
                }
            })?;
        Ok(Sock { tcp, watch })
    }

    /// Closes it so that what was said last still arrives: closed with bytes unread, the system
    /// would throw that away on both ends.
    fn linger(&mut self) {
        let _ = self.tcp.shutdown(Shutdown::Write);
        self.watch.within(Duration::from_secs(2));
        let mut buf = [0; 4096];
        for _ in 0..1024 {
            if !matches!(self.tcp.read(&mut buf), Ok(n) if n > 0) {
                return;
            }
        }
    }
}

impl Drop for Sock {
    fn drop(&mut self) {
        self.watch.gone.store(true, Ordering::Relaxed);
        let _ = self.tcp.shutdown(Shutdown::Both);
    }
}

impl Read for Sock {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.tcp.read(buf)?;
        self.watch.alive();
        Ok(n)
    }
}

impl Write for Sock {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let n = self.tcp.write(buf)?;
        self.watch.alive();
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.tcp.flush()
    }
}

/// A connection whose handshake is done: who's there, and a value both ends have and no one
/// between them could make the same on two connections (RFC 5705).
pub struct Link<S> {
    pub stream: S,
    pub peer: Print,
    pub binding: [u8; 32],
    pub watch: Arc<Watch>,
}

pub type Client = Link<StreamOwned<ClientConnection, Sock>>;
pub type Server = Link<StreamOwned<ServerConnection, Sock>>;

impl Server {
    /// Ends it, once what was said last has gone.
    pub fn close(mut self) {
        self.stream.conn.send_close_notify();
        let _ = self.stream.flush();
        self.stream.sock.linger();
    }
}

fn provider() -> Arc<CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

fn chain(me: &Me) -> (Vec<CertificateDer<'static>>, PrivatePkcs8KeyDer<'static>) {
    (
        vec![CertificateDer::from(me.cert.clone())],
        PrivatePkcs8KeyDer::from(me.key.clone()),
    )
}

const BINDING: &[u8] = b"EXPORTER-ferry-files-nearby";

macro_rules! linked {
    ($conn:expr, $sock:expr) => {{
        let (mut conn, mut sock) = ($conn, $sock);
        while conn.is_handshaking() {
            if let Err(e) = conn.complete_io(&mut sock) {
                sock.linger();
                return Err(e);
            }
        }
        let peer = conn
            .peer_certificates()
            .and_then(|c| c.first())
            .map(|c| print_of(c))
            .ok_or_else(|| io::Error::other("no certificate"))?;
        if conn.alpn_protocol() != Some(ALPN) {
            return Err(io::Error::other(Error::AlertReceived(
                rustls::AlertDescription::NoApplicationProtocol,
            )));
        }
        let binding = conn
            .export_keying_material([0; 32], BINDING, None)
            .map_err(io::Error::other)?;
        let watch = sock.watch.clone();
        Ok(Link {
            stream: StreamOwned::new(conn, sock),
            peer,
            binding,
            watch,
        })
    }};
}

/// Connects to the computer `allowed` knows by its certificate.
pub fn connect(
    me: &Me,
    sock: Sock,
    allowed: impl Fn(&Print) -> bool + Send + Sync + 'static,
) -> io::Result<Client> {
    let provider = provider();
    let (certs, key) = chain(me);
    let mut config = ClientConfig::builder_with_provider(provider.clone())
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(io::Error::other)?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(Known {
            allowed: Arc::new(allowed),
            provider,
        }))
        .with_client_auth_cert(certs, key.into())
        .map_err(io::Error::other)?;
    config.alpn_protocols = vec![ALPN.to_vec()];
    config.resumption = rustls::client::Resumption::disabled();
    config.enable_sni = false;
    let name = ServerName::try_from("ferry-files").map_err(io::Error::other)?;
    let conn = ClientConnection::new(Arc::new(config), name).map_err(io::Error::other)?;
    linked!(conn, sock)
}

/// Answers a computer that connected, when `allowed` knows it.
pub fn accept(
    me: &Me,
    sock: Sock,
    allowed: impl Fn(&Print) -> bool + Send + Sync + 'static,
) -> io::Result<Server> {
    let provider = provider();
    let (certs, key) = chain(me);
    let mut config = ServerConfig::builder_with_provider(provider.clone())
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(io::Error::other)?
        .with_client_cert_verifier(Arc::new(Known {
            allowed: Arc::new(allowed),
            provider,
        }))
        .with_single_cert(certs, key.into())
        .map_err(io::Error::other)?;
    config.alpn_protocols = vec![ALPN.to_vec()];
    config.session_storage = Arc::new(rustls::server::NoServerSessionStorage {});
    config.send_tls13_tickets = 0;
    let conn = ServerConnection::new(Arc::new(config)).map_err(io::Error::other)?;
    linked!(conn, sock)
}
