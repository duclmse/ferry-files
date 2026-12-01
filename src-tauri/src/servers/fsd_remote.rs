//! The commands for fsd on another computer; the code that talks to it is ferry-core's (`servers::fsd_remote`).

pub(crate) use ferry_core::servers::fsd_remote::*;

use crate::devices::connect;
use crate::*;

/// Connects the fsd at `server` as a drive, with the token kept in the keychain as `secret`.
#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn fsd_connect(
    app: AppHandle,
    server: String,
    secret: Option<String>,
) -> std::result::Result<connect::Info, String> {
    blocking(move || connect(&state(&app), &server, secret)).await
}
