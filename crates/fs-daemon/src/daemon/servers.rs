//! The API servers, which follow their settings while fsd runs: a config
//! change turns REST (`api.rest_*`), gRPC (`api.grpc_*`) or IPC
//! (`api.ipc_enabled`, `api.ipc_path`) on or off, or moves it, without a
//! restart.

use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::Mutex;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use crate::config::{ApiConfig, Config};
use crate::config_edit::Follower;

/// A stopped server lets go of its port or pipe a moment after it's told
/// to; the next one tries again for that long.
const FREED_WITHIN: Duration = Duration::from_secs(3);

/// One API's server.
pub(crate) trait Server: Send + Sync + 'static {
    /// Where and how it listens; a change restarts it.
    type Wanted: Clone + PartialEq + Send + Sync + 'static;
    const NAME: &'static str;
    /// `None` when it is off.
    fn wanted(api: &ApiConfig) -> Option<Self::Wanted>;
    /// Listens, or says why it can't, and serves until `stop`.
    fn start(
        &self,
        wanted: &Self::Wanted,
        api: &ApiConfig,
        stop: CancellationToken,
    ) -> impl Future<Output = Result<JoinHandle<()>, String>> + Send;
    /// Whether the next server waits for this one to end: an IPC server
    /// removes its socket file as it ends, which would take the next one's.
    /// The others are not waited for, as a change made through one is a
    /// request it is still answering.
    const WAIT_FOR_STOP: bool;
    /// Whether `new` listens where `old` did, so may find it not yet freed.
    fn same_place(_old: &Self::Wanted, _new: &Self::Wanted) -> bool {
        false
    }
}

struct Running<W> {
    wanted: W,
    stop: CancellationToken,
    task: JoinHandle<()>,
}

/// A server and the one running now, if any.
pub(crate) struct Switch<S: Server> {
    server: S,
    shutdown: CancellationToken,
    running: Mutex<Option<Running<S::Wanted>>>,
}

impl<S: Server> Switch<S> {
    pub(crate) fn new(server: S, shutdown: CancellationToken) -> Arc<Self> {
        Arc::new(Self {
            server,
            shutdown,
            running: Mutex::new(None),
        })
    }

    /// For `ConfigEditor::follow`.
    pub(crate) fn follower(self: &Arc<Self>) -> Arc<Follower> {
        let switch = Arc::clone(self);
        Arc::new(move |cfg: &Config| {
            let switch = Arc::clone(&switch);
            let api = cfg.api.clone();
            Box::pin(async move { switch.apply(&api).await })
        })
    }

    /// Starts, stops or moves the server as `api` asks; the problems met.
    pub(crate) async fn apply(&self, api: &ApiConfig) -> Vec<String> {
        let wanted = S::wanted(api);
        let mut running = self.running.lock().await;
        if running.as_ref().map(|r| &r.wanted) == wanted.as_ref() {
            return Vec::new();
        }
        let old = running.take();
        let freeing = match (&old, &wanted) {
            (Some(old), Some(new)) => S::same_place(&old.wanted, new),
            _ => false,
        };
        if let Some(old) = old {
            old.stop.cancel();
            tracing::info!("{} server stopping", S::NAME);
            if S::WAIT_FOR_STOP {
                // Its accept loop ends at once; its connections aren't waited for.
                let _ = old.task.await;
            }
        }
        let Some(wanted) = wanted else {
            tracing::info!("{} server disabled", S::NAME);
            return Vec::new();
        };
        let deadline = tokio::time::Instant::now() + FREED_WITHIN;
        loop {
            let stop = self.shutdown.child_token();
            match self.server.start(&wanted, api, stop.clone()).await {
                Ok(task) => {
                    *running = Some(Running { wanted, stop, task });
                    return Vec::new();
                }
                Err(_) if freeing && tokio::time::Instant::now() < deadline => {
                    tokio::time::sleep(Duration::from_millis(25)).await;
                }
                Err(e) => {
                    tracing::error!("{}: {e}", S::NAME);
                    return vec![format!("{}: {e}", S::NAME)];
                }
            }
        }
    }
}

/// A server reachable from the network that lets any caller search.
#[cfg(any(feature = "http", feature = "grpc"))]
fn warn_if_open(addr: std::net::SocketAddr, api: &ApiConfig, what: &str) {
    if !addr.ip().is_loopback() && api.auth_mode != crate::config::AuthMode::All {
        tracing::warn!("{what}; set api.auth_mode = \"all\"");
    }
}

