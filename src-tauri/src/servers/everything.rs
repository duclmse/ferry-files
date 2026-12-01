//! The commands for Everything; the code that talks to it is ferry-core's (`servers::everything`).

pub(crate) use ferry_core::servers::everything::*;

use crate::devices::connect;
use crate::*;

/// Searches the index of the Everything server `src` for names under `dir` (any depth). Whole
/// words aren't asked of it, as its idea of a word may not be the app's: the app's filter keeps
/// only the whole words among what it finds.
#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn everything_find(
    state: State<'_, AppState>,
    src: String,
    dir: String,
    query: String,
    regex: bool,
    case: bool,
    typed: Option<bool>,
) -> std::result::Result<crate::files::find::Matches, String> {
    let dev = state.source(Some(&src))?;
    let typed = typed.unwrap_or(false);
    blocking(
        move || match dev.search(&dir, &query, regex, case, typed, FIND_MAX) {
            Some(Ok((entries, complete))) => Ok(crate::files::find::Matches { entries, complete }),
            Some(Err(e)) => Err(e.to_string()),
            None => Err("Only Everything servers can search all their drives.".into()),
        },
    )
    .await
}

#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn everything_connect(
    app: AppHandle,
    server: String,
    user: Option<String>,
    secret: Option<String>,
) -> std::result::Result<connect::Info, String> {
    blocking(move || connect(&state(&app), &server, user, secret)).await
}
