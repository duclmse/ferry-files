//! gRPC's `FetchFile`: a file copied here from another fsd's `ReadFile`, so a copy between two
//! servers doesn't pass through the computer that asked for it. The other server's login and
//! certificate come with the call and are kept for it alone.

// tonic's handlers return `Status` itself; boxing it here would only be unboxed again.
#![allow(clippy::result_large_err)]

use std::sync::Arc;
use std::time::Duration;

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{DigitallySignedStruct, SignatureScheme};
use sha2::Digest as _;
use tonic::{Request, Response, Status};

use super::grpc::FileSearchService;
use super::grpc::proto::file_search_client::FileSearchClient;
use super::grpc::proto::{FetchRequest, FileInfo, ReadFileRequest};
use super::grpc_files::write_into;

type Result<T> = std::result::Result<T, Status>;

trait Io: tokio::io::AsyncRead + tokio::io::AsyncWrite + Send + Unpin {}
impl<T: tokio::io::AsyncRead + tokio::io::AsyncWrite + Send + Unpin> Io for T {}

impl FileSearchService {
    pub(super) async fn fetch_file_call(
        &self,
        request: Request<FetchRequest>,
    ) -> Result<Response<FileInfo>> {
        let caller = crate::api::auth::grpc_caller(&request);
        crate::api::auth::grpc_may_change(&self.config.read().await.api, &caller)?;
        let req = request.into_inner();
        let target = self.write_target(&req.path, req.replace).await?;
        let mut client = connect(&req).await?;
        let mut read = Request::new(ReadFileRequest {
            path: req.from_path.clone(),
            offset: 0,
            length: 0,
        });
        if !req.from_authorization.is_empty() {
            let value = req
                .from_authorization
                .parse()
                .map_err(|_| Status::invalid_argument("the other server's login can't be sent"))?;
            read.metadata_mut().insert("authorization", value);
        }
        let mut chunks = client
            .read_file(read)
            .await
            .map_err(|s| from_other(&req.from_server, s))?
            .into_inner();
        let info = write_into(&target, Vec::new(), &mut chunks, Some(req.size))
            .await
            .map_err(|s| from_other(&req.from_server, s))?;
        tracing::info!(
            "copied {} from {} to {}",
            req.from_path,
            req.from_server,
            req.path
        );
        Ok(Response::new(info))
    }
}

/// The other server's refusal, named as its own: "not found" here would mean the file here.
fn from_other(server: &str, s: Status) -> Status {
    Status::new(s.code(), format!("{server}: {}", s.message()))
}

async fn connect(req: &FetchRequest) -> Result<FileSearchClient<tonic::transport::Channel>> {
    let uri: tonic::transport::Uri = req
        .from_server
        .parse()
        .map_err(|_| Status::invalid_argument("the other server's address isn't one"))?;
    let tls = match uri.scheme_str() {
        Some("https") => true,
        Some("http") => false,
        _ => {
            return Err(Status::invalid_argument(
                "the other server's address starts with neither https:// nor http://",
            ));
        }
    };
    let host = uri
        .host()
        .ok_or_else(|| Status::invalid_argument("the other server's address names no computer"))?
        .trim_matches(['[', ']'])
        .to_string();
    let port = uri.port_u16().unwrap_or(if tls { 443 } else { 80 });
    let cfg = if tls {
        Some(pinned(&req.from_certificate)?)
    } else {
        None
    };
    let endpoint = tonic::transport::Endpoint::from_shared(format!("http://{host}:{port}"))
        .map_err(|e| Status::invalid_argument(format!("{}: {e}", req.from_server)))?
        .connect_timeout(Duration::from_secs(10))
        .tcp_nodelay(true);
    let connector = tower::service_fn(move |_: tonic::transport::Uri| {
        let (host, cfg) = (host.clone(), cfg.clone());
        async move {
            let tcp = tokio::net::TcpStream::connect((host.as_str(), port)).await?;
            tcp.set_nodelay(true)?;
            let io: Box<dyn Io> = match cfg {
                None => Box::new(tcp),
                Some(cfg) => {
                    let name = ServerName::try_from(host)
                        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidInput, e))?;
                    Box::new(
                        tokio_rustls::TlsConnector::from(cfg)
                            .connect(name, tcp)
                            .await?,
                    )
                }
            };
            Ok::<_, std::io::Error>(hyper_util::rt::TokioIo::new(io))
        }
    });
    let channel = endpoint
        .connect_with_connector(connector)
        .await
        .map_err(|e| Status::unavailable(format!("can't reach {}: {e:?}", req.from_server)))?;
    Ok(FileSearchClient::new(channel))
}

/// A TLS client that takes the one certificate whose SHA-256 is `fingerprint`: the caller
/// checked that server's certificate, as it may have trusted one no authority signed.
fn pinned(fingerprint: &str) -> Result<Arc<rustls::ClientConfig>> {
    let want = fingerprint.replace(':', "").to_ascii_lowercase();
    if want.len() != 64 {
        return Err(Status::invalid_argument(
            "the other server's certificate fingerprint isn't a SHA-256 one",
        ));
    }
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let verifier = Pinned {
        want,
        algorithms: provider.signature_verification_algorithms,
    };
    let mut cfg = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| Status::internal(e.to_string()))?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(verifier))
        .with_no_client_auth();
    // gRPC is HTTP/2, which a TLS server agrees to through ALPN.
    cfg.alpn_protocols = vec![b"h2".to_vec()];
    Ok(Arc::new(cfg))
}

#[derive(Debug)]
struct Pinned {
    want: String,
    algorithms: rustls::crypto::WebPkiSupportedAlgorithms,
}

impl ServerCertVerifier for Pinned {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> std::result::Result<ServerCertVerified, rustls::Error> {
        let got: String = sha2::Sha256::digest(end_entity.as_ref())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        if got == self.want {
            Ok(ServerCertVerified::assertion())
        } else {
            Err(rustls::Error::General(
                "the other server's certificate isn't the one the copy was asked with".into(),
            ))
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(message, cert, dss, &self.algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(message, cert, dss, &self.algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.algorithms.supported_schemes()
    }
}
