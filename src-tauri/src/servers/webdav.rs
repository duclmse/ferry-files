//! The commands for WebDAV; the code that talks to it is ferry-core's (`servers::webdav`).

pub(crate) use ferry_core::servers::webdav::*;

use crate::devices::connect;
use crate::*;

/// Connects the WebDAV folder at `server` as a drive.
#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn webdav_connect(
    app: AppHandle,
    server: String,
    user: Option<String>,
    secret: Option<String>,
) -> std::result::Result<connect::Info, String> {
    blocking(move || connect(&state(&app), &server, user, secret)).await
}
