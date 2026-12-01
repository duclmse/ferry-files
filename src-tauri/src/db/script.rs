//! The commands for SQL scripts; laying them out is ferry-core's (`db::script`).

pub(crate) use ferry_core::db::script::*;

use super::Result;
use crate::blocking;

/// Lays out `sql` (`driver` says which database, for its syntax): a line for each clause,
/// keywords in capitals, indented by four spaces as the query tab's Tab key does. Comments and
/// the text of strings are kept.
#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn db_format(sql: String, driver: String) -> Result<String> {
    blocking(move || Ok(format(&sql, &driver))).await
}

/// Makes the scripts folder for a connection called `name` in the app's data (or finds the one
/// there is, which connections of the same name then share), as an app path.
#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn db_sql_dir(name: String) -> Result<String> {
    blocking(move || {
        let dir = crate::platform::sql_dir().join(folder_name(&name));
        std::fs::create_dir_all(&dir)
            .map_err(|e| format!("Can't make the folder {}: {e}", dir.display()))?;
        Ok(crate::platform::app_path(&dir))
    })
    .await
}
