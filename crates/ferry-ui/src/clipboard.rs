//! Whether the system's clipboard changed, and whether what's on it is private, without reading it
//! where the system can say: for the `clipboard` rules (`rules.rs`).

#[cfg(target_os = "macos")]
use objc2_app_kit::NSPasteboard;

/// A number that's another once something else was copied.
#[cfg(target_os = "macos")]
pub fn mark(_: &gpui::App) -> u64 {
    NSPasteboard::generalPasteboard().changeCount() as u64
}

#[cfg(target_os = "windows")]
pub fn mark(_: &gpui::App) -> u64 {
    // SAFETY: it takes nothing and only gives a number.
    unsafe { windows::Win32::System::DataExchange::GetClipboardSequenceNumber() as u64 }
}

/// Linux counts no copies: what's on the clipboard is compared instead, so the same thing copied
/// twice isn't told of again.
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub fn mark(cx: &gpui::App) -> u64 {
    use std::hash::{Hash, Hasher};
    let held = crate::app::system_held(cx);
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (held.files, held.picture, held.text).hash(&mut h);
    h.finish()
}

/// Whether the program that copied it asks others to leave it alone, as password managers do.
#[cfg(target_os = "macos")]
pub fn private() -> bool {
    // nspasteboard.org's names, which programs agreed on: the system has none of its own.
    const MARKS: [&str; 2] = [
        "org.nspasteboard.ConcealedType",
        "org.nspasteboard.TransientType",
    ];
    NSPasteboard::generalPasteboard()
        .types()
        .is_some_and(|t| t.iter().any(|t| MARKS.contains(&t.to_string().as_str())))
}

#[cfg(target_os = "windows")]
pub fn private() -> bool {
    use windows::Win32::System::DataExchange::{
        IsClipboardFormatAvailable, RegisterClipboardFormatW,
    };
    // SAFETY: the name is a constant that ends in a zero, and neither call opens the clipboard.
    unsafe {
        let mark = RegisterClipboardFormatW(windows::core::w!(
            "ExcludeClipboardContentFromMonitorProcessing"
        ));
        mark != 0 && IsClipboardFormatAvailable(mark).is_ok()
    }
}

/// Neither GPUI nor arboard says which kinds of data are on Linux's clipboard.
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub fn private() -> bool {
    false
}
