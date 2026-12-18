use axum::{extract::State, response::IntoResponse, Json};

use crate::api::files::drives::{list_drives, list_volumes};
use crate::api::rest::AppState;

// ---------------------------------------------------------------------------
// GET /fs/drives - enumerate logical drives (Windows) / stub (other platforms)
// ---------------------------------------------------------------------------

pub(super) async fn drives_handler() -> impl IntoResponse {
    let drives = tokio::task::spawn_blocking(list_drives)
        .await
        .unwrap_or_default();
    Json(drives)
}

// GET /fs/volumes - the disks holding "/" and the watch paths (Windows' drives), with their space
pub(super) async fn volumes_handler(State(state): State<AppState>) -> impl IntoResponse {
    let paths = state.config.read().await.watch_paths.clone();
    let volumes = tokio::task::spawn_blocking(move || list_volumes(&paths))
        .await
        .unwrap_or_default();
    Json(volumes)
}
