//! Settings' commands: the app's folders on the computer, their sizes, opening and clearing them.
//! The work is ferry-core's (`settings`).

pub(super) use ferry_core::settings::*;

use super::*;

/// Where the backups and the thumbnail cache are, and how much they hold.
#[tauri::command(rename_all = "snake_case")]
pub(super) async fn app_folders() -> Result<HashMap<String, Folder>, String> {
    blocking(|| Ok(folders().into_iter().collect())).await
}

/// Shows one of the app's folders in the file manager, creating it if it isn't there yet.
#[tauri::command(rename_all = "snake_case")]
pub(super) fn open_folder(which: String) -> Result<(), String> {
    ferry_core::settings::open_folder(&which)
}

/// Empties the thumbnail cache (made again when shown) or the copies of opened phone files.
/// Backups are cleared from the Backups window instead (`safety::clear_backups`), to the Trash.
#[tauri::command(rename_all = "snake_case")]
pub(super) async fn clear_cache(which: String) -> Result<(), String> {
    blocking(move || ferry_core::settings::clear_cache(&which)).await
}
