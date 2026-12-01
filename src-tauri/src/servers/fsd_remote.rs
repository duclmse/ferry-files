//! The commands for fsd on another computer; the code that talks to it is ferry-core's (`servers::fsd_remote`).

pub(crate) use ferry_core::servers::fsd_remote::*;

#[allow(unused_imports)]
use crate::devices::connect;
use crate::*;

/// Connects the fsd at `server` as a drive, with the token kept in the keychain as `secret`.
#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn fsd_connect(
    state: State<'_, AppState>,
    server: String,
    secret: Option<String>,
) -> std::result::Result<connect::Info, String> {
    let fsd = blocking(move || {
        let token = secret.as_deref().and_then(crate::servers::secrets::get);
        FsdRemote::open(&server, token.as_deref())
    })
    .await?;
    let usb = Some(format!("fsd:{}", fsd.base()));
    if state.devs().values().any(|c| c.usb == usb) {
        return Err(format!("fsd at {} is already added.", fsd.base()));
    }
    let id = format!("d{}", state.next_dev.fetch_add(1, Ordering::Relaxed));
    let conn = Conn {
        dev: Arc::new(Device::new(Box::new(fsd))),
        usb,
        serial: None,
    };
    let info = connect::info_of(&id, Some(&conn), &conn.dev);
    state.devs().insert(id, conn);
    Ok(info)
}
