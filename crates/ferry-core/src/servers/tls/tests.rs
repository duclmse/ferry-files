use super::*;
use crate::servers::conns::{Auth, Conn, ConnKind, connect};
use crate::servers::secrets;
use base64::{Engine, engine::general_purpose::STANDARD};
use std::io::{Read, Write};

/// The tests' own file of fingerprints, one for each, as each has a thread.
pub(super) fn pins() -> std::path::PathBuf {
    thread_local!(static DIR: tempfile::TempDir = tempfile::tempdir().unwrap());
    DIR.with(|d| d.path().join("ftp_certs.json"))
}

/// Certificates for 127.0.0.1 that signed themselves, with their keys: made with openssl for
/// these tests, and used nowhere else.
const CERTS: [(&str, &str); 2] = [
    (
        "MIIBcjCCARegAwIBAgIUStw84C76H2vQeGnV1RyvOCAMW1swCgYIKoZIzj0EAwIwFTETMBEGA1UEAwwKZmVycnktdGVzdDAgFw0yNjEyMTcwNDA5MDFaGA8yMTI2MTEyMzA0MDkwMVowFTETMBEGA1UEAwwKZmVycnktdGVzdDBZMBMGByqGSM49AgEGCCqGSM49AwEHA0IABEkeqZ+YGc0xQw9y76v83YyHrcZiearnoU1hxmZnN8Oe+z/1hib0l2mIE3+55btk2gxWeb7WmXE02OLrOWMyr2mjQzBBMB0GA1UdDgQWBBSxyYz4JzyybYMwtun5L4TnJrVx9DAPBgNVHRMBAf8EBTADAQH/MA8GA1UdEQQIMAaHBH8AAAEwCgYIKoZIzj0EAwIDSQAwRgIhAP2Vb1PEc5nLGo5b2aKhRvuxf0m1RlD1LkHPd7SuiaYPAiEA4zTl4RNw/HISc/tZJapZhZwUSpQs4ab5+nCQjNxjf0I=",
        "MIGHAgEAMBMGByqGSM49AgEGCCqGSM49AwEHBG0wawIBAQQgW0D5XRfqiAZatx2HPGKEfEQkwTgYhJoHOsqTx+D096uhRANCAARJHqmfmBnNMUMPcu+r/N2Mh63GYnmq56FNYcZmZzfDnvs/9YYm9JdpiBN/ueW7ZNoMVnm+1plxNNji6zljMq9p",
    ),
    (
        "MIIBcjCCARegAwIBAgIUI9tV1jX5EPcAYXxUN+rNc/daIeQwCgYIKoZIzj0EAwIwFTETMBEGA1UEAwwKZmVycnktdGVzdDAgFw0yNjEyMTcwNDA5MDFaGA8yMTI2MTEyMzA0MDkwMVowFTETMBEGA1UEAwwKZmVycnktdGVzdDBZMBMGByqGSM49AgEGCCqGSM49AwEHA0IABBVV4TfT5QmvXSiu0td0Q707mHENduKDYcQcoHuKhkTvIQOEy+l8inxbnnWEzsJroBxqGpy47SnQpB7pMH9I/3CjQzBBMB0GA1UdDgQWBBRyiEuunZva7SLXT5YzYk0WfMXQfDAPBgNVHRMBAf8EBTADAQH/MA8GA1UdEQQIMAaHBH8AAAEwCgYIKoZIzj0EAwIDSQAwRgIhAKKeDvO8oSCsde0zTNfGSCDTUJrw2umYi3ElB5TxvKOkAiEAy00/rEDLVock8M4ib/vmg0kCnTmp8RN29SpVbuhWChc=",
        "MIGHAgEAMBMGByqGSM49AgEGCCqGSM49AwEHBG0wawIBAQQgo7hEPRGcR7fW3VsRRkZDgmq9uJFTVxq5J5lRTV9y7k6hRANCAAQVVeE30+UJr10ortLXdEO9O5hxDXbig2HEHKB7ioZE7yEDhMvpfIp8W551hM7Ca6AcahqcuO0p0KQe6TB/SP9w",
    ),
];

/// An https server on this computer showing `cert` on `listener`, which answers 404 to everything.
fn serve(cert: (&str, &str), listener: std::net::TcpListener) {
    let der = |s: &str| STANDARD.decode(s).unwrap();
    let config = rustls::ServerConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_no_client_auth()
    .with_single_cert(
        vec![CertificateDer::from(der(cert.0))],
        rustls::pki_types::PrivatePkcs8KeyDer::from(der(cert.1)).into(),
    )
    .unwrap();
    let config = Arc::new(config);
    std::thread::spawn(move || {
        for sock in listener.incoming().flatten() {
            let conn = rustls::ServerConnection::new(config.clone()).unwrap();
            let mut s = rustls::StreamOwned::new(conn, sock);
            if s.read(&mut [0; 8192]).is_ok_and(|n| n > 0) {
                let _ = s.write_all(
                    b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                );
                s.conn.send_close_notify();
                let _ = s.flush();
            }
        }
    });
}

fn local() -> (std::net::TcpListener, String) {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let at = format!("127.0.0.1:{}", l.local_addr().unwrap().port());
    (l, at)
}

fn agent(base: &str) -> ureq::Agent {
    trusting(crate::servers::web::config().build(), base)
}

#[test]
fn an_agent_trusts_its_own_servers_certificate_and_then_only_that_one() {
    let (l, at) = local();
    serve(CERTS[0], l);
    let url = format!("https://{at}");
    // Another server than the agent's isn't trusted, as where a redirect could lead.
    let e = agent("https://nas").get(&url).call().unwrap_err();
    assert!(refused(&e).unwrap().contains("isn't trusted"), "{e}");
    assert!(!pins().exists());
    // Its own is, from the first time, and kept.
    let mine = agent(&url);
    assert_eq!(mine.get(&url).call().unwrap().status(), 404);
    let first = fingerprint(&STANDARD.decode(CERTS[0].0).unwrap());
    assert_eq!(pin_get(&pins(), &at), Some(first));
    assert_eq!(agent(&url).get(&url).call().unwrap().status(), 404);
    // Another certificate at that address isn't taken for it.
    let (l, at) = local();
    serve(CERTS[1], l);
    pin_set(&pins(), &at, "AA:BB").unwrap();
    let url = format!("https://{at}");
    let e = agent(&url).get(&url).call().unwrap_err();
    assert!(refused(&e).unwrap().contains("changed"), "{e}");
}

/// The three kinds at web addresses reach such a server only when told to trust it.
#[test]
fn connections_trust_a_certificate_when_told_to() {
    let st = crate::state::AppState::default();
    for kind in [ConnKind::WebDav, ConnKind::S3, ConnKind::Fsd] {
        let (l, at) = local();
        serve(CERTS[0], l);
        let mut c = Conn::new(kind);
        c.set_web_address(&format!("https://{at}")).unwrap();
        if kind == ConnKind::S3 {
            (c.share, c.user) = ("bucket".into(), "AK".into());
            (c.auth, c.saved) = (Auth::Password, true);
            secrets::set(&c.id, "SK", secrets::Place::Ferry).unwrap();
        }
        let e = connect(&st, &c).err().unwrap();
        assert!(
            e.contains("secure connection") && e.contains("Trust this server's certificate"),
            "{kind:?}: {e}"
        );
        assert_eq!(pin_get(&pins(), &at), None);
        c.trust = true;
        let e = connect(&st, &c).err().unwrap();
        assert!(!e.contains("secure connection"), "{kind:?}: {e}");
        assert!(pin_get(&pins(), &at).is_some(), "{kind:?}: {e}");
    }
}
