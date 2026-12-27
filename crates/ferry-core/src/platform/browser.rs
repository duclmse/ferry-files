//! Ferry as the app the computer opens folders with, instead of Finder or Explorer: Settings >
//! General. What was set before is kept in a file, and put back when it's turned off.
//!
//! - macOS: `NSFileViewer`, which other apps' Show in Finder goes by, and Launch Services' app
//!   for folders. Both send Ferry the file's or folder's address (`opened`). The Dock, the
//!   desktop and the open and save dialogs stay macOS's.
//! - Windows: the default verb of folders and drives in the user's own part of the registry.
//!   Programs that ask Explorer itself (most "Show in folder") still get Explorer.
//! - Linux: the default app for `inode/directory`. "Show in folder" goes to whatever answers the
//!   FileManager1 D-Bus call, which isn't Ferry.

use super::*;
use std::collections::BTreeMap;

/// Whether Ferry opens the computer's folders.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Browser {
    pub on: bool,
    /// Why this copy of Ferry can't be made it.
    pub cannot: Option<String>,
}

/// Asks the system, which can take a moment: not from a UI's thread.
pub fn default_browser() -> Browser {
    // A test never reads or changes the user's own setting.
    if TESTING {
        return Browser::default();
    }
    Browser {
        on: os::is_default(),
        cannot: std::env::current_exe()
            .map_err(|e| format!("Can't tell where Ferry is: {e}"))
            .and_then(|exe| fit(&exe))
            .err(),
    }
}

/// Makes Ferry the app folders open in, or puts back what it was. Not from a UI's thread.
pub fn set_default_browser(on: bool) -> Result<(), String> {
    if TESTING {
        return Err("Not in a test.".into());
    }
    if on {
        let exe = std::env::current_exe().map_err(|e| format!("Can't tell where Ferry is: {e}"))?;
        fit(&exe)?;
        let made = os::make_default(&exe);
        if made.is_err() {
            // Half set would be neither the one nor the other.
            let _ = os::undo();
        }
        made
    } else {
        os::undo()?;
        let _ = std::fs::remove_file(former_file());
        Ok(())
    }
}

/// Whether the program at `exe` can be the one folders open in: the built app, which stays where
/// it is, not a program run from cargo's folder.
fn fit(exe: &Path) -> Result<(), String> {
    let built = if cfg!(target_os = "macos") {
        // A bundle is what macOS knows an app by.
        exe.parent()
            .is_some_and(|d| d.ends_with("Contents/MacOS") && exe.ends_with("Ferry"))
    } else {
        exe.file_stem().is_some_and(|n| n == "Ferry")
    };
    if !built {
        return Err("Only the built Ferry app can be it, not a program run from its code.".into());
    }
    // macOS runs a downloaded app from a read-only copy until it's moved.
    if exe.to_string_lossy().contains("/AppTranslocation/") {
        return Err("Move Ferry to Applications first, then open it from there.".into());
    }
    Ok(())
}

/// What was set before Ferry, by the name of the setting.
fn former_file() -> PathBuf {
    dirs::data_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("ferry-files")
        .join("default-browser.json")
}

fn former() -> BTreeMap<String, String> {
    std::fs::read(former_file())
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

/// Keeps what was set, to put back. Settings that are Ferry's already are left out, so turning it
/// on twice doesn't lose the ones from before.
fn keep_former(now: &[(&str, Option<String>)], ours: &str) -> Result<(), String> {
    let kept = kept_former(former(), now, ours);
    let at = former_file();
    let text = serde_json::to_vec_pretty(&kept).map_err(|e| e.to_string())?;
    at.parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|()| std::fs::write(&at, text))
        .map_err(|e| format!("Can't save what opened folders before: {e}"))
}

fn kept_former(
    mut kept: BTreeMap<String, String>,
    now: &[(&str, Option<String>)],
    ours: &str,
) -> BTreeMap<String, String> {
    for (name, value) in now {
        match value {
            Some(v) if v.eq_ignore_ascii_case(ours) => {}
            Some(v) => {
                kept.insert(name.to_string(), v.clone());
            }
            None => {
                kept.remove(*name);
            }
        }
    }
    kept
}

/// The computer's path the system handed over to be shown: a `file://` address, or a path as it
/// is. None for any other address, or one of another computer's.
pub fn opened(address: &str) -> Option<PathBuf> {
    let Some(rest) = address.strip_prefix("file://") else {
        // Explorer's "%1" for a drive is `"D:\"`, whose last quote is read as part of the name.
        let path = Path::new(address.trim_end_matches('"'));
        return path.is_absolute().then(|| path.to_path_buf());
    };
    let path = rest.strip_prefix("localhost").unwrap_or(rest);
    if !path.starts_with('/') {
        return None;
    }
    let path = path.split(['?', '#']).next()?;
    let bytes: Vec<u8> = percent_encoding::percent_decode_str(path).collect();
    if bytes.contains(&0) {
        return None;
    }
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStringExt;
        Some(std::ffi::OsString::from_vec(bytes).into())
    }
    #[cfg(not(unix))]
    String::from_utf8(bytes).ok().map(|p| native(&p))
}

