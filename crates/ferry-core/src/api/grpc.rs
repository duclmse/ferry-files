//! gRPC requests: `GRPC grpc://host:port/package.Service/Method` (`grpcs://` for TLS) with a
//! JSON body. The message is made from the `.proto` file the request names
//! (`### @grpc-proto-file`), compiled here with protox, and the answer is read back as JSON with
//! prost-reflect, as hello_api does. Single calls only, not streams.

use super::{Request, Response};
use bytes::{Buf, BufMut, Bytes};
use prost::Message;
use prost_reflect::{DescriptorPool, DynamicMessage};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio_rustls::rustls;

/// Passes the message's bytes through tonic as they are: prost-reflect made them.
struct Raw;
struct RawEncoder;
struct RawDecoder;

impl tonic::codec::Encoder for RawEncoder {
    type Item = Bytes;
    type Error = tonic::Status;
    fn encode(
        &mut self,
        item: Bytes,
        dst: &mut tonic::codec::EncodeBuf<'_>,
    ) -> Result<(), tonic::Status> {
        dst.put_slice(&item);
        Ok(())
    }
}

impl tonic::codec::Decoder for RawDecoder {
    type Item = Bytes;
    type Error = tonic::Status;
    fn decode(
        &mut self,
        src: &mut tonic::codec::DecodeBuf<'_>,
    ) -> Result<Option<Bytes>, tonic::Status> {
        let n = src.remaining();
        Ok(Some(src.copy_to_bytes(n)))
    }
}

impl tonic::codec::Codec for Raw {
    type Encode = Bytes;
    type Decode = Bytes;
    type Encoder = RawEncoder;
    type Decoder = RawDecoder;
    fn encoder(&mut self) -> RawEncoder {
        RawEncoder
    }
    fn decoder(&mut self) -> RawDecoder {
        RawDecoder
    }
}

/// What a gRPC address names: TLS, host, port, service and method.
fn address(url: &str) -> Result<(bool, String, u16, String, String), String> {
    let (tls, rest) = match url.split_once("://") {
        Some(("grpc" | "http", r)) => (false, r),
        Some(("grpcs" | "https", r)) => (true, r),
        Some((s, _)) => {
            return Err(format!(
                "A gRPC address starts with grpc:// (or grpcs:// for TLS), not {s}://."
            ));
        }
        None => (false, url),
    };
    let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
    let (service, method) = path
        .trim_matches('/')
        .rsplit_once('/')
        .filter(|(s, m)| !s.is_empty() && !m.is_empty())
        .ok_or_else(|| {
            format!("{url} doesn't name its call: write grpc://host:port/package.Service/Method.")
        })?;
    let (name, port) = match host.rsplit_once(':') {
        Some((h, p)) if !h.ends_with(']') || h.starts_with('[') => match p.parse::<u16>() {
            Ok(p) => (h, p),
            Err(_) => return Err(format!("{host} has no port number Ferry can read.")),
        },
        _ => (host, if tls { 443 } else { 80 }),
    };
    let name = name.trim_start_matches('[').trim_end_matches(']');
    Ok((tls, name.into(), port, service.into(), method.into()))
}

/// The answer's status, as the HTTP one a gRPC gateway gives for it, so it reads the same.
fn http_status(code: tonic::Code) -> u16 {
    use tonic::Code::*;
    match code {
        Ok => 200,
        Cancelled => 499,
        InvalidArgument | FailedPrecondition | OutOfRange => 400,
        DeadlineExceeded => 504,
        NotFound => 404,
        AlreadyExists | Aborted => 409,
        PermissionDenied => 403,
        ResourceExhausted => 429,
        Unimplemented => 501,
        Unavailable => 503,
        Unauthenticated => 401,
        Unknown | Internal | DataLoss => 500,
    }
}

fn headers_of(m: &tonic::metadata::MetadataMap) -> Vec<(String, String)> {
    m.clone()
        .into_headers()
        .iter()
        .map(|(k, v)| (k.to_string(), String::from_utf8_lossy(v.as_bytes()).into()))
        .collect()
}

