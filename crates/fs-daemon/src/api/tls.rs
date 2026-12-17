//! TLS for REST and gRPC (`api.tls_cert`, `api.tls_key`): rustls with ring.

use std::path::Path;

/// A certificate chain and its private key, as PEM files hold them.
pub struct Pem {
    pub cert: Vec<u8>,
    pub key: Vec<u8>,
}

/// Reads the files `ApiConfig::tls` names.
pub async fn read(cert: &Path, key: &Path) -> Result<Pem, String> {
    async fn one(p: &Path, setting: &str) -> Result<Vec<u8>, String> {
        tokio::fs::read(p)
            .await
            .map_err(|e| format!("cannot read api.{setting} {}: {e}", p.display()))
    }
    Ok(Pem {
        cert: one(cert, "tls_cert").await?,
        key: one(key, "tls_key").await?,
    })
}

/// Makes ring the process's provider: tonic asks rustls for the default one, which is none when
/// another crate in the build turns a second provider on.
pub fn install_provider() {
    // Err: one is installed already, which is as good.
    let _ = rustls::crypto::ring::default_provider().install_default();
}

/// SHA-256 of a certificate as "AB:CD:…", as Ferry shows one it's asked to trust.
pub fn fingerprint(der: &[u8]) -> String {
    use sha2::Digest as _;
    sha2::Sha256::digest(der)
        .iter()
        .map(|b| format!("{b:02X}"))
        .collect::<Vec<_>>()
        .join(":")
}

/// What `generate_cert` made.
pub struct Made {
    pub cert: std::path::PathBuf,
    pub key: std::path::PathBuf,
    pub fingerprint: String,
}

/// A self-signed certificate for `names` and its key, written as cert.pem and key.pem in `dir`.
/// A client trusts it by its fingerprint, as no authority vouches for it. Never writes over
/// either file: a key in use would be lost.
pub fn generate_cert(dir: &Path, names: Vec<String>) -> Result<Made, String> {
    let made = rcgen::generate_simple_self_signed(names).map_err(|e| e.to_string())?;
    let (cert, key) = (dir.join("cert.pem"), dir.join("key.pem"));
    for p in [&cert, &key] {
        if p.symlink_metadata().is_ok() {
            return Err(format!(
                "{} exists already; move it away first",
                p.display()
            ));
        }
    }
    std::fs::create_dir_all(dir).map_err(|e| format!("cannot make {}: {e}", dir.display()))?;
    write_new(&key, made.signing_key.serialize_pem().as_bytes(), true)?;
    write_new(&cert, made.cert.pem().as_bytes(), false)?;
    Ok(Made {
        fingerprint: fingerprint(made.cert.der()),
        cert,
        key,
    })
}

fn write_new(path: &Path, bytes: &[u8], secret: bool) -> Result<(), String> {
    use std::io::Write as _;
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    if secret {
        use std::os::unix::fs::OpenOptionsExt as _;
        opts.mode(0o600);
    }
    #[cfg(not(unix))]
    let _ = secret;
    opts.open(path)
        .and_then(|mut f| f.write_all(bytes))
        .map_err(|e| format!("cannot write {}: {e}", path.display()))
}

#[cfg(feature = "http")]
pub use http::{server_config, TlsListener};

#[cfg(feature = "http")]
mod http {
    use std::net::SocketAddr;
    use std::sync::Arc;
    use std::time::Duration;

    use rustls::pki_types::{pem::PemObject, CertificateDer, PrivateKeyDer};
    use tokio::net::{TcpListener, TcpStream};
    use tokio::sync::mpsc;
    use tokio_rustls::{server::TlsStream, TlsAcceptor};
    use tokio_util::sync::CancellationToken;

    use super::Pem;

    /// A client that opens a connection and says nothing holds a task only this long.
    const HANDSHAKE: Duration = Duration::from_secs(10);

    /// REST's TLS settings: HTTP/2 or HTTP/1.1, whichever the client offers.
    pub fn server_config(pem: &Pem) -> Result<Arc<rustls::ServerConfig>, String> {
        let certs = CertificateDer::pem_slice_iter(&pem.cert)
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("api.tls_cert is not a PEM certificate: {e}"))?;
        if certs.is_empty() {
            return Err("api.tls_cert holds no certificate".into());
        }
        let key = PrivateKeyDer::from_pem_slice(&pem.key)
            .map_err(|e| format!("api.tls_key is not a PEM private key: {e}"))?;
        let mut cfg = rustls::ServerConfig::builder_with_provider(Arc::new(
            rustls::crypto::ring::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .map_err(|e| e.to_string())?
        .with_no_client_auth()
        .with_single_cert(certs, key)
        .map_err(|e| format!("api.tls_cert and api.tls_key don't go together: {e}"))?;
        cfg.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
        Ok(Arc::new(cfg))
    }

    /// Connections that finished their TLS handshake, for `axum::serve`. Handshakes run in
    /// tasks of their own, so a slow client doesn't hold the next one back.
    pub struct TlsListener {
        ready: mpsc::Receiver<(TlsStream<TcpStream>, SocketAddr)>,
        local: SocketAddr,
    }

    impl TlsListener {
        /// Accepts on `tcp` until `stop`, which lets go of the port.
        pub fn new(
            tcp: TcpListener,
            cfg: Arc<rustls::ServerConfig>,
            stop: CancellationToken,
        ) -> std::io::Result<Self> {
            let local = tcp.local_addr()?;
            let (tx, ready) = mpsc::channel(64);
            let acceptor = TlsAcceptor::from(cfg);
            tokio::spawn(async move {
                loop {
                    let (sock, peer) = tokio::select! {
                        _ = stop.cancelled() => return,
                        r = tcp.accept() => match r {
                            Ok(c) => c,
                            Err(e) => {
                                // Out of file handles, say: wait rather than spin.
                                tracing::debug!("REST accept failed: {e}");
                                tokio::time::sleep(Duration::from_millis(50)).await;
                                continue;
                            }
                        },
                    };
                    let (acceptor, tx) = (acceptor.clone(), tx.clone());
                    tokio::spawn(async move {
                        match tokio::time::timeout(HANDSHAKE, acceptor.accept(sock)).await {
                            Ok(Ok(s)) => {
                                let _ = tx.send((s, peer)).await;
                            }
                            Ok(Err(e)) => tracing::debug!("TLS handshake from {peer} failed: {e}"),
                            Err(_) => tracing::debug!("TLS handshake from {peer} timed out"),
                        }
                    });
                }
            });
            Ok(Self { ready, local })
        }
    }

    impl axum::serve::Listener for TlsListener {
        type Io = TlsStream<TcpStream>;
        type Addr = SocketAddr;

        async fn accept(&mut self) -> (Self::Io, Self::Addr) {
            match self.ready.recv().await {
                Some(c) => c,
                // Stopped: the server's graceful shutdown ends it.
                None => std::future::pending().await,
            }
        }

        fn local_addr(&self) -> std::io::Result<SocketAddr> {
            Ok(self.local)
        }
    }
}

#[cfg(all(test, feature = "http"))]
mod tests {
    use super::*;
    use std::sync::Arc;
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

