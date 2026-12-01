//! The commands for finding, connecting and disconnecting devices; the work is ferry-core's
//! (`devices::connect`).

pub(crate) use ferry_core::devices::connect::*;

use crate::*;

/// Devices on USB that aren't connected yet, and the computer's mounted disks. Connected devices
/// no longer on USB are disconnected (`gone`).
#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn devices(app: AppHandle) -> Result<Devices, String> {
    blocking(move || Ok(look(&state(&app)))).await
}

/// Connects a device found by `devices` (`which` is its adb serial or MTP location, `serial` its
/// USB serial number when known), alongside any already connected.
#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn connect(
    state: State<'_, AppState>,
    transport: String,
    which: Option<String>,
    serial: Option<String>,
) -> Result<Info, String> {
    let (usb, serial) = place(&transport, &which, serial);
    check_new(&state, &usb, &serial)?;
    let dev = blocking(move || device::connect(&transport, which).map_err(msg)).await?;
    Ok(add(&state, dev, usb, serial))
}

/// Returns once the device is let go of, so connecting it again (the other way too) right after
/// finds it free.
#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn disconnect(app: AppHandle, src: String) -> Result<(), String> {
    blocking(move || {
        state(&app).close(&[src]);
        Ok(())
    })
    .await
}

/// The connected devices, oldest first (a reloaded window picks them up from here).
#[tauri::command(rename_all = "snake_case")]
pub(crate) fn connections(state: State<'_, AppState>) -> Vec<Info> {
    ferry_core::devices::connect::connections(&state)
}

/// Starts telling the window ("devices-changed") when a USB device or disk comes or goes. Whether
/// USB devices are watched; if not, the window keeps looking every few seconds.
#[tauri::command(rename_all = "snake_case")]
pub(crate) fn watch_devices(app: AppHandle) -> bool {
    crate::devices::watch::start(&app)
}

/// A connected device, or with `src: "mac"`, the Mac's own files.
#[tauri::command(rename_all = "snake_case")]
pub(crate) fn info(state: State<'_, AppState>, src: Option<String>) -> Option<Info> {
    ferry_core::devices::connect::info(&state, src.as_deref()?)
}
