//! The commands for S3; the code that talks to it is ferry-core's (`servers::s3`).

pub(crate) use ferry_core::servers::s3::*;

#[allow(unused_imports)]
use crate::devices::connect;
use crate::*;

/// Connects the S3 bucket as a drive.
#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn s3_connect(
    state: State<'_, AppState>,
    endpoint: String,
    region: String,
    bucket: String,
    access_key: String,
    secret: Option<String>,
) -> std::result::Result<connect::Info, String> {
    let s3 = blocking(move || {
        let secret = secret
            .as_deref()
            .and_then(crate::servers::secrets::get)
            .unwrap_or_default();
        S3::open(&endpoint, &region, &bucket, &access_key, &secret)
    })
    .await?;
    let usb = Some(format!("s3:{}/{}", s3.base, s3.bucket));
    if state.devs().values().any(|c| c.usb == usb) {
        return Err(format!(
            "The bucket {} at {} is already added.",
            s3.bucket, s3.base
        ));
    }
    let id = format!("d{}", state.next_dev.fetch_add(1, Ordering::Relaxed));
    let conn = Conn {
        dev: Arc::new(Device::new(Box::new(s3))),
        usb,
        serial: None,
    };
    let info = connect::info_of(&id, Some(&conn), &conn.dev);
    state.devs().insert(id, conn);
    Ok(info)
}