/// A server that needs a sign-in for everything with no way to sign in set up.
#[cfg(any(feature = "http", feature = "grpc"))]
fn warn_if_shut(api: &ApiConfig, what: &str) {
    if api.auth_mode == crate::config::AuthMode::All
        && api.auth_token_hash.is_none()
        && !api.os_login
        && api.account().is_none()
    {
        tracing::warn!(
            "{what}: every call needs a sign-in and none is set up. Set api.auth_token_hash \
             (`fsd generate-token`), api.os_login = true or api.http_user, or api.auth_mode = \"writes\" to let \
             anyone search and read"
        );
    }
}

/// Binds `addr`, or says why it can't.
#[cfg(any(feature = "http", feature = "grpc"))]
async fn bind(addr: std::net::SocketAddr) -> Result<tokio::net::TcpListener, String> {
    tokio::net::TcpListener::bind(addr)
        .await
        .map_err(|e| format!("cannot listen on {addr}: {e}"))
}

/// A server reachable from the network that sends tokens and passwords in the clear.
#[cfg(any(feature = "http", feature = "grpc"))]
fn warn_if_plain(addr: std::net::SocketAddr, tls: bool, what: &str) {
    if !addr.ip().is_loopback() && !tls {
        tracing::warn!(
            "{what} is reachable from the network without TLS, so its token travels in the \
             clear; set api.tls_cert and api.tls_key"
        );
    }
}

/// The certificate and key `tls` names, read; None without TLS.
#[cfg(any(feature = "http", feature = "grpc"))]
async fn tls_files(
    tls: &Option<(std::path::PathBuf, std::path::PathBuf)>,
) -> Result<Option<crate::api::tls::Pem>, String> {
    match tls {
        Some((cert, key)) => crate::api::tls::read(cert, key).await.map(Some),
        None => Ok(None),
    }
}

#[cfg(feature = "http")]
pub(crate) struct Rest(pub crate::api::rest::AppState);

#[cfg(feature = "http")]
#[derive(Clone, PartialEq)]
pub(crate) struct RestWanted {
    addr: std::net::SocketAddr,
    cors: Vec<String>,
    tls: Option<(std::path::PathBuf, std::path::PathBuf)>,
}

#[cfg(feature = "http")]
impl Server for Rest {
    type Wanted = RestWanted;
    const NAME: &'static str = "REST";
    const WAIT_FOR_STOP: bool = false;

    fn same_place(old: &RestWanted, new: &RestWanted) -> bool {
        old.addr == new.addr
    }

    fn wanted(api: &ApiConfig) -> Option<RestWanted> {
        api.rest_enabled.then(|| RestWanted {
            addr: std::net::SocketAddr::new(api.rest_bind, api.rest_port),
            cors: api.rest_cors_origins.clone(),
            tls: api.tls(),
        })
    }

    async fn start(
        &self,
        wanted: &RestWanted,
        api: &ApiConfig,
        stop: CancellationToken,
    ) -> Result<JoinHandle<()>, String> {
        use crate::api::rest::{ServerStop, cors_layer, router};
        let addr = wanted.addr;
        let tls = match tls_files(&wanted.tls).await? {
            Some(pem) => Some(crate::api::tls::server_config(&pem)?),
            None => None,
        };
        let listener = bind(addr).await?;
        let scheme = if tls.is_some() { "https" } else { "http" };
        tracing::info!("REST listening on {scheme}://{addr}");
        warn_if_plain(addr, tls.is_some(), "REST");
        warn_if_open(
            addr,
            api,
            "REST is reachable from the network and only file changes need a token",
        );
        warn_if_shut(api, "REST answers only /health and its pages");
        let router = router(self.0.clone())
            .layer(axum::Extension(ServerStop(stop.clone())))
            .layer(cors_layer(&wanted.cors));
        // The peer's address tells api.os_login whether a password came from
        // this computer.
        let service = router.into_make_service_with_connect_info::<std::net::SocketAddr>();
        let Some(tls) = tls else {
            return Ok(tokio::spawn(async move {
                if let Err(e) = axum::serve(listener, service)
                    .with_graceful_shutdown(stop.cancelled_owned())
                    .await
                {
                    tracing::error!("REST server error: {e}");
                }
                tracing::debug!("REST server on {addr} stopped");
            }));
        };
        use axum::serve::ListenerExt as _;
        // tap_io gives the peer's address to `into_make_service_with_connect_info`, which takes
        // it from a plain TcpListener only otherwise.
        let listener = crate::api::tls::TlsListener::new(listener, tls, stop.clone())
            .map_err(|e| format!("cannot listen on {addr}: {e}"))?
            .tap_io(|_| {});
        Ok(tokio::spawn(async move {
            if let Err(e) = axum::serve(listener, service)
                .with_graceful_shutdown(stop.cancelled_owned())
                .await
            {
                tracing::error!("REST server error: {e}");
            }
            tracing::debug!("REST server on {addr} stopped");
        }))
    }
}

