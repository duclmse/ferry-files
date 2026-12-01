//! The commands for WebDAV; the code that talks to it is ferry-core's (`servers::webdav`).

pub(crate) use ferry_core::servers::webdav::*;

use crate::device::Transport;
#[allow(unused_imports)]
use crate::devices::connect;
use crate::*;

/// Connects the WebDAV folder at `server` as a drive.
#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn webdav_connect(
    state: State<'_, AppState>,
    server: String,
    user: Option<String>,
    secret: Option<String>,
) -> std::result::Result<connect::Info, String> {
    let key = server.trim().trim_end_matches('/').to_string();
    let dav = blocking(move || {
        let user = user.filter(|u| !u.trim().is_empty());
        let password = secret
            .as_deref()
            .and_then(crate::servers::secrets::get)
            .unwrap_or_default();
        Dav::open(
            &server,
            user.as_deref().map(|u| (u.trim(), password.as_str())),
        )
    })
    .await?;
    // The address as the app gave it, which is how it finds the connection again.
    let usb = Some(format!("webdav:{}", key));
    if state.devs().values().any(|c| c.usb == usb) {
        return Err(format!("{} is already added.", dav.label()));
    }
    let id = format!("d{}", state.next_dev.fetch_add(1, Ordering::Relaxed));
    let conn = Conn {
        dev: Arc::new(Device::new(Box::new(dav))),
        usb,
        serial: None,
    };
    let info = connect::info_of(&id, Some(&conn), &conn.dev);
    state.devs().insert(id, conn);
    Ok(info)
}
