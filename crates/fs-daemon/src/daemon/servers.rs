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
    {
        tracing::warn!(
            "{what}: every call needs a sign-in and none is set up. Set api.auth_token_hash \
             (`fsd generate-token`) or api.os_login = true, or api.auth_mode = \"writes\" to let \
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

#[cfg(feature = "http")]
pub(crate) struct Rest(pub crate::api::rest::AppState);

#[cfg(feature = "http")]
#[derive(Clone, PartialEq)]
pub(crate) struct RestWanted {
    addr: std::net::SocketAddr,
    cors: Vec<String>,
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
        })
    }

    async fn start(
        &self,
        wanted: &RestWanted,
        api: &ApiConfig,
        stop: CancellationToken,
    ) -> Result<JoinHandle<()>, String> {
        use crate::api::rest::{cors_layer, router, ServerStop};
        let addr = wanted.addr;
        let listener = bind(addr).await?;
        tracing::info!("REST listening on {addr}");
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
impl Server for Grpc {
    type Wanted = std::net::SocketAddr;
    const NAME: &'static str = "gRPC";
    const WAIT_FOR_STOP: bool = false;

    fn wanted(api: &ApiConfig) -> Option<std::net::SocketAddr> {
        api.grpc_enabled
            .then(|| std::net::SocketAddr::new(api.grpc_bind, api.grpc_port))
    }

    async fn start(
        &self,
        addr: &std::net::SocketAddr,
        api: &ApiConfig,
        stop: CancellationToken,
    ) -> Result<JoinHandle<()>, String> {
        use crate::api::grpc;
        use tonic::codegen::InterceptedService;
        let addr = *addr;
        let reflection = tonic_reflection::server::Builder::configure()
            .register_encoded_file_descriptor_set(grpc::proto::FILE_DESCRIPTOR_SET)
            .build_v1()
            .map_err(|e| format!("cannot describe the gRPC service: {e}"))?;
        let listener = bind(addr).await?;
        tracing::info!("gRPC listening on {addr}");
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
        let incoming = tonic::transport::server::TcpIncoming::from(listener);
        Ok(tokio::spawn(async move {
            if let Err(e) = tonic::transport::Server::builder()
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
