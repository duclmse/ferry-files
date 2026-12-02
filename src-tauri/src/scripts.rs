//! Run script's commands: the scripts, running one, its questions, Stop. The work is
//! ferry-core's (`scripts`); what a script prints goes out as "script" events, and its questions
//! as "script_ask".

use super::*;
use ferry_core::scripts::{self, ScriptInfo, ScriptProgress, ScriptReport};
use tauri::Emitter;

/// The scripting guide in the scripts folder, as an app path, to open in the editor.
#[tauri::command(rename_all = "snake_case")]
pub(super) async fn script_guide() -> Result<String, String> {
    blocking(scripts::guide).await
}

/// The scripts in the scripts folder (`folder`, or the app's), then in `places` (app paths of .lua
/// files, and of folders whose .lua files are taken), each once, by name.
#[tauri::command(rename_all = "snake_case")]
pub(super) async fn scripts(
    places: Vec<String>,
    folder: Option<String>,
) -> Result<Vec<ScriptInfo>, String> {
    blocking(move || scripts::list(&places, folder.as_deref())).await
}

/// Makes script `name` (".lua" added) in the scripts folder (`folder`, or the app's), to start
/// writing; returns its app path. Refuses a name that's taken.
#[tauri::command(rename_all = "snake_case")]
pub(super) async fn new_script(name: String, folder: Option<String>) -> Result<String, String> {
    blocking(move || scripts::new_script(&name, folder.as_deref())).await
}

/// Asks for .lua files (or, with `folder`, a folder of them) to add in Settings > Scripts, as app
/// paths; none when cancelled.
#[tauri::command(rename_all = "snake_case")]
pub(super) async fn pick_scripts(app: AppHandle, folder: bool) -> Result<Vec<String>, String> {
    blocking(move || {
        let d = app.dialog().file();
        let picked = if folder {
            d.blocking_pick_folder().into_iter().collect()
        } else {
            d.add_filter("Lua scripts", &["lua"])
                .blocking_pick_files()
                .unwrap_or_default()
        };
        Ok(picked
            .into_iter()
            .filter_map(|f| f.into_path().ok())
            .map(|p| crate::platform::app_path(&p))
            .collect())
    })
    .await
}

/// The user's answer to the script's question `id`: None for Cancel (or No).
#[tauri::command(rename_all = "snake_case")]
pub(super) fn script_answer(id: u32, answer: Option<String>) {
    scripts::answer(id, answer)
}

/// Runs the script at `script` (an app path of a .lua file on this computer) on `items` (paths on
/// `src`) in folder `dir`. With `trial`, nothing is changed: each change it would make is a line
/// of its output instead. What it prints comes as "script" events while it runs.
#[tauri::command(rename_all = "snake_case")]
pub(super) async fn run_script(
    app: AppHandle,
    state: State<'_, AppState>,
    src: String,
    dir: String,
    items: Vec<String>,
    script: String,
    trial: Option<bool>,
) -> Result<ScriptReport, String> {
    let dev = state.source(Some(&src))?;
    blocking(move || {
        let a = app.clone();
        let ask = scripts::asker(move |q| {
            let _ = a.emit("script_ask", q);
        });
        let tick = move |p: ScriptProgress| {
            let _ = app.emit("script", p);
        };
        scripts::run_file(
            dev,
            &dir,
            &items,
            &script,
            trial.unwrap_or(false),
            &tick,
            ask,
        )
    })
    .await
}

/// Stops the script running, if any.
#[tauri::command(rename_all = "snake_case")]
pub(super) fn stop_script() {
    scripts::stop()
}