/// Sends gRPC request `r` (filled in), blocking until it's answered.
pub fn send(r: &Request, timeout: Duration) -> Result<Response, String> {
    let proto = r.proto.as_deref().ok_or(
        "A gRPC request needs its .proto file: write ### @grpc-proto-file name.proto above it.",
    )?;
    if Path::new(proto).is_relative() {
        return Err(format!(
            "{proto} is read beside the request file, which works only for the computer's files."
        ));
    }
    let (tls, host, port, service, method) = address(&r.url)?;
    let dir = Path::new(proto).parent().unwrap_or(Path::new("/"));
    let files = protox::compile([proto], [dir]).map_err(|e| format!("{proto}: {e}"))?;
    let pool =
        DescriptorPool::from_file_descriptor_set(files).map_err(|e| format!("{proto}: {e}"))?;
    let svc = pool
        .get_service_by_name(&service)
        .ok_or_else(|| format!("{proto} has no service {service}: name it with its package."))?;
    let call = svc
        .methods()
        .find(|m| m.name() == method)
        .ok_or_else(|| format!("{service} has no call {method} in {proto}."))?;
    if call.is_client_streaming() || call.is_server_streaming() {
        return Err(format!(
            "{service}/{method} streams, and Ferry sends single calls only."
        ));
    }
    let body = r.body.as_deref().map(str::trim).filter(|b| !b.is_empty());
    let mut json = serde_json::Deserializer::from_str(body.unwrap_or("{}"));
    let message = DynamicMessage::deserialize(call.input(), &mut json)
        .map_err(|e| format!("The body isn't a {}: {e}", call.input().full_name()))?;
    let mut metadata = tonic::metadata::MetadataMap::new();
    for (k, v) in &r.headers {
        let key = tonic::metadata::MetadataKey::from_bytes(k.to_ascii_lowercase().as_bytes())
            .map_err(|_| format!("{k} can't be a gRPC metadata name."))?;
        let value = v
            .parse()
            .map_err(|_| format!("{k}'s value has characters gRPC metadata can't take."))?;
        metadata.insert(key, value);
    }
    let tls = if tls {
        let roots = rustls::RootCertStore {
            roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
        };
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let mut cfg = rustls::ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .map_err(|e| e.to_string())?
            .with_root_certificates(roots)
            .with_no_client_auth();
        // gRPC is HTTP/2, which a TLS server agrees to through ALPN.
        cfg.alpn_protocols = vec![b"h2".to_vec()];
        Some(Arc::new(cfg))
    } else {
        None
    };
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    let at = format!("{host}:{port}");
    let path: tonic::codegen::http::uri::PathAndQuery = format!("/{service}/{method}")
        .parse()
        .map_err(|e| format!("/{service}/{method} can't be a gRPC path: {e}"))?;
    let output = call.output();
    rt.block_on(async move {
        // The address only names the server to tonic: the connector makes the connection.
        let endpoint = tonic::transport::Endpoint::from_shared(format!("http://{at}"))
            .map_err(|e| format!("{at} isn't an address: {e}"))?
            .connect_timeout(Duration::from_secs(10))
            .timeout(timeout);
        let name = host.clone();
        let connector = tower::service_fn(move |_: tonic::transport::Uri| {
            let (host, tls) = (name.clone(), tls.clone());
            async move {
                let tcp = tokio::net::TcpStream::connect((host.as_str(), port)).await?;
                let io: Box<dyn Io> = match tls {
                    None => Box::new(tcp),
                    Some(cfg) => {
                        let name = rustls::pki_types::ServerName::try_from(host).map_err(|e| {
                            std::io::Error::new(std::io::ErrorKind::InvalidInput, e)
                        })?;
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
            .map_err(|e| format!("Can't reach {at}: {}", deepest(&e)))?;
        let mut client = tonic::client::Grpc::new(channel);
        client
            .ready()
            .await
            .map_err(|e| format!("{at} isn't ready for calls: {e}"))?;
        let mut req = tonic::Request::new(Bytes::from(message.encode_to_vec()));
        *req.metadata_mut() = metadata;
        let start = Instant::now();
        let got = client.unary(req, path, Raw).await;
        let took = start.elapsed();
        let (status, reason, headers, body) = match got {
            Ok(resp) => {
                let headers = headers_of(resp.metadata());
                let reply = DynamicMessage::decode(output.clone(), resp.into_inner())
                    .map_err(|e| format!("The answer isn't a {}: {e}", output.full_name()))?;
                let body = serde_json::to_string(&reply).map_err(|e| e.to_string())?;
                (200, "OK".to_string(), headers, body)
            }
            Err(s) => {
                let body = serde_json::json!({"code": s.code() as i32, "message": s.message()});
                (
                    http_status(s.code()),
                    format!("gRPC {:?}", s.code()),
                    headers_of(s.metadata()),
                    body.to_string(),
                )
            }
        };
        Ok(Response {
            status,
            reason,
            headers,
            size: body.len(),
            body,
            cut: false,
            took,
        })
    })
}

/// A connection's error at its root: tonic's own says only "transport error".
fn deepest(e: &(dyn std::error::Error + 'static)) -> String {
    let mut at = e;
    while let Some(next) = at.source() {
        at = next;
    }
    at.to_string()
}

trait Io: tokio::io::AsyncRead + tokio::io::AsyncWrite + Send + Unpin {}
impl<T: tokio::io::AsyncRead + tokio::io::AsyncWrite + Send + Unpin> Io for T {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_grpc_addresses() {
        let a = |u: &str| address(u);
        assert_eq!(
            a("grpc://h:5051/pkg.Svc/Call").unwrap(),
            (false, "h".into(), 5051, "pkg.Svc".into(), "Call".into())
        );
        assert!(a("grpcs://h/a.B/C").unwrap().0);
        assert_eq!(a("grpcs://h/a.B/C").unwrap().2, 443);
        assert_eq!(a("grpc://[::1]:9/a.B/C").unwrap().1, "::1");
        assert!(
            a("grpc://h:1/Call")
                .unwrap_err()
                .contains("doesn't name its call")
        );
        assert!(a("ftp://h/a/b").unwrap_err().starts_with("A gRPC address"));
        assert_eq!(http_status(tonic::Code::NotFound), 404);
    }
}

/// A request of a `.http` file sent to a gRPC server of the test's own (HTTP/2 with h2): its
/// metadata goes, its JSON is a message and its answer JSON again, and an error status reads as
/// HTTP's.
#[cfg(test)]
mod sent {
    use super::super::{Format, read, run};
    use bytes::{BufMut, BytesMut};
    use std::collections::HashMap;

    /// Answers `n` connections: SayHello with the message it got (HelloReply is written as
    /// HelloRequest is), Fail with NOT_FOUND. The metadata x-token comes back as a header.
    fn server(n: usize) -> (u16, std::thread::JoinHandle<Vec<String>>) {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        l.set_nonblocking(true).unwrap();
        let t = std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            rt.block_on(async move {
                let l = tokio::net::TcpListener::from_std(l).unwrap();
                let mut paths = vec![];
                for _ in 0..n {
                    let (sock, _) = l.accept().await.unwrap();
                    let mut conn = h2::server::handshake(sock).await.unwrap();
                    let Some(got) = conn.accept().await else {
                        continue;
                    };
                    let (req, mut respond) = got.unwrap();
                    let path = req.uri().path().to_string();
                    paths.push(path.clone());
                    // h2 reads the body only while the connection is polled: answer beside it.
                    tokio::spawn(async move {
                        let token = req.headers().get("x-token").cloned();
                        let mut body = req.into_body();
                        let mut bytes = BytesMut::new();
                        while let Some(d) = body.data().await {
                            let d = d.unwrap();
                            let _ = body.flow_control().release_capacity(d.len());
                            bytes.put(d);
                        }
                        let mut head = http::Response::builder()
                            .status(200)
                            .header("content-type", "application/grpc");
                        if let Some(t) = token {
                            head = head.header("x-token", t);
                        }
                        let mut trailers = http::HeaderMap::new();
                        let mut send = respond
                            .send_response(head.body(()).unwrap(), false)
                            .unwrap();
                        if path.ends_with("/Fail") {
                            trailers.insert("grpc-status", "5".parse().unwrap());
                            trailers.insert("grpc-message", "nobody".parse().unwrap());
                        } else {
                            // The same frame back: its 5-byte head and the message.
                            send.send_data(bytes.freeze(), false).unwrap();
                            trailers.insert("grpc-status", "0".parse().unwrap());
                        }
                        send.send_trailers(trailers).unwrap();
                    });
                    // Until the client is done with the connection.
                    while conn.accept().await.is_some() {}
                }
                paths
            })
        });
        (port, t)
    }

    #[test]
    fn sends_grpc_requests() {
        let dir = std::env::temp_dir().join(format!("ferry-api-grpc-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("greet.proto"),
            "syntax = \"proto3\";\npackage t;\nservice Greeter {\n  rpc SayHello (HelloRequest) returns (HelloReply);\n  rpc Fail (HelloRequest) returns (HelloReply);\n  rpc Many (HelloRequest) returns (stream HelloReply);\n}\nmessage HelloRequest { string name = 1; int32 times = 2; }\nmessage HelloReply { string message = 1; int32 times = 2; }\n",
        )
        .unwrap();
        let (port, srv) = server(2);
        let text = format!(
            "@at = grpc://127.0.0.1:{port}\n\n### Hello\n### @grpc-proto-file greet.proto\n### @grpc-metadata-x-token abc\nGRPC {{{{at}}}}/t.Greeter/SayHello\n\n{{\"name\": \"ann\", \"times\": 3}}\n\n### Fail\n### @grpc-proto-file greet.proto\n### @grpc-service t.Greeter\nGRPC {{{{at}}}}/other.Thing/Fail\n\n{{}}\n\n### Many\n### @grpc-proto-file greet.proto\nGRPC {{{{at}}}}/t.Greeter/Many\n\n### Wrong\n### @grpc-proto-file greet.proto\nGRPC {{{{at}}}}/t.Greeter/SayHello\n\n{{\"nope\": 1}}\n\n### None\nGRPC {{{{at}}}}/t.Greeter/SayHello\n"
        );
        let r = read(Format::Http, &text, Some(&dir)).unwrap();
        let mut vars = crate::api::Vars::new(r.vars.clone(), HashMap::new(), None);
        let hello = run(&r.list[0], &mut vars);
        let fail = run(&r.list[1], &mut vars);
        // Checked before the server is waited for: a request that failed never connected.
        let (hello, fail) = (hello.got.unwrap(), fail.got.unwrap());
        assert_eq!((hello.status, hello.reason.as_str()), (200, "OK"));
        let body: serde_json::Value = serde_json::from_str(&hello.body).unwrap();
        assert_eq!(body, serde_json::json!({"message": "ann", "times": 3}));
        assert!(
            hello
                .headers
                .iter()
                .any(|(k, v)| k == "x-token" && v == "abc")
        );
        assert_eq!((fail.status, fail.reason.as_str()), (404, "gRPC NotFound"));
        assert!(fail.body.contains("nobody"), "{}", fail.body);
        let paths = srv.join().unwrap();
        assert_eq!(paths, ["/t.Greeter/SayHello", "/t.Greeter/Fail"]);
        let mut err = |n: usize| run(&r.list[n], &mut vars).got.unwrap_err();
        let (many, wrong, none) = (err(2), err(3), err(4));
        assert!(many.contains("streams"), "{many}");
        assert!(
            wrong.starts_with("The body isn't a t.HelloRequest"),
            "{wrong}"
        );
        assert!(none.contains("@grpc-proto-file"), "{none}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
