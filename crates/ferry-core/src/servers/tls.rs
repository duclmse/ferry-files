//! TLS for FTPS and https: the certificates the user said to trust, kept by fingerprint, the
//! config that checks them, and what makes ureq use it.

use std::sync::{Arc, Mutex};
use suppaftp::rustls::client::danger::{
    HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier,
};
use suppaftp::rustls::client::WebPkiServerVerifier;
use suppaftp::rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use suppaftp::rustls::{
    self, ClientConfig, ClientConnection, DigitallySignedStruct, RootCertStore, SignatureScheme,
    StreamOwned,
};
use ureq::unversioned::transport::{
    Buffers, ConnectProxyConnector, ConnectionDetails, Connector, Either, LazyBuffers, NextTimeout,
    TcpConnector, Transport, TransportAdapter,
};

/// SHA-256 of a certificate as "AB:CD:…".
pub fn fingerprint(der: &[u8]) -> String {
    use sha2::Digest as _;
    sha2::Sha256::digest(der)
        .iter()
        .map(|b| format!("{b:02X}"))
        .collect::<Vec<_>>()
        .join(":")
}

/// Where the fingerprints of trusted certificates are kept: FTP servers' and, since, web ones'.
pub fn pin_file() -> Option<std::path::PathBuf> {
    #[cfg(test)]
    return Some(tests::pins());
    #[cfg(not(test))]
    Some(
        dirs::config_dir()?
            .join("ferry-files")
            .join("ftp_certs.json"),
    )
}

/// The fingerprint of the certificate each "host:port" was last taken with, this run.
static SEEN: Mutex<std::collections::BTreeMap<String, String>> =
    Mutex::new(std::collections::BTreeMap::new());

/// The fingerprint of the certificate "host:port" was last taken with, this run: what another
/// server fetching from it is told to expect.
#[cfg(feature = "grpc")]
pub fn seen(key: &str) -> Option<String> {
    SEEN.lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(key)
        .cloned()
}

fn saw(key: &str, der: &[u8]) {
    SEEN.lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(key.to_string(), fingerprint(der));
}

/// The one writing the file at a time.
pub static PINS: Mutex<()> = Mutex::new(());

/// The fingerprint trusted for "host:port", if any.
pub fn pin_get(file: &std::path::Path, key: &str) -> Option<String> {
    let _g = PINS.lock().unwrap_or_else(|e| e.into_inner());
    let map: std::collections::BTreeMap<String, String> =
        serde_json::from_slice(&std::fs::read(file).ok()?).ok()?;
    map.get(key).cloned()
}

/// Trusts the fingerprint for "host:port".
pub fn pin_set(file: &std::path::Path, key: &str, fp: &str) -> std::io::Result<()> {
    let _g = PINS.lock().unwrap_or_else(|e| e.into_inner());
    let mut map: std::collections::BTreeMap<String, String> = std::fs::read(file)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    map.insert(key.to_string(), fp.to_string());
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = file.with_extension("json.tmp");
    std::fs::write(
        &tmp,
        serde_json::to_vec_pretty(&map).map_err(std::io::Error::other)?,
    )?;
    std::fs::rename(&tmp, file)
}

/// Checks a server's certificate as usual. One that fails, and that the user chose to trust, is
/// accepted the first time and its fingerprint kept; from then on only that one is accepted.
#[derive(Debug)]
pub struct Pinning {
    pub normal: Arc<WebPkiServerVerifier>,
    pub trust: bool,
    /// "host:port".
    pub key: String,
    pub file: Option<std::path::PathBuf>,
    /// Why the last certificate was refused, in words for the user (rustls's error is lost on the
    /// way out of the TLS stream).
    pub why: Arc<Mutex<Option<String>>>,
}

impl Pinning {
    fn refuse<T>(&self, message: String) -> std::result::Result<T, rustls::Error> {
        *self.why.lock().unwrap_or_else(|e| e.into_inner()) = Some(message.clone());
        Err(rustls::Error::General(message))
    }
}

impl ServerCertVerifier for Pinning {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        server_name: &ServerName<'_>,
        ocsp_response: &[u8],
        now: UnixTime,
    ) -> std::result::Result<ServerCertVerified, rustls::Error> {
        let problem = match self.normal.verify_server_cert(
            end_entity,
            intermediates,
            server_name,
            ocsp_response,
            now,
        ) {
            Ok(ok) => {
                saw(&self.key, end_entity.as_ref());
                return Ok(ok);
            }
            Err(e) => e,
        };
        let fp = fingerprint(end_entity.as_ref());
        if !self.trust {
            return self.refuse(format!(
                "The server's certificate isn't trusted ({problem}). If you know this server, tick \"Trust this server's certificate\" in Settings > Connections. Its fingerprint is {fp}."
            ));
        }
        let Some(file) = &self.file else {
            return self.refuse(
                "There's no place to keep the server's certificate, so it can't be trusted.".into(),
            );
        };
        match pin_get(file, &self.key) {
            Some(p) if p == fp => {
                saw(&self.key, end_entity.as_ref());
                Ok(ServerCertVerified::assertion())
            }
            Some(p) => self.refuse(format!(
                "The certificate of {} changed since you trusted it. Trusted: {p}. Now: {fp}. If the server was changed on purpose, remove {} from {} to trust the new one.",
                self.key,
                self.key,
                file.display()
            )),
            None => match pin_set(file, &self.key, &fp) {
                Ok(()) => {
                    saw(&self.key, end_entity.as_ref());
                    Ok(ServerCertVerified::assertion())
                }
                Err(e) => self.refuse(format!("Couldn't keep the server's certificate in {}: {e}", file.display())),
            },
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        self.normal.verify_tls12_signature(message, cert, dss)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        self.normal.verify_tls13_signature(message, cert, dss)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.normal.supported_verify_schemes()
    }
}

