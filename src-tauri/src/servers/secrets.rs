//! The commands for the keychain's passwords; the code that talks to it is ferry-core's (`servers::secrets`).

pub(crate) use ferry_core::servers::secrets::*;

#[allow(unused_imports)]
use crate::devices::connect;
use crate::*;

/// Saves `secret` as connection `id`'s password, replacing one saved before.
#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn secret_set(id: String, secret: String) -> Result<(), String> {
    blocking(move || {
        entry(&id)?
            .set_password(&secret)
            .map_err(|e| format!("Couldn't save the password in the keychain: {e}"))
    })
    .await
}

/// Forgets connection `id`'s password; fine when there was none.
#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn secret_clear(id: String) -> Result<(), String> {
    blocking(move || match entry(&id)?.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(e) => Err(format!(
            "Couldn't remove the password from the keychain: {e}"
        )),
    })
    .await
}
