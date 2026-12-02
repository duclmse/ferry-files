//! Phones and tablets: adb (over USB and Wi-Fi), MTP, iPhones and iPads, and the computer's USB
//! list. Connecting and watching for them is the UI's (`devices::connect` and `watch` in
//! src-tauri).

pub mod adb;
pub mod connect;
pub mod iphone;
/// MTP over libmtp on macOS and Linux; on Windows over Windows' own Portable Devices API, since
/// libmtp would need the phone's USB driver replaced there.
#[cfg(not(windows))]
pub mod mtp;
#[cfg(windows)]
#[path = "devices/wpd.rs"]
pub mod mtp;
pub mod usb;
pub mod wifi;
