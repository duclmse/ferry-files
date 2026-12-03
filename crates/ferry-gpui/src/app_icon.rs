//! The app's icon, a folder with a two-headed arrow (`assets/icon.svg`). GPUI has no call
//! for it, so each system gets it its own way:
//! - macOS: set on the Dock at launch, as the app runs without a bundle to carry it.
//! - Windows: built into the exe as icon resource 1 (`build.rs`), which GPUI's windows load.
//! - Linux: the desktop file `assets/ferry-gpui.desktop` names it, found by the windows'
//!   app id (`APP_ID`).

/// The windows' app id, the name the desktop file and its icon go by on Linux.
pub const APP_ID: &str = "ferry-gpui";

/// Puts the icon on the Dock. Call on the main thread once the app is running.
#[cfg(target_os = "macos")]
pub fn show() {
    use objc2::{AllocAnyThread, MainThreadMarker};
    use objc2_app_kit::{NSApplication, NSImage};
    use objc2_foundation::NSData;

    const PNG: &[u8] = include_bytes!("../assets/icon.png");
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let data = NSData::with_bytes(PNG);
    let Some(image) = NSImage::initWithData(NSImage::alloc(), &data) else {
        return;
    };
    // SAFETY: on the main thread (the marker), with an image AppKit keeps its own reference to.
    unsafe { NSApplication::sharedApplication(mtm).setApplicationIconImage(Some(&image)) };
}

/// Elsewhere the icon comes with the exe or the desktop file.
#[cfg(not(target_os = "macos"))]
pub fn show() {}
