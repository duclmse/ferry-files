//! A shell in the web page: `POST /terminal` gives whoever may change files a ticket, and
//! `GET /terminal/ws?ticket=` is a WebSocket to a shell in a pseudo-terminal (ConPTY on Windows).
//!
//! It runs programs as the account fsd runs as, which for a service can be root or SYSTEM, so it
//! is off unless `api.terminal` is set in the config file itself: `config_edit.rs` refuses to
//! change it through the APIs, as it does `extensions_dir`.
//!
//! A browser can put no header on a WebSocket, and opens one to any host for any page. So the
//! socket isn't taken on the session's cookie, which a page on another port of this host could
//! use, but on a ticket: good once, soon after, and given only to a request that passed
//! `require_token`.
//!
//! What the shell prints comes as binary messages, what is typed goes as binary messages. Text
//! messages are JSON: `{"rows": n, "cols": n}` to fsd when the window's size changes, and
//! `{"exit": code}` from it once the shell has ended.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

use axum::body::Bytes;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::middleware::from_fn_with_state;
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Extension, Json, Router};
use portable_pty::{ChildKiller, CommandBuilder, MasterPty, PtySize};
use serde::{Deserialize, Serialize};
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;

use crate::api::auth::Caller;
use crate::api::fs::drive_root;
use crate::api::rest::{AppState, ErrorResponse, ServerStop};

/// How long a ticket waits for its socket.
const TICKET: Duration = Duration::from_secs(30);
/// Shells open at once, over all callers.
const MOST: usize = 16;
/// How often the browser is asked whether it's still there, and the sign-in checked.
const CHECK: Duration = Duration::from_secs(10);
/// A browser that has said nothing for this long, not even to a ping, is gone.
const GONE: Duration = Duration::from_secs(45);
const MAX_MESSAGE: usize = 1 << 20;

struct Ticket {
    caller: Caller,
    /// The token's digest when it was given: a new token ends the shell.
    token_hash: Option<String>,
    dir: Option<PathBuf>,
    size: Size,
    given: Instant,
}

static TICKETS: LazyLock<Mutex<HashMap<String, Ticket>>> = LazyLock::new(Default::default);
static OPEN: AtomicUsize = AtomicUsize::new(0);

#[derive(Debug, Clone, Copy, Deserialize)]
struct Size {
    rows: u16,
    cols: u16,
}

impl From<Size> for PtySize {
    fn from(s: Size) -> Self {
        PtySize {
            rows: s.rows.clamp(2, 500),
            cols: s.cols.clamp(10, 1000),
            pixel_width: 0,
            pixel_height: 0,
        }
    }
}

#[derive(Deserialize)]
struct Wanted {
    /// The folder to start in; the home folder when it isn't given or isn't there.
    #[serde(default)]
    dir: Option<String>,
    #[serde(flatten)]
    size: Size,
}

#[derive(Serialize)]
struct Given {
    ticket: String,
}

#[derive(Deserialize)]
pub(crate) struct Presented {
    #[serde(default)]
    ticket: String,
}

fn refuse(status: StatusCode, why: &str) -> Response {
    let error = why.to_owned();
    (status, Json(ErrorResponse { error })).into_response()
}

/// `POST /terminal`. The socket's own route (`socket`) goes outside the sign-in layer, as its
/// ticket stands for this request's.
pub fn router(state: AppState) -> Router<AppState> {
    Router::new()
        .route("/terminal", post(give_ticket))
        .route_layer(from_fn_with_state(state, crate::api::auth::require_token))
}