/// Whether a folder is shown as one thing, not gone into: an app, on the Mac.
pub fn is_package(path: &Path) -> bool {
    cfg!(target_os = "macos")
        && path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("app"))
}

#[cfg(target_os = "macos")]
#[allow(deprecated)] // Their replacements are AppKit's, and tell which app by where it is.
mod os {
    use super::*;
    use objc2_core_foundation::CFString;
    use objc2_core_services::{
        LSCopyDefaultRoleHandlerForContentType, LSRolesMask, LSSetDefaultRoleHandlerForContentType,
    };
    use objc2_foundation::{NSString, NSUserDefaults};

    const ID: &str = "dev.ferryfiles.desktop";
    const FINDER: &str = "com.apple.finder";
    const VIEWER: &str = "NSFileViewer";
    const FOLDER: &str = "public.folder";

    /// The user's setting for every app. Not NSUserDefaults', which has Ferry's own first.
    fn viewer() -> Option<String> {
        let out = command("defaults")
            .args(["read", "-g", VIEWER])
            .output()
            .ok()?;
        let id = String::from_utf8_lossy(&out.stdout).trim().to_string();
        (out.status.success() && !id.is_empty()).then_some(id)
    }

    fn set_viewer(id: Option<&str>) -> Result<(), String> {
        let mut c = command("defaults");
        match id {
            Some(id) => c.args(["write", "-g", VIEWER, "-string", id]),
            None => c.args(["delete", "-g", VIEWER]),
        };
        let out = c
            .output()
            .map_err(|e| format!("Can't change macOS's setting: {e}"))?;
        if out.status.success() {
            return Ok(());
        }
        Err(format!(
            "Can't change macOS's setting: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ))
    }

    fn handler() -> Option<String> {
        // SAFETY: it reads the string and gives one of its own, or none.
        unsafe {
            LSCopyDefaultRoleHandlerForContentType(
                &CFString::from_static_str(FOLDER),
                LSRolesMask::All,
            )
        }
        .map(|s| s.to_string())
    }

    fn set_handler(id: &str) -> Result<(), String> {
        // SAFETY: it only reads the two strings.
        let done = unsafe {
            LSSetDefaultRoleHandlerForContentType(
                &CFString::from_static_str(FOLDER),
                LSRolesMask::All,
                &CFString::from_str(id),
            )
        };
        match done {
            0 => Ok(()),
            e => Err(format!(
                "macOS didn't take the change of the app for folders (error {e})."
            )),
        }
    }

    fn ours(id: Option<String>) -> bool {
        id.is_some_and(|id| id.eq_ignore_ascii_case(ID))
    }

    /// Ferry's own Show in Finder goes by the same setting, and would come back to Ferry.
    fn own_viewer(finder: bool) {
        let (all, key) = (
            NSUserDefaults::standardUserDefaults(),
            NSString::from_str(VIEWER),
        );
        if finder {
            // SAFETY: a string is what the setting holds.
            unsafe { all.setObject_forKey(Some(&NSString::from_str(FINDER)), &key) };
        } else {
            all.removeObjectForKey(&key);
        }
    }

    pub fn is_default() -> bool {
        ours(viewer()) && ours(handler())
    }

    pub fn make_default(_: &Path) -> Result<(), String> {
        keep_former(&[(VIEWER, viewer()), (FOLDER, handler())], ID)?;
        own_viewer(true);
        set_viewer(Some(ID))?;
        set_handler(ID)
    }

    pub fn undo() -> Result<(), String> {
        let was = former();
        // One changed to another app since is left as it is.
        let viewed = if ours(viewer()) {
            set_viewer(was.get(VIEWER).map(String::as_str))
        } else {
            Ok(())
        };
        let handled = if ours(handler()) {
            set_handler(was.get(FOLDER).map_or(FINDER, String::as_str))
        } else {
            Ok(())
        };
        own_viewer(false);
        viewed.and(handled)
    }
}

#[cfg(windows)]
mod os {
    use super::*;
    use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, WIN32_ERROR};
    use windows::Win32::System::Registry::{
        HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ, RegDeleteKeyValueW, RegDeleteTreeW, RegGetValueW,
        RegSetKeyValueW,
    };
    use windows::Win32::UI::Shell::{SHCNE_ASSOCCHANGED, SHCNF_IDLIST, SHChangeNotify};
    use windows::core::{HSTRING, PCWSTR};

    const VERB: &str = "openinferry";
    /// The verbs of folders and drives, in the user's own classes.
    const SHELLS: [&str; 2] = [
        "Software\\Classes\\Directory\\shell",
        "Software\\Classes\\Drive\\shell",
    ];

    fn done(e: WIN32_ERROR) -> Result<(), String> {
        if e.is_ok() || e == ERROR_FILE_NOT_FOUND {
            return Ok(());
        }
        Err(format!(
            "Can't change Windows' setting: {}",
            e.to_hresult().message()
        ))
    }

    /// A key's default value.
    fn read(key: &str) -> Option<String> {
        let mut text = [0u16; 1024];
        let mut size = std::mem::size_of_val(&text) as u32;
        // SAFETY: at most `size` bytes are written to `text`, with a zero at the end.
        let got = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                &HSTRING::from(key),
                PCWSTR::null(),
                RRF_RT_REG_SZ,
                None,
                Some(text.as_mut_ptr().cast()),
                Some(&mut size),
            )
        };
        let len = text.iter().position(|&c| c == 0).unwrap_or(text.len());
        (got.is_ok() && len > 0).then(|| String::from_utf16_lossy(&text[..len]))
    }

    fn write(key: &str, value: &str) -> Result<(), String> {
        let wide: Vec<u16> = value.encode_utf16().chain(Some(0)).collect();
        // SAFETY: `wide` holds that many bytes, and is only read.
        done(unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                &HSTRING::from(key),
                PCWSTR::null(),
                REG_SZ.0,
                Some(wide.as_ptr().cast()),
                std::mem::size_of_val(&wide[..]) as u32,
            )
        })
    }

    fn runs(exe: &Path) -> String {
        format!("\"{}\" \"%1\"", exe.display())
    }

    /// Explorer reads the verbs again.
    fn tell() {
        // SAFETY: this event takes no items.
        unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None) };
    }

    pub fn is_default() -> bool {
        // Another copy of Ferry's isn't this one: turning it on takes it over.
        let here = std::env::current_exe().map(|e| runs(&e)).ok();
        SHELLS.iter().all(|s| {
            read(s).as_deref() == Some(VERB) && read(&format!("{s}\\{VERB}\\command")) == here
        })
    }

    pub fn make_default(exe: &Path) -> Result<(), String> {
        keep_former(&SHELLS.map(|s| (s, read(s))), VERB)?;
        for s in SHELLS {
            // The verb before the default that names it: a default without one opens nothing.
            write(&format!("{s}\\{VERB}"), "Open in Ferry")?;
            write(&format!("{s}\\{VERB}\\command"), &runs(exe))?;
            write(s, VERB)?;
        }
        tell();
        Ok(())
    }

    pub fn undo() -> Result<(), String> {
        let was = former();
        let mut all = Ok(());
        for s in SHELLS {
            let back = if read(s).as_deref() != Some(VERB) {
                Ok(())
            } else if let Some(v) = was.get(s) {
                write(s, v)
            } else {
                // SAFETY: it only reads the key's name.
                done(unsafe {
                    RegDeleteKeyValueW(HKEY_CURRENT_USER, &HSTRING::from(s), PCWSTR::null())
                })
            };
            // The verb stays while it's still the default, or folders would open nothing.
            let gone = back.and_then(|()| {
                // SAFETY: as above.
                done(unsafe {
                    RegDeleteTreeW(HKEY_CURRENT_USER, &HSTRING::from(format!("{s}\\{VERB}")))
                })
            });
            all = all.and(gone);
        }
        tell();
        all
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
mod os {
    use super::*;

    /// An entry of its own, not the installed one's, which a package may own.
    const ENTRY: &str = "dev.ferryfiles.folders.desktop";
    const FOLDER: &str = "inode/directory";

    fn entry() -> Result<PathBuf, String> {
        dirs::data_dir()
            .map(|d| d.join("applications").join(ENTRY))
            .ok_or_else(|| "There's no home folder.".into())
    }

    fn xdg(args: &[&str]) -> Result<String, String> {
        let out = command("xdg-mime")
            .args(args)
            .output()
            .map_err(|e| format!("Can't run xdg-mime (install xdg-utils): {e}"))?;
        if !out.status.success() {
            return Err(format!(
                "xdg-mime couldn't do it: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            ));
        }
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
    }

    fn now() -> Result<Option<String>, String> {
        xdg(&["query", "default", FOLDER]).map(|s| (!s.is_empty()).then_some(s))
    }

    pub fn is_default() -> bool {
        let here = std::env::current_exe().map(|e| desktop_entry(&e)).ok();
        now().is_ok_and(|n| n.as_deref() == Some(ENTRY))
            && entry()
                .ok()
                .and_then(|at| std::fs::read_to_string(at).ok())
                .is_some_and(|text| Some(text) == here)
    }

    pub fn make_default(exe: &Path) -> Result<(), String> {
        keep_former(&[(FOLDER, now()?)], ENTRY)?;
        let at = entry()?;
        at.parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| std::fs::write(&at, desktop_entry(exe)))
            .map_err(|e| format!("Can't write {}: {e}", at.display()))?;
        xdg(&["default", ENTRY, FOLDER])?;
        // xdg-mime can end well and change nothing, on a desktop it doesn't know.
        match now()?.as_deref() {
            Some(ENTRY) => Ok(()),
            _ => Err(
                "The desktop didn't take the change. Set the app for folders in its settings."
                    .into(),
            ),
        }
    }

    pub fn undo() -> Result<(), String> {
        if now()?.as_deref() == Some(ENTRY)
            && let Some(was) = former().get(FOLDER)
        {
            xdg(&["default", was, FOLDER])?;
        }
        // Without its entry the setting names no app, and the desktop picks its own.
        match std::fs::remove_file(entry()?) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                Err(format!("Can't remove Ferry's desktop entry: {e}"))
            }
            _ => Ok(()),
        }
    }
}

