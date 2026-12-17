use axum::{response::IntoResponse, Json};

use crate::api::files::drives::list_drives;

// ---------------------------------------------------------------------------
// GET /fs/drives - enumerate logical drives (Windows) / stub (other platforms)
// ---------------------------------------------------------------------------

pub(super) async fn drives_handler() -> impl IntoResponse {
    let drives = tokio::task::spawn_blocking(list_drives)
        .await
        .unwrap_or_default();
    Json(drives)
}