async fn give_ticket(
    State(state): State<AppState>,
    caller: Option<Extension<Caller>>,
    Json(wanted): Json<Wanted>,
) -> Response {
    let (on, token_hash) = {
        let config = state.config.read().await;
        let hash = match caller.as_deref() {
            Some(Caller::Account(_)) => config.api.http_password_hash.clone(),
            _ => config.api.auth_token_hash.clone(),
        };
        (config.api.terminal, hash)
    };
    if !on {
        return refuse(
            StatusCode::FORBIDDEN,
            "the terminal is off: to turn it on, set terminal = true under [api] in fsd's config \
             file, then restart fsd",
        );
    }
    let ticket = format!(
        "{}{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    );
    let mut tickets = TICKETS.lock().unwrap_or_else(|e| e.into_inner());
    tickets.retain(|_, t| t.given.elapsed() < TICKET);
    if tickets.len() >= MOST {
        return refuse(
            StatusCode::TOO_MANY_REQUESTS,
            "too many terminals are being opened; try again in a moment",
        );
    }
    tickets.insert(
        ticket.clone(),
        Ticket {
            // A router mounted without `identify_caller` takes the token alone.
            caller: caller.map_or(Caller::Token, |Extension(c)| c),
            token_hash,
            dir: wanted.dir.map(|d| drive_root(&d).into_owned().into()),
            size: wanted.size,
            given: Instant::now(),
        },
    );
    Json(Given { ticket }).into_response()
}

/// One of the `MOST` shells, until it's dropped.
struct Place;

impl Place {
    fn take() -> Option<Self> {
        // Dropping it when there are too many gives the count back.
        let place = Place;
        (OPEN.fetch_add(1, Ordering::SeqCst) < MOST).then_some(place)
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        OPEN.fetch_sub(1, Ordering::SeqCst);
    }
}

/// `GET /terminal/ws?ticket=`.
pub(crate) async fn socket(
    State(state): State<AppState>,
    stop: Option<Extension<ServerStop>>,
    Query(presented): Query<Presented>,
    upgrade: WebSocketUpgrade,
) -> Response {
    let ticket = TICKETS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(&presented.ticket)
        .filter(|t| t.given.elapsed() < TICKET);
    let Some(ticket) = ticket else {
        return refuse(
            StatusCode::FORBIDDEN,
            "this terminal's ticket was used or ran out",
        );
    };
    let Some(place) = Place::take() else {
        return refuse(
            StatusCode::TOO_MANY_REQUESTS,
            "too many terminals are open: close one first",
        );
    };
    let stop = stop.map(|Extension(s)| s.0).unwrap_or_default();
    upgrade
        .max_message_size(MAX_MESSAGE)
        .on_upgrade(move |socket| async move {
            serve(socket, ticket, state, stop).await;
            drop(place);
        })
}

struct Shell {
    master: Box<dyn MasterPty + Send>,
    killer: Box<dyn ChildKiller + Send + Sync>,
    typed: mpsc::UnboundedSender<Bytes>,
    printed: mpsc::Receiver<Bytes>,
    ended: oneshot::Receiver<Option<u32>>,
}

/// The shell of the account fsd runs as: PowerShell on Windows, elsewhere its login shell.
fn command(dir: &Path) -> CommandBuilder {
    let mut c = if cfg!(windows) {
        // By its whole path: fsd may be a service, and the PATH's first match could be anyone's.
        let windows = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
        let exe = PathBuf::from(windows).join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
        let mut c = CommandBuilder::new(exe);
        c.arg("-NoLogo");
        c
    } else {
        let shell = std::env::var("SHELL").ok().filter(|s| !s.is_empty());
        let mut c = CommandBuilder::new(shell.unwrap_or_else(|| "/bin/sh".into()));
        c.arg("-l");
        c
    };
    c.cwd(dir);
    c.env("TERM", "xterm-256color");
    c.env("COLORTERM", "truecolor");
    c
}

fn start_dir(wanted: Option<PathBuf>) -> PathBuf {
    let home = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    wanted
        .filter(|d| d.is_absolute() && d.is_dir())
        .or_else(|| {
            std::env::var_os(home)
                .map(PathBuf::from)
                .filter(|d| d.is_dir())
        })
        .unwrap_or_else(std::env::temp_dir)
}

/// Windows programs inherit "ignore Ctrl+C", which a fsd started in the background of another
/// shell can have: then Ctrl+C would stop nothing in this terminal either.
#[cfg(windows)]
fn heed_ctrl_c() {
    // SAFETY: with no handler given it only clears this process's flag.
    if let Err(e) = unsafe { windows::Win32::System::Console::SetConsoleCtrlHandler(None, false) } {
        tracing::debug!("terminal: Ctrl+C may not work in it: {e}");
    }
}

/// Starts the shell and the threads that read, write and wait for it. Blocking.
fn start(dir: &Path, size: Size) -> anyhow::Result<Shell> {
    #[cfg(windows)]
    heed_ctrl_c();
    let pair = portable_pty::native_pty_system().openpty(size.into())?;
    let mut child = pair.slave.spawn_command(command(dir))?;
    // The shell has its own copy now; holding this one would keep the terminal open after it.
    drop(pair.slave);
    let mut reader = pair.master.try_clone_reader()?;
    let mut writer = pair.master.take_writer()?;
    let killer = child.clone_killer();
    let (typed, mut to_type) = mpsc::unbounded_channel::<Bytes>();
    // Bounded: a shell that prints faster than the browser takes it waits.
    let (print, printed) = mpsc::channel::<Bytes>(32);
    let (end, ended) = oneshot::channel();
    std::thread::spawn(move || {
        let mut buf = vec![0u8; 16 * 1024];
        let mut heard = true;
        while let Ok(n) = reader.read(&mut buf) {
            if n == 0 {
                break;
            }
            // Read on with nobody listening: Windows closes a pseudo-console only once what it
            // printed has been read.
            heard = heard
                && print
                    .blocking_send(Bytes::copy_from_slice(&buf[..n]))
                    .is_ok();
        }
    });
    std::thread::spawn(move || {
        while let Some(data) = to_type.blocking_recv() {
            if writer
                .write_all(&data)
                .and_then(|()| writer.flush())
                .is_err()
            {
                break;
            }
        }
    });
    std::thread::spawn(move || {
        let _ = end.send(child.wait().ok().map(|s| s.exit_code()));
    });
    Ok(Shell {
        master: pair.master,
        killer,
        typed,
        printed,
        ended,
    })
}

/// Whether the sign-in the shell was opened on is still good.
async fn still_signed_in(state: &AppState, caller: &Caller, token_hash: &Option<String>) -> bool {
    let api = &state.config.read().await.api;
    match caller {
        Caller::Token => api.auth_token_hash == *token_hash,
        Caller::Account(_) => api.account().map(|a| a.1) == token_hash.as_deref(),
        Caller::User(_) => api.os_login,
        Caller::Anonymous => false,
    }
}

/// Sends `message`; false when the browser is gone or takes nothing more.
async fn send(socket: &mut WebSocket, message: Message) -> bool {
    matches!(
        tokio::time::timeout(GONE, socket.send(message)).await,
        Ok(Ok(()))
    )
}

async fn serve(mut socket: WebSocket, ticket: Ticket, state: AppState, stop: CancellationToken) {
    let Ticket {
        caller,
        token_hash,
        dir,
        size,
        ..
    } = ticket;
    let who = match &caller {
        Caller::User(u) => u.name.clone(),
        Caller::Account(name) => name.clone(),
        _ => "the token".into(),
    };
    let started = tokio::task::spawn_blocking(move || {
        let dir = start_dir(dir);
        start(&dir, size).map(|s| (s, dir))
    })
    .await;
    let (mut shell, dir) = match started {
        Ok(Ok(s)) => s,
        Ok(Err(e)) => {
            tracing::warn!("terminal: cannot start a shell: {e:#}");
            let text = serde_json::json!({ "error": format!("cannot start a shell: {e}") });
            send(&mut socket, Message::text(text.to_string())).await;
            return;
        }
        Err(_) => return,
    };
    tracing::info!("terminal: opened for {who} in {}", dir.display());

    let mut check = tokio::time::interval(CHECK);
    let mut heard = Instant::now();
    let mut printing = true;
    let code = loop {
        tokio::select! {
            out = shell.printed.recv(), if printing => match out {
                Some(out) => {
                    if !send(&mut socket, Message::Binary(out)).await {
                        break None;
                    }
                }
                None => printing = false,
            },
            code = &mut shell.ended => break Some(code.ok().flatten()),
            message = socket.recv() => {
                heard = Instant::now();
                match message {
                    Some(Ok(Message::Binary(data))) => {
                        let _ = shell.typed.send(data);
                    }
                    Some(Ok(Message::Text(text))) => {
                        if let Ok(size) = serde_json::from_str::<Size>(&text) {
                            let _ = shell.master.resize(size.into());
                        }
                    }
                    Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
                    Some(Ok(Message::Close(_)) | Err(_)) | None => break None,
                }
            }
            _ = check.tick() => {
                if heard.elapsed() > GONE
                    || !still_signed_in(&state, &caller, &token_hash).await
                    || !send(&mut socket, Message::Ping(Bytes::new())).await
                {
                    break None;
                }
            }
            () = stop.cancelled() => break None,
        }
    };

    let Shell {
        master,
        mut killer,
        mut printed,
        ..
    } = shell;
    // Both can block. Closing the terminal ends what still runs in it.
    let closing = tokio::task::spawn_blocking(move || {
        if code.is_none() {
            let _ = killer.kill();
        }
        drop(master);
    });
    if let Some(code) = code {
        // The last it printed, which can come after the shell has ended.
        let rest = async {
            while let Some(out) = printed.recv().await {
                if !send(&mut socket, Message::Binary(out)).await {
                    break;
                }
            }
        };
        let _ = tokio::time::timeout(Duration::from_secs(2), rest).await;
        let text = serde_json::json!({ "exit": code });
        send(&mut socket, Message::text(text.to_string())).await;
    }
    drop(printed);
    let _ = send(&mut socket, Message::Close(None)).await;
    let _ = closing.await;
    tracing::info!("terminal: closed for {who}");
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::fs::tests::{make_test_state, TEST_TOKEN};
    use futures::{SinkExt, StreamExt};
    use tokio_tungstenite::tungstenite;

    async fn server(on: bool) -> (String, AppState) {
        let state = make_test_state();
        state.config.write().await.api.terminal = on;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let app = crate::api::rest::router(state.clone());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        (addr.to_string(), state)
    }

    async fn ask(addr: &str, token: Option<&str>) -> (u16, serde_json::Value) {
        let mut r = reqwest::Client::new()
            .post(format!("http://{addr}/terminal"))
            .json(&serde_json::json!({ "rows": 24, "cols": 80 }));
        if let Some(t) = token {
            r = r.bearer_auth(t);
        }
        let r = r.send().await.unwrap();
        (r.status().as_u16(), r.json().await.unwrap())
    }

    type Client = tokio_tungstenite::WebSocketStream<
        tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
    >;

    async fn connect(addr: &str, ticket: &str) -> Result<Client, u16> {
        let url = format!("ws://{addr}/terminal/ws?ticket={ticket}");
        match tokio_tungstenite::connect_async(url).await {
            Ok((ws, _)) => Ok(ws),
            Err(tungstenite::Error::Http(r)) => Err(r.status().as_u16()),
            Err(e) => panic!("{e}"),
        }
    }

    async fn open(addr: &str) -> Client {
        let (status, body) = ask(addr, Some(TEST_TOKEN)).await;
        assert_eq!(status, 200, "{body}");
        connect(addr, body["ticket"].as_str().unwrap())
            .await
            .unwrap()
    }

    /// What's printed until `until` holds for it, or the socket ends; Windows' question where the
    /// cursor is gets its answer, as a terminal gives it.
    async fn read(ws: &mut Client, until: impl Fn(&str) -> bool) -> String {
        let mut all = String::new();
        let read = async {
            while !until(&all) {
                match ws.next().await {
                    Some(Ok(tungstenite::Message::Binary(b))) => {
                        let text = String::from_utf8_lossy(&b).into_owned();
                        if text.contains("\x1b[6n") {
                            let _ = ws
                                .send(tungstenite::Message::binary(&b"\x1b[1;1R"[..]))
                                .await;
                        }
                        all.push_str(&text);
                    }
                    Some(Ok(tungstenite::Message::Text(t))) => all.push_str(&t),
                    Some(Ok(tungstenite::Message::Close(_)) | Err(_)) | None => break,
                    Some(Ok(_)) => {}
                }
            }
        };
        let done = tokio::time::timeout(Duration::from_secs(40), read).await;
        assert!(done.is_ok(), "waited too long after {all:?}");
        all
    }

    #[tokio::test]
    async fn the_terminal_is_off_unless_the_config_says() {
        let (addr, _) = server(false).await;
        let (status, body) = ask(&addr, Some(TEST_TOKEN)).await;
        assert_eq!(status, 403);
        assert!(body["error"].as_str().unwrap().contains("terminal = true"));
    }

    #[tokio::test]
    async fn only_who_may_change_files_gets_a_ticket_and_it_is_good_once() {
        let (addr, _) = server(true).await;
        assert_eq!(ask(&addr, None).await.0, 401);
        assert_eq!(ask(&addr, Some("wrong")).await.0, 401);
        assert_eq!(connect(&addr, "").await.err(), Some(403));
        assert_eq!(connect(&addr, "made-up").await.err(), Some(403));

        let (_, body) = ask(&addr, Some(TEST_TOKEN)).await;
        let ticket = body["ticket"].as_str().unwrap();
        let ws = connect(&addr, ticket).await.unwrap();
        assert_eq!(connect(&addr, ticket).await.err(), Some(403));
        drop(ws);
    }

    #[tokio::test]
    async fn a_shell_takes_what_is_typed_and_says_when_it_ends() {
        let (addr, _) = server(true).await;
        let mut ws = open(&addr).await;
        // The same in sh and PowerShell; the answer isn't in what was typed, which is echoed.
        ws.send(tungstenite::Message::binary(&b"echo a-$((40+2))\r"[..]))
            .await
            .unwrap();
        read(&mut ws, |s| s.contains("a-42")).await;
        ws.send(tungstenite::Message::binary(&b"exit 3\r"[..]))
            .await
            .unwrap();
        let end = read(&mut ws, |_| false).await;
        assert!(end.ends_with(r#"{"exit":3}"#), "{end:?}");
    }

    #[tokio::test]
    async fn ctrl_c_interrupts_what_runs() {
        let (addr, _) = server(true).await;
        let mut ws = open(&addr).await;
        let typed = |s: &str| tungstenite::Message::binary(s.as_bytes().to_vec());
        ws.send(typed("echo a-$((40+2)); sleep 600\r"))
            .await
            .unwrap();
        read(&mut ws, |s| s.contains("a-42")).await;
        tokio::time::sleep(Duration::from_millis(500)).await;
        ws.send(typed("\x03")).await.unwrap();
        // The shell can throw away what's typed while it deals with the interrupt.
        tokio::time::sleep(Duration::from_secs(1)).await;
        ws.send(typed("echo b-$((40+3))\r")).await.unwrap();
        read(&mut ws, |s| s.contains("b-43")).await;
    }

    #[tokio::test]
    async fn a_new_token_ends_the_shells_opened_on_the_old_one() {
        let (addr, state) = server(true).await;
        let mut ws = open(&addr).await;
        state.config.write().await.api.auth_token_hash = Some("other".into());
        read(&mut ws, |_| false).await;
    }
}
