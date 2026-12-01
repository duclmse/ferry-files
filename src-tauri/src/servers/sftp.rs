//! The commands for SFTP; the code that talks to it is ferry-core's (`servers::sftp`).

pub(crate) use ferry_core::servers::sftp::*;

use crate::devices::connect;
use crate::*;

#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn sftp_connect(
    app: AppHandle,
    server: String,
    key_file: Option<String>,
    secret: Option<String>,
) -> std::result::Result<connect::Info, String> {
    blocking(move || connect(&state(&app), &server, key_file, secret)).await
}
