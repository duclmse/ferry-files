//! Handing files to the system: opening, Quick Look, Properties, the wallpaper.

use super::*;

/// Opens a file in its default app, or a folder in the file manager. Not from a UI's thread:
/// Windows' ShellExecuteEx runs the thread's message loop while it works, and with it whatever
/// the UI has waiting, in the middle of what it's doing.
pub fn open(path: &Path) -> Result<(), String> {
    // A missing file is an error, not a dialog from the system.
    path.metadata()
        .and_then(|_| open::that_detached(path))
        .map_err(|e| format!("Can't open {}: {e}", path.display()))
}

/// Opens a web or mail address in its default app. A UI has its own way (GPUI's `open_url`),
/// as this has `open`'s limit on threads.
fn open_url(url: &str) -> Result<(), String> {
    open::that_detached(url).map_err(|e| format!("Can't open {url}: {e}"))
}

/// Opens System Settings at Privacy & Security > Full Disk Access, where the user lets a
/// program into every folder: macOS has no way for a program to ask for that itself. Only on
/// macOS.
pub fn open_full_disk_access() -> Result<(), String> {
    if !cfg!(target_os = "macos") {
        return Err("Only macOS has Full Disk Access.".into());
    }
    open_url("x-apple.systempreferences:com.apple.preference.security?Privacy_AllFiles").map_err(
        |_| {
            "Couldn't open System Settings. Open it at Privacy & Security > Full Disk Access."
                .into()
        },
    )
}

/// Opens System Settings at Privacy & Security > Files & Folders, where the user lets a program
/// they said no to into removable disks after all. Only on macOS.
pub fn open_files_and_folders() -> Result<(), String> {
    if !cfg!(target_os = "macos") {
        return Err("Only macOS has these settings.".into());
    }
    open_url("x-apple.systempreferences:com.apple.preference.security?Privacy_FilesAndFolders")
        .map_err(|_| {
            "Couldn't open System Settings. Open it at Privacy & Security > Files & Folders.".into()
        })
}

/// Shows a file in Quick Look (`qlmanage -p`) on macOS. Other systems have no such preview, so
/// the file opens in its default app instead.
pub fn quick_look(path: &Path) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        command("qlmanage")
            .arg("-p")
            .arg(path)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .map_err(|e| format!("Can't start Quick Look: {e}"))?;
        Ok(())
    }
    #[cfg(not(target_os = "macos"))]
    open(path)
}

