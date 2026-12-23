//! `POST /fs/restore?path=` puts the last item moved to the Trash from `path` back
//! (`api::files::trash`).

use axum::{
    Json,
    extract::{Query, State},
    response::{IntoResponse, Response},
};

use crate::api::files::trash::put_back;
use crate::api::rest::AppState;

use super::common::{
    OkResponse, PathParam, bad_request, ensure_unprotected, internal, validate_path,
};

// ---------------------------------------------------------------------------
// POST /fs/restore?path=
// ---------------------------------------------------------------------------

pub(super) async fn restore_handler(
    State(state): State<AppState>,
    Query(params): Query<PathParam>,
) -> Response {
    let raw = match params.path {
        Some(p) if !p.is_empty() => p,
        _ => return bad_request("missing 'path' parameter").into_response(),
    };
    let path = match validate_path(&raw) {
        Ok(p) => p,
        Err(e) => return bad_request(e).into_response(),
    };
    if let Err(e) = ensure_unprotected(&state, &[&path]).await {
        return e.into_response();
    }
    let r = tokio::task::spawn_blocking(move || put_back(&path))
        .await
        .map_err(|e| e.to_string());
    match r {
        Ok(Ok(())) => Json(OkResponse { ok: true }).into_response(),
        Ok(Err(e)) | Err(e) => internal(e).into_response(),
    }
}
