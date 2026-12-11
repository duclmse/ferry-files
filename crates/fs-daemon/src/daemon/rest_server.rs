//! The REST server, which follows `api.rest_enabled`, `rest_bind`, `rest_port`
//! and `rest_cors_origins`: a change turns it on or off, or moves it, without
//! restarting fsd.

use std::io::ErrorKind;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use tokio::net::TcpListener;
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;

use crate::api::rest::{AppState, ServerStop};
use crate::config::{AuthMode, Config};
use crate::config_edit::Follower;

/// A stopped server lets go of its port once its accept loop sees the stop,
/// a moment after; the new one waits that long for the same address.
const PORT_FREED_WITHIN: Duration = Duration::from_secs(3);

#[derive(Clone, PartialEq, Eq)]
struct Wanted {
    addr: SocketAddr,
    cors: Vec<String>,
}

impl Wanted {
    fn of(cfg: &Config) -> Option<Self> {
        let api = &cfg.api;
        api.rest_enabled.then(|| Self {
            addr: SocketAddr::new(api.rest_bind, api.rest_port),
            cors: api.rest_cors_origins.clone(),
        })
    }
}

struct Running {
    wanted: Wanted,
    stop: CancellationToken,
}

pub(crate) struct RestServer {
    state: AppState,
    shutdown: CancellationToken,
    running: Mutex<Option<Running>>,
}

impl RestServer {
    pub(crate) fn new(state: AppState, shutdown: CancellationToken) -> Arc<Self> {
        Arc::new(Self {
            state,
            shutdown,
            running: Mutex::new(None),
        })
    }

    /// For `ConfigEditor::follow`.
    pub(crate) fn follower(self: &Arc<Self>) -> Arc<Follower> {
        let server = Arc::clone(self);
        Arc::new(move |cfg: &Config| {
            let server = Arc::clone(&server);
            let wanted = Wanted::of(cfg);
            let auth_mode = cfg.api.auth_mode;
            Box::pin(async move { server.apply(wanted, auth_mode).await })
        })
    }

    /// Starts, stops or moves the server as `cfg` asks; the problems met.
    pub(crate) async fn start(&self, cfg: &Config) -> Vec<String> {
        self.apply(Wanted::of(cfg), cfg.api.auth_mode).await
    }

    async fn apply(&self, wanted: Option<Wanted>, auth_mode: AuthMode) -> Vec<String> {
        let mut running = self.running.lock().await;
        if running.as_ref().map(|r| &r.wanted) == wanted.as_ref() {
            return Vec::new();
        }
        // Not awaited: a change made over REST is a request this server is
        // still answering, and its graceful shutdown waits for that answer.
        let freeing = running.take().map(|old| {
            old.stop.cancel();
            tracing::info!("REST server on {} stopping", old.wanted.addr);
            old.wanted.addr
        });
        let Some(wanted) = wanted else {
            tracing::info!("REST server disabled");
            return Vec::new();
        };
        let addr = wanted.addr;
        let listener = match bind(addr, freeing == Some(addr)).await {
            Ok(l) => l,
            Err(e) => {
                tracing::error!("REST bind error on {addr}: {e}");
                return vec![format!("REST cannot listen on {addr}: {e}")];
            }
        };
        tracing::info!("REST listening on {addr}");
        if !addr.ip().is_loopback() && auth_mode != AuthMode::All {
            tracing::warn!(
                "REST is reachable from the network and only file changes need a token; \
                 set api.auth_mode = \"all\""
            );
        }
        let stop = self.shutdown.child_token();
        let router = crate::api::rest::router(self.state.clone())
            .layer(axum::Extension(ServerStop(stop.clone())))
            .layer(crate::api::rest::cors_layer(&wanted.cors));
        // The peer's address tells api.os_login whether a password came from
        // this computer.
        let service = router.into_make_service_with_connect_info::<SocketAddr>();
        let stopped = stop.clone();
        tokio::spawn(async move {
            if let Err(e) = axum::serve(listener, service)
                .with_graceful_shutdown(async move { stopped.cancelled().await })
                .await
            {
                tracing::error!("REST server error: {e}");
            }
            tracing::debug!("REST server on {addr} stopped");
        });
        *running = Some(Running { wanted, stop });
        Vec::new()
    }
}

async fn bind(addr: SocketAddr, just_stopped: bool) -> std::io::Result<TcpListener> {
    let deadline = tokio::time::Instant::now() + PORT_FREED_WITHIN;
    loop {
        match TcpListener::bind(addr).await {
            Err(e)
                if just_stopped
                    && e.kind() == ErrorKind::AddrInUse
                    && tokio::time::Instant::now() < deadline =>
            {
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
            r => return r,
        }
    }
}
