//! Settings > Search's commands: fsd as a service. The work is ferry-core's (`fsd_service`).

use super::*;
use crate::platform::app_path;
use ferry_core::fsd_service as svc;
pub(super) use ferry_core::fsd_service::{FsdSaved, FsdSettings, FsdShown, FsdStatus};

/// Asks for Everything file lists (.efu) for Settings > Search, as app paths; none when
/// cancelled.
#[tauri::command(rename_all = "snake_case")]
pub(super) async fn fsd_pick_lists(app: tauri::AppHandle) -> Result<Vec<String>, String> {
    use tauri_plugin_dialog::DialogExt;
    blocking(move || {
        Ok(app
            .dialog()
            .file()
            .add_filter("Everything file lists", &["efu"])
            .blocking_pick_files()
            .unwrap_or_default()
            .into_iter()
            .filter_map(|f| f.into_path().ok())
            .map(|p| app_path(&p))
            .collect())
    })
    .await
}

/// fsd's settings from Ferry's file for it, or the ones Install would write.
#[tauri::command(rename_all = "snake_case")]
pub(super) async fn fsd_settings() -> Result<FsdShown, String> {
    blocking(svc::settings).await
}

/// Changes fsd's folders and what it leaves out in Ferry's file for it, and has Ferry's fsd
/// service follow them.
#[tauri::command(rename_all = "snake_case")]
pub(super) async fn fsd_set_settings(settings: FsdSettings) -> Result<FsdSaved, String> {
    blocking(move || svc::set_settings(&settings)).await
}

/// Whether fsd is there, set up as a service, and how far its index is.
#[tauri::command(rename_all = "snake_case")]
pub(super) async fn fsd_status() -> Result<FsdStatus, String> {
    blocking(|| Ok(svc::status())).await
}

/// Installs fsd as a service with Ferry's settings and starts it: for this user while they're
/// signed in, or on Windows for the whole PC from startup. Installing again restarts it.
#[tauri::command(rename_all = "snake_case")]
pub(super) async fn fsd_install() -> Result<FsdStatus, String> {
    blocking(svc::install).await
}

/// Stops Ferry's fsd service and removes it. Its settings and index stay in their folder.
#[tauri::command(rename_all = "snake_case")]
pub(super) async fn fsd_uninstall() -> Result<FsdStatus, String> {
    blocking(svc::uninstall).await
}

/// Where to let Ferry's fsd into Desktop, Documents and Downloads, on macOS: System Settings at
/// Full Disk Access, and the program the service runs, shown in Finder to drag into its list.
#[tauri::command(rename_all = "snake_case")]
pub(super) async fn fsd_allow() -> Result<(), String> {
    blocking(|| {
        if let Some(exe) = svc::allow()? {
            tauri_plugin_opener::reveal_item_in_dir(&exe)
                .map_err(|e| format!("Can't show {} in Finder: {e}", exe.display()))?;
        }
        Ok(())
    })
    .await
}
