//! The commands for FTP; the code that talks to it is ferry-core's (`servers::ftp`).

pub(crate) use ferry_core::servers::ftp::*;

#[allow(unused_imports)]
use crate::devices::connect;
use crate::*;

#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn ftp_connect(
    state: State<'_, AppState>,
    server: String,
    tls: bool,
    trust: Option<bool>,
    user: Option<String>,
    secret: Option<String>,
) -> std::result::Result<connect::Info, String> {
    let (host, port) = split_server(&server)?;
    let user = user.map(|u| u.trim().to_string()).filter(|u| !u.is_empty());
    // The address as the app gave it, which is how it finds the connection again.
    let usb = Some(format!(
        "ftp:{}{}",
        user.as_ref().map(|u| format!("{u}@")).unwrap_or_default(),
        server.trim()
    ));
    if state.devs().values().any(|c| c.usb == usb) {
        return Err(format!("{host}:{port} is already added."));
    }
    let dev = blocking(move || open(host, port, tls, trust.unwrap_or(false), user, secret)).await?;
    let id = format!("d{}", state.next_dev.fetch_add(1, Ordering::Relaxed));
    let conn = Conn {
        dev: Arc::new(dev),
        usb,
        serial: None,
    };
    let info = connect::info_of(&id, Some(&conn), &conn.dev);
    state.devs().insert(id, conn);
    Ok(info)
}
