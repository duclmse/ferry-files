//! Terminals' commands: a shell in a pseudo-terminal under a pane. The work is ferry-core's
//! (`terminal`).
//!
//! What a shell prints goes to the window as "term" events (base64, as it may cut a character in
//! two), and its end as a "term_exit" event. The window keeps the output, so a terminal it hides
//! keeps running and shows everything when it's opened again.

use super::*;
use ferry_core::terminal;
use tauri::Emitter;

#[derive(Clone, Serialize)]
struct TermOut {
    id: u32,
    /// The bytes printed, in base64.
    data: String,
}

#[derive(Clone, Serialize)]
struct TermExit {
    id: u32,
    /// The shell's exit code, when it ended by itself.
    code: Option<u32>,
}

/// Starts a shell in `dir` on `src`, `rows` by `cols` characters. Answers the terminal's id.
#[tauri::command(rename_all = "snake_case")]
pub(super) async fn term_open(
    app: AppHandle,
    state: State<'_, AppState>,
    src: Option<String>,
    dir: String,
    rows: u16,
    cols: u16,
) -> Result<u32, String> {
    let dev = state.source(src.as_deref())?;
    blocking(move || {
        let app2 = app.clone();
        terminal::open(
            &dev,
            &dir,
            rows,
            cols,
            move |id, data| {
                use base64::Engine;
                let data = base64::engine::general_purpose::STANDARD.encode(data);
                let _ = app2.emit("term", TermOut { id, data });
            },
            move |id, code| {
                let _ = app.emit("term_exit", TermExit { id, code });
            },
        )
    })
    .await
}

/// Types `data` (text and the keys' escape sequences) into terminal `id`.
#[tauri::command(rename_all = "snake_case")]
pub(super) async fn term_write(id: u32, data: String) -> Result<(), String> {
    blocking(move || terminal::write(id, data.as_bytes())).await
}

/// Tells terminal `id` it's now `rows` by `cols` characters.
#[tauri::command(rename_all = "snake_case")]
pub(super) async fn term_resize(id: u32, rows: u16, cols: u16) -> Result<(), String> {
    terminal::resize(id, rows, cols)
}

/// Ends terminal `id`'s shell. Fine when it has already ended.
#[tauri::command(rename_all = "snake_case")]
pub(super) async fn term_close(id: u32) -> Result<(), String> {
    terminal::close(id);
    Ok(())
}
