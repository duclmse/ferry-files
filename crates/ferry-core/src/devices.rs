//! Phones and tablets: adb (over USB and Wi-Fi), MTP, iPhones and iPads, and the computer's USB
//! list. Finding and connecting them is `devices::connect`.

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
