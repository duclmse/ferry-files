//! Filesystem operations API.
//!
//! Routes:
//!   HEAD   /fs/read?path= - file metadata as response headers
//!   GET    /fs/read?path= - stream file; `Range:` header → 206 Partial Content
//!   GET    /fs/thumb?path=[&size=N] - a picture made small (JPEG, or PNG with transparency)
//!   GET    /fs/zip?path= - a zip file's entries, as JSON
//!   GET    /fs/zip?path=&entry=N - entry N of a zip file, unpacked
//!   PUT    /fs/write?path=[&replace=true] - write a file (request body → file)
//!   POST   /fs/copy[?stream=true][&replace=true] - copy file or directory { "from", "to" }
//!   POST   /fs/move[?stream=true][&replace=true] - move / rename          { "from", "to" }
//!   DELETE /fs/delete?path=[&stream=true] - delete file or directory
//!   POST   /fs/mkdir?path= - create directory (with parents)
//!
//! **Streaming progress** (`?stream=true`): copy/move/delete return
//! `text/event-stream` (SSE).  Each event is a JSON object:
//!   `{ "processed": N, "total": N, "current": "path", "done": bool, "error"?: "..." }`
//!
//! Routes that change the filesystem require `Authorization: Bearer <token>`
//! and are refused entirely until `api.auth_token_hash` is configured.
//!
//! write, copy and move refuse a destination that's taken with 409 Conflict,
//! before any work starts, unless `replace=true` is given.
//!
//! Paths must be absolute.  Relative paths and `..` components are rejected
//! with 400 to prevent directory traversal.

use axum::{
    Router,
    middleware::from_fn_with_state,
    routing::{delete, get, post, put},
};

use crate::api::auth::require_token;
use crate::api::rest::AppState;

mod common;
pub(super) use common::drive_root;
mod drives;
mod read;
#[cfg(test)]
pub(crate) mod tests;
mod thumb;
mod trash;
mod write;
mod zipfile;

use drives::{drives_handler, volumes_handler};
use read::{head_handler, read_handler};
use thumb::thumb_handler;
use trash::restore_handler;
use write::{copy_handler, delete_handler, mkdir_handler, move_handler, write_handler};
use zipfile::zip_handler;

pub use crate::api::files::drives::DriveInfo;
pub use common::ProgressEvent;
pub(crate) use common::parse_range;

// ---------------------------------------------------------------------------
// Router
// ---------------------------------------------------------------------------

pub fn router(state: AppState) -> Router<AppState> {
    let mutating = Router::new()
        .route("/fs/write", put(write_handler))
        .route("/fs/copy", post(copy_handler))
        .route("/fs/move", post(move_handler))
        .route("/fs/delete", delete(delete_handler))
        .route("/fs/mkdir", post(mkdir_handler))
        .route("/fs/restore", post(restore_handler))
        .route_layer(from_fn_with_state(state.clone(), require_token));

    Router::new()
        .route("/fs/read", get(read_handler).head(head_handler))
        .route("/fs/drives", get(drives_handler))
        .route("/fs/volumes", get(volumes_handler))
        .route("/fs/zip", get(zip_handler))
        .route("/fs/thumb", get(thumb_handler))
        .merge(mutating)
        .with_state(state)
}
