//! The commands for S3; the code that talks to it is ferry-core's (`servers::s3`).

pub(crate) use ferry_core::servers::s3::*;

use crate::devices::connect;
use crate::*;

/// Connects the S3 bucket as a drive.
#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn s3_connect(
    app: AppHandle,
    endpoint: String,
    region: String,
    bucket: String,
    access_key: String,
    secret: Option<String>,
) -> std::result::Result<connect::Info, String> {
    blocking(move || {
        connect(
            &state(&app),
            &endpoint,
            &region,
            &bucket,
            &access_key,
            secret,
        )
    })
    .await
}