    #[test]
    fn a_made_certificate_is_never_written_over() {
        let dir = tempfile::tempdir().unwrap();
        let made = generate_cert(dir.path(), vec!["localhost".into()]).unwrap();
        assert_eq!(made.fingerprint.len(), 32 * 3 - 1);
        let key = std::fs::read(&made.key).unwrap();
        assert!(generate_cert(dir.path(), vec!["localhost".into()]).is_err());
        assert_eq!(std::fs::read(&made.key).unwrap(), key);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(&made.key).unwrap().permissions().mode();
            assert_eq!(mode & 0o077, 0, "the key is the owner's alone");
        }
    }

    #[test]
    fn a_key_of_another_certificate_is_refused() {
        let (a, b) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let a = generate_cert(a.path(), vec!["localhost".into()]).unwrap();
        let b = generate_cert(b.path(), vec!["localhost".into()]).unwrap();
        let pem = |c: &Path, k: &Path| Pem {
            cert: std::fs::read(c).unwrap(),
            key: std::fs::read(k).unwrap(),
        };
        assert!(server_config(&pem(&a.cert, &a.key)).is_ok());
        assert!(server_config(&pem(&a.cert, &b.key)).is_err());
        assert!(server_config(&pem(&a.key, &a.key)).is_err());
    }

    /// The router answers over TLS, and still knows the peer's address.
    #[tokio::test]
    async fn rest_answers_over_tls() {
        use axum::extract::ConnectInfo;
        use axum::serve::ListenerExt as _;
        let dir = tempfile::tempdir().unwrap();
        let made = generate_cert(dir.path(), vec!["localhost".into()]).unwrap();
        let pem = read(&made.cert, &made.key).await.unwrap();
        let tcp = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = tcp.local_addr().unwrap();
        let stop = tokio_util::sync::CancellationToken::new();
        let listener = TlsListener::new(tcp, server_config(&pem).unwrap(), stop.clone())
            .unwrap()
            .tap_io(|_| {});
        let app = axum::Router::new().route(
            "/",
            axum::routing::get(
                |ConnectInfo(peer): ConnectInfo<std::net::SocketAddr>| async move {
                    format!("hello {}", peer.ip())
                },
            ),
        );
        let stopped = stop.clone().cancelled_owned();
        let server = tokio::spawn(async move {
            axum::serve(
                listener,
                app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
            )
            .with_graceful_shutdown(stopped)
            .await
        });

        let mut roots = rustls::RootCertStore::empty();
        use rustls::pki_types::pem::PemObject as _;
        for c in rustls::pki_types::CertificateDer::pem_slice_iter(&pem.cert) {
            roots.add(c.unwrap()).unwrap();
        }
        let client = rustls::ClientConfig::builder_with_provider(Arc::new(
            rustls::crypto::ring::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_root_certificates(roots)
        .with_no_client_auth();
        let connector = tokio_rustls::TlsConnector::from(Arc::new(client));
        let tcp = tokio::net::TcpStream::connect(addr).await.unwrap();
        let name = rustls::pki_types::ServerName::try_from("localhost").unwrap();
        let mut tls = connector.connect(name, tcp).await.unwrap();
        tls.write_all(b"GET / HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
            .await
            .unwrap();
        let mut answer = String::new();
        tls.read_to_string(&mut answer).await.unwrap();
        assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
        assert!(answer.ends_with("hello 127.0.0.1"), "{answer}");

        // Plain HTTP to the same port gets no answer.
        let mut plain = tokio::net::TcpStream::connect(addr).await.unwrap();
        plain
            .write_all(b"GET / HTTP/1.1\r\nHost: localhost\r\n\r\n")
            .await
            .unwrap();
        let mut got = Vec::new();
        let _ = plain.read_to_end(&mut got).await;
        assert!(!String::from_utf8_lossy(&got).contains("hello"));

        stop.cancel();
        server.await.unwrap().unwrap();
    }
}
