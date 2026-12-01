//! The commands for the keychain's passwords; the code that talks to it is ferry-core's (`servers::secrets`).

pub(crate) use ferry_core::servers::secrets::*;

use crate::*;

/// Saves `secret` as connection `id`'s password, replacing one saved before.
#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn secret_set(id: String, secret: String) -> Result<(), String> {
    blocking(move || set(&id, &secret)).await
}

/// Forgets connection `id`'s password; fine when there was none.
#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn secret_clear(id: String) -> Result<(), String> {
    blocking(move || clear(&id)).await
}
