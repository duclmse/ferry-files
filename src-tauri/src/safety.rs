//! Safety's commands: free space, the backups made before a change or delete, restoring them,
//! and eject. The work is ferry-core's (`safety`).

pub(super) use ferry_core::safety::*;

use super::*;

/// Free and total space of each storage on a device (each disk, for the Mac).
#[tauri::command(rename_all = "snake_case")]
pub(super) async fn space(
    state: State<'_, AppState>,
    src: String,
) -> Result<Vec<device::Space>, String> {
    let dev = state.source(Some(&src))?;
    blocking(move || Ok(dev.space())).await
}

/// The backups, newest first.
#[tauri::command(rename_all = "snake_case")]
pub(super) async fn backups() -> Result<Vec<Backup>, String> {
    blocking(|| Ok(ferry_core::safety::backups())).await
}

/// Puts a backup back at `path` on `src`. A file there now is replaced, and backed up first like
/// any other replaced file.
#[tauri::command(rename_all = "snake_case")]
pub(super) async fn restore(
    state: State<'_, AppState>,
    file: String,
    src: String,
    path: String,
) -> Result<WriteResult, String> {
    let dev = state.source(Some(&src))?;
    // While Ferry has a database open, it can't go back at all.
    let mac = src == "mac";
    if mac
        && is_sqlite(&crate::platform::native(&file))
        && state.dbs.has_file(&crate::platform::native(&path))
    {
        return Err(
            "That database is open in Databases. Disconnect it there first, then restore it."
                .into(),
        );
    }
    blocking(move || ferry_core::safety::restore(&dev, mac, &file, &path)).await
}

/// Moves the whole backups folder to the Trash, so it can still be got back from there. The app
/// starts a new one with the next backup.
#[tauri::command(rename_all = "snake_case")]
pub(super) async fn clear_backups() -> Result<(), String> {
    blocking(ferry_core::safety::clear_backups).await
}

/// Ejects a disk (one of `connect::drives`).
#[tauri::command(rename_all = "snake_case")]
pub(super) async fn eject(path: String) -> Result<(), String> {
    blocking(move || crate::platform::eject(&path)).await
}
