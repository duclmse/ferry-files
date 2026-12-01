//! The commands for FTP; the code that talks to it is ferry-core's (`servers::ftp`).

pub(crate) use ferry_core::servers::ftp::*;

use crate::devices::connect;
use crate::*;

#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn ftp_connect(
    app: AppHandle,
    server: String,
    tls: bool,
    trust: Option<bool>,
    user: Option<String>,
    secret: Option<String>,
) -> std::result::Result<connect::Info, String> {
    blocking(move || {
        connect(
            &state(&app),
            &server,
            tls,
            trust.unwrap_or(false),
            user,
            secret,
        )
    })
    .await
}
