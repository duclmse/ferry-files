//! adb over Wi-Fi's commands: pairing a phone, connecting to it, and finding phones on the
//! network. The work is ferry-core's (`devices::wifi`).

pub use ferry_core::devices::wifi::*;

use crate::*;

/// Pairs with a phone showing a pairing code ("Pair device with pairing code").
#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn adb_pair(address: String, code: String) -> Result<(), String> {
    blocking(move || pair(&address, &code)).await
}

/// Connects adb to a paired phone; it then shows up in `devices` with the address as serial.
#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn adb_connect(address: String) -> Result<String, String> {
    blocking(move || connect(&address)).await
}

/// Phones on the network with Wireless debugging open. Empty when adb can't look (older adb, or
/// the network doesn't pass mDNS): addresses can still be typed.
#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn adb_discover() -> Result<Vec<Service>, String> {
    blocking(|| Ok(discover())).await
}