/// Opens the system's window about the file or folder at `path`: Finder's Get Info (through
/// AppleScript, so macOS asks once to let the app control Finder), Explorer's Properties, or
/// elsewhere the Properties of the file manager that answers the freedesktop FileManager1 call
/// (Nautilus, Dolphin, Nemo, Thunar…). `on_main` runs a function on the UI's main thread, which
/// Windows needs for its Properties sheet; it says why it couldn't.
pub fn show_properties(
    on_main: impl FnOnce(Box<dyn FnOnce() + Send>) -> Result<(), String>,
    path: &Path,
) -> Result<(), String> {
    let shown = path.display();
    #[cfg(target_os = "macos")]
    {
        let _ = on_main;
        let script = format!(
            "tell application \"Finder\"\nactivate\nopen information window of \
             (POSIX file \"{}\" as alias)\nend tell",
            applescript_text(&path.to_string_lossy())
        );
        let mut c = command("osascript");
        c.arg("-");
        let out = run_with_input(c, &script).map_err(|e| format!("Can't ask Finder: {e}"))?;
        if out.status.success() {
            return Ok(());
        }
        let err = String::from_utf8_lossy(&out.stderr);
        // -1743: the app isn't allowed to control Finder.
        if err.contains("-1743") {
            return Err(
                "Finder didn't allow Get Info. Turn it on in System Settings > Privacy & Security > Automation."
                    .into(),
            );
        }
        Err(format!(
            "Finder can't show Get Info for {shown}: {}",
            err.trim()
        ))
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows::Win32::UI::Shell::{SHOP_FILEPATH, SHObjectProperties};
        use windows::core::PCWSTR;
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        let (tx, rx) = std::sync::mpsc::channel();
        // On the main thread, which has the window's message loop and COM apartment; the sheet
        // stays open on its own after the call returns.
        on_main(Box::new(move || {
            // SAFETY: `wide` is a NUL-terminated path that lives until the call returns.
            let ok = unsafe {
                SHObjectProperties(None, SHOP_FILEPATH, PCWSTR(wide.as_ptr()), PCWSTR::null())
            };
            let _ = tx.send(ok.as_bool());
        }))
        .map_err(|e| format!("Can't show Properties: {e}"))?;
        match rx.recv() {
            Ok(true) => Ok(()),
            _ => Err(format!("Windows can't show Properties for {shown}.")),
        }
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let _ = on_main;
        let out = command("dbus-send")
            .args([
                "--session",
                "--print-reply",
                "--dest=org.freedesktop.FileManager1",
                "/org/freedesktop/FileManager1",
                "org.freedesktop.FileManager1.ShowItemProperties",
            ])
            .arg(format!("array:string:{}", file_uri(path)))
            .arg("string:")
            .output()
            .map_err(|e| format!("Can't ask the file manager (dbus-send): {e}"))?;
        if out.status.success() {
            Ok(())
        } else {
            Err(format!(
                "No file manager here shows Properties for {shown}: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            ))
        }
    }
}

/// Makes the picture at `path` (on the computer) the desktop picture: on every screen through
/// System Events on macOS (which asks once to let the app control it), with
/// `SystemParametersInfoW` on Windows, and GNOME's settings elsewhere (also read by Cinnamon and
/// Budgie, but not KDE's or others').
pub fn set_wallpaper(path: &Path) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        let script = format!(
            "tell application \"System Events\" to tell every desktop to set picture to \
             (POSIX file \"{}\")",
            applescript_text(&path.to_string_lossy())
        );
        let mut c = command("osascript");
        c.arg("-");
        let out = run_with_input(c, &script).map_err(|e| format!("Can't ask macOS: {e}"))?;
        if out.status.success() {
            return Ok(());
        }
        let err = String::from_utf8_lossy(&out.stderr);
        if err.contains("-1743") {
            return Err(
                "macOS didn't allow it. Turn on System Events for Ferry in System Settings > Privacy & Security > Automation."
                    .into(),
            );
        }
        Err(format!("Can't set the desktop picture: {}", err.trim()))
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows::Win32::UI::WindowsAndMessaging::{
            SPI_SETDESKWALLPAPER, SPIF_SENDCHANGE, SPIF_UPDATEINIFILE, SystemParametersInfoW,
        };
        let mut wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        // SAFETY: `wide` is a NUL-terminated path that lives until the call returns.
        unsafe {
            SystemParametersInfoW(
                SPI_SETDESKWALLPAPER,
                0,
                Some(wide.as_mut_ptr().cast()),
                SPIF_UPDATEINIFILE | SPIF_SENDCHANGE,
            )
        }
        .map_err(|e| format!("Windows can't set the desktop picture: {}", e.message()))
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let uri = file_uri(path);
        for key in ["picture-uri", "picture-uri-dark"] {
            let out = command("gsettings")
                .args(["set", "org.gnome.desktop.background", key, &uri])
                .output()
                .map_err(|e| format!("Can't set the desktop picture (gsettings): {e}"))?;
            // Before GNOME 42 there's no dark one.
            if !out.status.success() && key == "picture-uri" {
                return Err(format!(
                    "Can't set the desktop picture: {}",
                    String::from_utf8_lossy(&out.stderr).trim()
                ));
            }
        }
        Ok(())
    }
}

/// `path` as a file:// URI, with everything but letters, digits and `/-._~` escaped (commas
/// too, which dbus-send would take as a list).
#[cfg(any(all(unix, not(target_os = "macos")), test))]
pub(super) fn file_uri(path: &Path) -> String {
    use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
    const KEEP: &AsciiSet = &NON_ALPHANUMERIC
        .remove(b'/')
        .remove(b'-')
        .remove(b'.')
        .remove(b'_')
        .remove(b'~');
    format!(
        "file://{}",
        utf8_percent_encode(&path.to_string_lossy(), KEEP)
    )
}