#[cfg(feature = "grpc")]
pub(crate) struct Grpc(pub crate::api::grpc::FileSearchService);

#[cfg(feature = "grpc")]
#[derive(Clone, PartialEq)]
pub(crate) struct GrpcWanted {
    addr: std::net::SocketAddr,
    tls: Option<(std::path::PathBuf, std::path::PathBuf)>,
}

#[cfg(feature = "grpc")]
impl Server for Grpc {
    type Wanted = GrpcWanted;
    const NAME: &'static str = "gRPC";
    const WAIT_FOR_STOP: bool = false;

    fn same_place(old: &GrpcWanted, new: &GrpcWanted) -> bool {
        old.addr == new.addr
    }

    fn wanted(api: &ApiConfig) -> Option<GrpcWanted> {
        api.grpc_enabled.then(|| GrpcWanted {
            addr: std::net::SocketAddr::new(api.grpc_bind, api.grpc_port),
            tls: api.tls(),
        })
    }

    async fn start(
        &self,
        wanted: &GrpcWanted,
        api: &ApiConfig,
        stop: CancellationToken,
    ) -> Result<JoinHandle<()>, String> {
        use crate::api::grpc;
        use tonic::codegen::InterceptedService;
        let addr = wanted.addr;
        let mut builder = tonic::transport::Server::builder();
        let tls = tls_files(&wanted.tls).await?;
        if let Some(pem) = &tls {
            crate::api::tls::install_provider();
            let identity = tonic::transport::Identity::from_pem(&pem.cert, &pem.key);
            builder = builder
                .tls_config(tonic::transport::ServerTlsConfig::new().identity(identity))
                .map_err(|e| format!("api.tls_cert and api.tls_key: {e}"))?;
        }
        let reflection = tonic_reflection::server::Builder::configure()
            .register_encoded_file_descriptor_set(grpc::proto::FILE_DESCRIPTOR_SET)
            .build_v1()
            .map_err(|e| format!("cannot describe the gRPC service: {e}"))?;
        let listener = bind(addr).await?;
        let with = if tls.is_some() { " with TLS" } else { "" };
        tracing::info!("gRPC listening on {addr}{with}");
        warn_if_plain(addr, tls.is_some(), "gRPC");
        warn_if_open(
            addr,
            api,
            "gRPC is reachable from the network without a token",
        );
        warn_if_shut(api, "gRPC refuses every call");
        let svc = grpc::FileSearchService {
            stop: stop.clone(),
            ..self.0.clone()
        };
        let interceptor = crate::api::auth::grpc_interceptor(std::sync::Arc::clone(&svc.config));
        // Only gRPC makes picture hashes, so only its server keeps their rows up to date.
        tokio::spawn(crate::api::files::hash_store::follow(
            svc.metrics.subscribe(),
            std::sync::Arc::clone(&svc.config),
            stop.clone(),
        ));
        let incoming = tonic::transport::server::TcpIncoming::from(listener);
        Ok(tokio::spawn(async move {
            if let Err(e) = builder
                .add_service(grpc::service(svc, interceptor.clone()))
                .add_service(InterceptedService::new(reflection, interceptor))
                .serve_with_incoming_shutdown(incoming, stop.cancelled_owned())
                .await
            {
                tracing::error!("gRPC server error: {e}");
            }
            tracing::debug!("gRPC server on {addr} stopped");
        }))
    }
}

#[cfg(feature = "ipc")]
pub(crate) struct Ipc(pub crate::api::ipc_server::IpcShared);

#[cfg(feature = "ipc")]
impl Server for Ipc {
    type Wanted = std::path::PathBuf;
    const NAME: &'static str = "IPC";
    const WAIT_FOR_STOP: bool = true;

    fn wanted(api: &ApiConfig) -> Option<std::path::PathBuf> {
        api.ipc_enabled.then(|| api.ipc_path.clone())
    }

    async fn start(
        &self,
        path: &std::path::PathBuf,
        _api: &ApiConfig,
        stop: CancellationToken,
    ) -> Result<JoinHandle<()>, String> {
        let (ready, listening) = tokio::sync::oneshot::channel();
        let task = tokio::spawn(crate::api::ipc_server::run_ipc_server(
            self.0.clone(),
            path.clone(),
            ready,
            stop,
        ));
        match listening.await {
            Ok(Ok(())) => Ok(task),
            Ok(Err(e)) => Err(e),
            Err(_) => Err("the IPC server ended as it started".into()),
        }
    }
}

#[cfg(all(test, feature = "grpc"))]
#[path = "servers_grpc_tests.rs"]
mod grpc_tests;
