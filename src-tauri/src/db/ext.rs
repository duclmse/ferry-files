//! The commands for database drivers that are extensions; the drivers are ferry-core's
//! (`db::ext`).

pub(crate) use ferry_core::db::ext::*;

use super::Result;

/// The drivers in the drivers folder (none of them is run unless it's on).
#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn db_ext_list() -> Result<Vec<DbExt>> {
    crate::blocking(|| Ok(list())).await
}

/// Turns a driver on (after checking it can be trusted, and that it answers) or off.
#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn db_ext_set(name: String, on: bool) -> Result<Vec<DbExt>> {
    crate::blocking(move || turn(name, on)).await
}