/// Where a refused certificate's explanation is left.
pub type Why = Arc<Mutex<Option<String>>>;

pub fn tls_config(
    trust: bool,
    host: &str,
    port: u16,
    file: Option<std::path::PathBuf>,
) -> std::result::Result<(Arc<ClientConfig>, Why), String> {
    let roots = Arc::new(RootCertStore {
        roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
    });
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let normal = WebPkiServerVerifier::builder_with_provider(roots, provider.clone())
        .build()
        .map_err(|e| e.to_string())?;
    let why = Why::default();
    let verifier = Pinning {
        normal,
        trust,
        key: format!("{host}:{port}"),
        file,
        why: why.clone(),
    };
    let cfg = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| e.to_string())?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(verifier))
        .with_no_client_auth();
    Ok((Arc::new(cfg), why))
}

/// Why `Pinning` refused a certificate, carried out of ureq (`refused`).
#[derive(Debug)]
struct Refused(String);

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Refused {}

/// What to tell the user when `e` is a certificate refused by an agent of `trusting`.
pub fn refused(e: &ureq::Error) -> Option<&str> {
    match e {
        ureq::Error::Io(e) => Some(&e.get_ref()?.downcast_ref::<Refused>()?.0),
        _ => None,
    }
}

/// The server and port an https address is at.
fn server_of(uri: &ureq::http::Uri) -> Option<(String, u16)> {
    Some((uri.host()?.to_lowercase(), uri.port_u16().unwrap_or(443)))
}

/// An agent that accepts the certificate of the server at `base`, whoever signed it, the first
/// time, and only that one from then on (`Pinning`). Other servers, as one it redirects to, are
/// checked as usual.
pub fn trusting(config: ureq::config::Config, base: &str) -> ureq::Agent {
    let pinned = Pinned {
        server: base.parse().ok().and_then(|u| server_of(&u)),
        file: pin_file(),
    };
    // As ureq's own, but for the last.
    let connector =
        ().chain(ConnectProxyConnector::default())
            .chain(TcpConnector::default())
            .chain(pinned);
    ureq::Agent::with_parts(
        config,
        connector,
        ureq::unversioned::resolver::DefaultResolver::default(),
    )
}

/// The TLS step of `trusting`, after ureq's `RustlsConnector`, which takes no verifier.
#[derive(Debug)]
struct Pinned {
    server: Option<(String, u16)>,
    file: Option<std::path::PathBuf>,
}

impl<In: Transport> Connector<In> for Pinned {
    type Out = Either<In, Secured>;

    fn connect(
        &self,
        details: &ConnectionDetails,
        chained: Option<In>,
    ) -> Result<Option<Self::Out>, ureq::Error> {
        let Some(transport) = chained else {
            return Ok(None);
        };
        if !details.needs_tls() || transport.is_tls() {
            return Ok(Some(Either::A(transport)));
        }
        let bad = ureq::Error::Tls;
        let (host, port) = server_of(details.uri).ok_or(bad("the address has no server"))?;
        let trust = self.server.as_ref() == Some(&(host.clone(), port));
        let (config, why) = tls_config(trust, &host, port, self.file.clone())
            .map_err(|e| ureq::Error::Other(e.into()))?;
        let name = ServerName::try_from(host.trim_matches(['[', ']']).to_string())
            .map_err(|_| bad("the server's name isn't valid"))?;
        let mut conn = ClientConnection::new(config, name)?;
        let mut sock = TransportAdapter::new(transport.boxed(), details.current_time.clone());
        sock.set_timeout(details.timeout);
        if let Err(e) = conn.complete_io(&mut sock) {
            let why = why.lock().unwrap_or_else(|e| e.into_inner()).take();
            return Err(match why {
                Some(w) => std::io::Error::new(std::io::ErrorKind::InvalidData, Refused(w)).into(),
                None => e.into(),
            });
        }
        Ok(Some(Either::B(Secured {
            buffers: LazyBuffers::new(
                details.config.input_buffer_size(),
                details.config.output_buffer_size(),
            ),
            stream: StreamOwned::new(conn, sock),
        })))
    }
}

/// A connection over TLS, for ureq.
struct Secured {
    buffers: LazyBuffers,
    stream: StreamOwned<ClientConnection, TransportAdapter>,
}

impl std::fmt::Debug for Secured {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Secured").finish_non_exhaustive()
    }
}

impl Transport for Secured {
    fn buffers(&mut self) -> &mut dyn Buffers {
        &mut self.buffers
    }

    fn transmit_output(&mut self, amount: usize, timeout: NextTimeout) -> Result<(), ureq::Error> {
        use std::io::Write;
        self.stream.sock.set_timeout(timeout);
        self.stream.write_all(&self.buffers.output()[..amount])?;
        Ok(())
    }

    fn await_input(&mut self, timeout: NextTimeout) -> Result<bool, ureq::Error> {
        use std::io::Read;
        self.stream.sock.set_timeout(timeout);
        let n = self.stream.read(self.buffers.input_append_buf())?;
        self.buffers.input_appended(n);
        Ok(n > 0)
    }

    fn is_open(&mut self) -> bool {
        self.stream.sock.get_mut().is_open()
    }

    fn is_tls(&self) -> bool {
        true
    }
}

#[cfg(test)]
mod tests;
