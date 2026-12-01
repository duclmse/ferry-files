//! The commands for SFTP; the code that talks to it is ferry-core's (`servers::sftp`).

pub(crate) use ferry_core::servers::sftp::*;

#[allow(unused_imports)]
use crate::devices::connect;
use crate::*;

#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn sftp_connect(
    state: State<'_, AppState>,
    server: String,
    key_file: Option<String>,
    secret: Option<String>,
) -> std::result::Result<connect::Info, String> {
    let addr = Address::with_login(&server, key_file, secret)?;
    let s = blocking(move || Sftp::open(addr)).await?;
    let usb = Some(format!("sftp:{}", s.address().text()));
    if state.devs().values().any(|c| c.usb == usb) {
        return Err(format!("{} is already added.", s.address().text()));
    }
    let id = format!("d{}", state.next_dev.fetch_add(1, Ordering::Relaxed));
    let conn = Conn {
        dev: Arc::new(Device::new(Box::new(s))),
        usb,
        serial: None,
    };
    let info = connect::info_of(&id, Some(&conn), &conn.dev);
    state.devs().insert(id, conn);
    Ok(info)
}