/// The desktop entry that opens a folder in the Ferry at `exe`.
#[cfg(any(all(unix, not(target_os = "macos")), test))]
fn desktop_entry(exe: &Path) -> String {
    let mut quoted = String::new();
    for c in exe.to_string_lossy().chars() {
        match c {
            // Escaped for the quotes, then the backslash again for the file's own strings.
            '"' | '`' | '$' => quoted.extend(['\\', '\\', c]),
            '\\' => quoted.push_str("\\\\\\\\"),
            '%' => quoted.push_str("%%"),
            c => quoted.push(c),
        }
    }
    format!(
        "[Desktop Entry]\nType=Application\nName=Ferry\nExec=\"{quoted}\" %f\nIcon=ferry-ui\n\
         StartupWMClass=ferry-ui\nMimeType=inode/directory;\nNoDisplay=true\nTerminal=false\n"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(unix)]
    fn an_address_handed_over_is_a_path() {
        for (address, path) in [
            ("file:///tmp/a%20file.txt", "/tmp/a file.txt"),
            ("file:///tmp/50%25%23.txt", "/tmp/50%#.txt"),
            ("file:///tmp/%C3%A9/", "/tmp/é/"),
            ("file://localhost/tmp/a", "/tmp/a"),
            ("/tmp/a b", "/tmp/a b"),
        ] {
            assert_eq!(opened(address).as_deref(), Some(Path::new(path)));
        }
        for address in [
            "https://example.com/a",
            "file://server/share",
            "file:///tmp/a%00b",
            "tmp/a",
            "",
        ] {
            assert_eq!(opened(address), None, "{address}");
        }
    }

    #[test]
    fn what_was_set_before_is_kept_once() {
        let kept = kept_former(
            BTreeMap::new(),
            &[
                ("viewer", None),
                ("folder", Some("com.apple.finder".into())),
            ],
            "ferry",
        );
        assert_eq!(kept.get("folder").unwrap(), "com.apple.finder");
        assert!(!kept.contains_key("viewer"));
        // Turned on again: Ferry's own doesn't go over it.
        let again = kept_former(
            kept.clone(),
            &[
                ("viewer", Some("Ferry".into())),
                ("folder", Some("ferry".into())),
            ],
            "ferry",
        );
        assert_eq!(again, kept);
        // Another app was chosen in between.
        let other = kept_former(kept, &[("folder", Some("fork".into()))], "ferry");
        assert_eq!(other.get("folder").unwrap(), "fork");
    }

    #[test]
    fn only_the_built_app_can_be_it() {
        assert!(fit(Path::new("/src/target/debug/ferry-ui")).is_err());
        if cfg!(target_os = "macos") {
            assert!(fit(Path::new("/Applications/Ferry.app/Contents/MacOS/Ferry")).is_ok());
            assert!(fit(Path::new("/Applications/Ferry")).is_err());
            assert!(
                fit(Path::new(
                    "/private/var/folders/x/AppTranslocation/1/d/Ferry.app/Contents/MacOS/Ferry"
                ))
                .is_err()
            );
        } else {
            assert!(fit(Path::new("/opt/Ferry/Ferry")).is_ok());
        }
    }

    #[test]
    fn a_desktop_entry_quotes_the_program() {
        let e = desktop_entry(Path::new("/opt/my apps/50%$x/Ferry"));
        assert!(
            e.contains("Exec=\"/opt/my apps/50%%\\\\$x/Ferry\" %f\n"),
            "{e}"
        );
        assert!(e.contains("MimeType=inode/directory;\n"));
    }
}
