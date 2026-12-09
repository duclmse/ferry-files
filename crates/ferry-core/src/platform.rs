//! What differs between macOS, Windows and Linux, kept in one place: the app's folders, opening
//! files, disks (listing, free space, ejecting) and how the computer's paths map to the app's.
//!
//! The app's paths are "/a/b" on every system. On Windows the top folder "/" holds the drives,
//! so "/C:/Users" is `C:\Users`; `native` and `app_path` convert between the two.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::Command;

/// What the app calls the computer it runs on, in sentences ("Backups are kept on the Mac").
pub const COMPUTER: &str = if cfg!(target_os = "macos") {
    "Mac"
} else if cfg!(windows) {
    "PC"
} else {
    "computer"
};

/// The system's file manager, by name ("Show in Finder").
pub const FILE_MANAGER: &str = if cfg!(target_os = "macos") {
    "Finder"
} else if cfg!(windows) {
    "File Explorer"
} else {
    "Files"
};

/// Where the web view reaches the app's `ferry` scheme: Windows' web view (WebView2) only loads
/// it over http, at `http://ferry.localhost/`. The page's `os::served` does the same.
pub const SCHEME_ORIGIN: &str = if cfg!(windows) {
    "http://ferry.localhost"
} else {
    "ferry://localhost"
};

/// A command that runs without flashing a console window on Windows.
pub fn command(program: impl AsRef<OsStr>) -> Command {
    #[allow(unused_mut)]
    let mut c = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        c.creation_flags(CREATE_NO_WINDOW);
    }
    c
}

/// Why no iPhone can be found: Apple's usbmuxd (built into macOS) isn't there.
pub const IPHONE_HINT: &str = if cfg!(target_os = "macos") {
    "Can't reach the Mac's iPhone service (usbmuxd)."
} else if cfg!(windows) {
    "For an iPhone, install Apple Devices from the Microsoft Store (or iTunes)."
} else {
    "For an iPhone, install and start usbmuxd (e.g. sudo apt install usbmuxd)."
};

/// How to install adb, as a sentence.
pub const ADB_INSTALL: &str = if cfg!(target_os = "macos") {
    "Install it with: brew install --cask android-platform-tools"
} else if cfg!(windows) {
    "Install it with: winget install Google.PlatformTools"
} else {
    "Install it with your package manager (adb on Debian and Ubuntu, android-tools on Fedora and Arch)."
};

/// Where backups of replaced and deleted files go. On macOS it's the folder yomi-files.py uses
/// too, so backups from both are in one place. Elsewhere it's with the app's data rather than
/// its cache, since a cache may be cleared by the system.
pub fn backup_dir() -> PathBuf {
    if cfg!(target_os = "macos") {
        dirs::home_dir()
            .unwrap_or_else(std::env::temp_dir)
            .join("Library/Caches/ferry-files/backups")
    } else {
        dirs::data_local_dir()
            .unwrap_or_else(std::env::temp_dir)
            .join("ferry-files")
            .join("backups")
    }
}

/// Extension database drivers (`ferry-db-*` executables, Settings > Databases).
pub fn db_ext_dir() -> PathBuf {
    dirs::data_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("ferry-files")
        .join("db-drivers")
}

/// The SQL scripts folders made for database connections (each can be given any folder instead).
pub fn sql_dir() -> PathBuf {
    dirs::data_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("ferry-files")
        .join("sql")
}

/// Where the user's Lua scripts are (Run script… in the context menu): with the app's data.
pub fn scripts_dir() -> PathBuf {
    dirs::data_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("ferry-files")
        .join("scripts")
}

/// Where the settings, index and logs of the fsd service Ferry installs are: with the app's
/// local data, since an index is big and made again from the files.
pub fn fsd_dir() -> PathBuf {
    dirs::data_local_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("ferry-files")
        .join("fsd")
}

/// Folders the system keeps background programs such as fsd out of until they're let in: on
/// macOS, Desktop, Documents and Downloads, which need Full Disk Access (or a prompt fsd can't
/// show). The computer's paths.
pub fn protected_dirs() -> Vec<PathBuf> {
    if !cfg!(target_os = "macos") {
        return vec![];
    }
    let home = dirs::home_dir().unwrap_or_default();
    ["Desktop", "Documents", "Downloads"]
        .map(|d| home.join(d))
        .into()
}

/// A place a service can start `exe` from each time, since it's registered by its path.
///
/// On macOS that's Ferry's own copy in `fsd_dir()`, which only installing again replaces. macOS
/// lets a program into folders by its exact build (fsd isn't signed with a certificate), so the
/// service can't run fsd from where it's built or updated: each `cargo tauri dev`, or an update
/// of the app, would have macOS ask about every folder again and forget its Full Disk Access.
/// A Mac app opened from a disk image, or moved aside by macOS because it came from the
/// internet, has to be moved to Applications first, since that's where it would be updated.
///
/// An AppImage's programs are only there while it runs, so on Linux one from inside it is
/// copied too.
pub fn lasting_exe(exe: &Path) -> Result<PathBuf, String> {
    if cfg!(target_os = "macos") {
        let s = exe.to_string_lossy();
        if s.starts_with("/Volumes/") || s.contains("/AppTranslocation/") {
            return Err("Ferry Files is running from a disk image or a temporary folder, where Ferry Service can't be found later. Move it to Applications, open it from there and install again.".into());
        }
        return copy_for_service(exe);
    }
    if cfg!(target_os = "linux") {
        if let Some(mount) =
            std::env::var_os("APPDIR").filter(|_| std::env::var_os("APPIMAGE").is_some())
        {
            if exe.starts_with(&mount) {
                return copy_for_service(exe);
            }
        }
    }
    Ok(exe.to_path_buf())
}

/// `exe` copied to `fsd_dir()` as ferry-fsd, unless the copy there is the same already: a copy
/// of the same build keeps what macOS has let it into.
fn copy_for_service(exe: &Path) -> Result<PathBuf, String> {
    let dir = fsd_dir();
    let to = dir.join(format!("ferry-fsd{}", std::env::consts::EXE_SUFFIX));
    if exe == to {
        return Ok(to);
    }
    let cant = |p: &Path, e: std::io::Error| format!("Can't read {}: {e}", p.display());
    if to.is_file() && crate::transfer::same_files(exe, &to).map_err(|e| cant(exe, e))? {
        return Ok(to);
    }
    std::fs::create_dir_all(&dir).map_err(|e| format!("Can't create {}: {e}", dir.display()))?;
    // Into a new file and then over the old one, which a running fsd may be using.
    let new = to.with_extension("new");
    std::fs::copy(exe, &new)
        .and_then(|_| std::fs::rename(&new, &to))
        .map_err(|e| format!("Can't copy Ferry Service to {}: {e}", dir.display()))?;
    Ok(to)
}

/// Runs a program that changes the system's services, and gives what it wrote to stderr when it
/// fails. On Windows services belong to the whole PC, so it runs with an administrator's
/// permission (Windows asks); elsewhere it runs as the user.
pub fn run_for_service(program: &Path, args: &[String]) -> Result<(), String> {
    #[cfg(windows)]
    {
        // Start-Process -Verb RunAs can't capture the output, so cmd sends stderr to a file.
        let err_file = std::env::temp_dir().join(format!("ferry-fsd-{}.txt", std::process::id()));
        let mut line = format!("\"{}\"", program.display());
        for a in args {
            line.push_str(&format!(" \"{a}\""));
        }
        line.push_str(&format!(" 2> \"{}\"", err_file.display()));
        let ps = |s: &str| format!("'{}'", s.replace('\'', "''"));
        let script = format!(
            "$p = Start-Process -FilePath 'cmd.exe' -ArgumentList {} -Verb RunAs -WindowStyle Hidden -Wait -PassThru; exit $p.ExitCode",
            ps(&format!("/c \"{line}\""))
        );
        let out = command("powershell")
            .args(["-NoProfile", "-NonInteractive", "-Command", &script])
            .output()
            .map_err(|e| format!("Can't run PowerShell: {e}"))?;
        let written = std::fs::read_to_string(&err_file).unwrap_or_default();
        let _ = std::fs::remove_file(&err_file);
        if out.status.success() {
            return Ok(());
        }
        let ps_err = String::from_utf8_lossy(&out.stderr);
        if ps_err.contains("canceled") || ps_err.contains("cancelled") {
            return Err(
                "Windows didn't get an administrator's permission, so nothing changed.".into(),
            );
        }
        let said = if written.trim().is_empty() {
            ps_err.trim().to_string()
        } else {
            written.trim().to_string()
        };
        Err(if said.is_empty() {
            format!("it stopped with code {}", out.status.code().unwrap_or(-1))
        } else {
            said
        })
    }
    #[cfg(not(windows))]
    {
        let out = command(program)
            .args(args)
            .output()
            .map_err(|e| format!("Can't run {}: {e}", program.display()))?;
        if out.status.success() {
            return Ok(());
        }
        let said = String::from_utf8_lossy(&out.stderr).trim().to_string();
        Err(if said.is_empty() {
            format!("it stopped with code {}", out.status.code().unwrap_or(-1))
        } else {
            said
        })
    }
}

/// The thumbnail Windows shows for the file in Explorer (pictures, videos, PDFs, documents and
/// whatever else has a thumbnail handler), about `px` on its longest side. None when there's
/// none: Windows' generic icons aren't used. It comes from Windows' thumbnail cache (the
/// thumbcache_*.db files Explorer keeps) when the file is in it, in 3-10 ms; else Windows makes
/// it with the file's thumbnail handler and keeps it there (about 60 ms for a 1920×1200 JPEG).
/// Ferry keeps its own copy too (`preview::thumbs`), so either happens once a file.
#[cfg(windows)]
pub fn system_thumb(path: &Path, px: u32) -> Option<image::DynamicImage> {
    let path = path.to_path_buf();
    // Thumbnail handlers expect a single-threaded COM apartment, which the caller's thread may
    // not be in (or may be in the other kind), so this runs on a thread of its own.
    std::thread::spawn(move || {
        use windows::Win32::System::Com::{
            CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED,
        };
        let inited = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok();
        let img = unsafe { shell_thumb(&path, px) };
        if inited {
            unsafe { CoUninitialize() };
        }
        img
    })
    .join()
    .ok()
    .flatten()
}

#[cfg(windows)]
unsafe fn shell_thumb(path: &Path, px: u32) -> Option<image::DynamicImage> {
    use windows::core::{HSTRING, PCWSTR};
    use windows::Win32::Foundation::SIZE;
    use windows::Win32::Graphics::Gdi::{
        CreateCompatibleDC, DeleteDC, DeleteObject, GetDIBits, GetObjectW, BITMAP, BITMAPINFO,
        BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS,
    };
    use windows::Win32::UI::Shell::{
        IShellItemImageFactory, SHCreateItemFromParsingName, SIIGBF_BIGGERSIZEOK,
        SIIGBF_THUMBNAILONLY,
    };
    let wide = HSTRING::from(path.as_os_str());
    let f: IShellItemImageFactory =
        unsafe { SHCreateItemFromParsingName(PCWSTR(wide.as_ptr()), None) }.ok()?;
    let side = px as i32;
    let hbm = unsafe {
        f.GetImage(
            SIZE { cx: side, cy: side },
            SIIGBF_THUMBNAILONLY | SIIGBF_BIGGERSIZEOK,
        )
    }
    .ok()?;
    let read = || -> Option<image::DynamicImage> {
        let mut bm = BITMAP::default();
        let got = unsafe {
            GetObjectW(
                hbm.into(),
                std::mem::size_of::<BITMAP>() as i32,
                Some((&mut bm as *mut BITMAP).cast()),
            )
        };
        if got == 0 || bm.bmWidth <= 0 || bm.bmHeight == 0 {
            return None;
        }
        let (w, h) = (bm.bmWidth as u32, bm.bmHeight.unsigned_abs());
        // Asked for top-down rows (a negative height) of 32-bit BGRA.
        let mut info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w as i32,
                biHeight: -(h as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut px = vec![0u8; w as usize * h as usize * 4];
        let dc = unsafe { CreateCompatibleDC(None) };
        let lines = unsafe {
            GetDIBits(
                dc,
                hbm,
                0,
                h,
                Some(px.as_mut_ptr().cast()),
                &mut info,
                DIB_RGB_COLORS,
            )
        };
        let _ = unsafe { DeleteDC(dc) };
        if lines != h as i32 {
            return None;
        }
        // No alpha at all means an opaque picture; otherwise the colours are premultiplied.
        let opaque = px.chunks_exact(4).all(|p| p[3] == 0);
        for p in px.chunks_exact_mut(4) {
            p.swap(0, 2);
            if opaque {
                p[3] = 255;
            } else if p[3] > 0 && p[3] < 255 {
                let a = p[3] as u32;
                for c in &mut p[..3] {
                    *c = (*c as u32 * 255 / a).min(255) as u8;
                }
            }
        }
        image::RgbaImage::from_raw(w, h, px).map(image::DynamicImage::ImageRgba8)
    };
    let img = read();
    let _ = unsafe { DeleteObject(hbm.into()) };
    img
}

/// Whether the computer can make thumbnails of its own files of any type (`system_thumb`).
pub const SYSTEM_THUMBS: bool = cfg!(windows);

/// A shared library's file name as the system names it, by its base name and major version:
/// `avutil-60.dll` on Windows, `libavutil.60.dylib` on macOS, `libavutil.so.60` elsewhere.
pub fn shared_library(base: &str, major: u32) -> String {
    if cfg!(windows) {
        format!("{base}-{major}.dll")
    } else if cfg!(target_os = "macos") {
        format!("lib{base}.{major}.dylib")
    } else {
        format!("lib{base}.so.{major}")
    }
}

/// The computer's path for an app path.
pub fn native(path: &str) -> PathBuf {
    #[cfg(windows)]
    {
        // "//nas/Photos/a" is the network share's \\nas\Photos\a.
        if let Some(unc) = path
            .strip_prefix("//")
            .filter(|p| !p.is_empty() && !p.starts_with('/'))
        {
            return PathBuf::from(format!(r"\\{}", unc.replace('/', "\\")));
        }
        // "/C:/Users/me" is C:\Users\me, and "/C:" is the drive's top folder, C:\.
        let mut s = path.trim_start_matches('/').replace('/', "\\");
        if s.len() == 2 && s.ends_with(':') {
            s.push('\\');
        }
        PathBuf::from(s)
    }
    #[cfg(not(windows))]
    PathBuf::from(path)
}

/// An app path of the computer's as the computer writes it, for showing: "C:\Users\me" for
/// "/C:/Users/me" on Windows, the same elsewhere. A path under a folder ("a/b") too.
pub fn shown(path: &str) -> String {
    let s = native(path).display().to_string();
    if s.is_empty() {
        path.to_string()
    } else {
        s
    }
}

/// A path typed for the computer with its shorthand filled in, as an app path when it's then a
/// whole path: `~` (the home folder) on every system, and environment variables as the system
/// writes them, `%NAME%` on Windows and `$NAME` or `${NAME}` elsewhere. Variables that aren't
/// set stay as typed.
pub fn expand(text: &str) -> String {
    expand_with(text, cfg!(windows), dirs::home_dir().as_deref(), |name| {
        std::env::var_os(name).map(|v| v.to_string_lossy().into_owned())
    })
}

fn expand_with(
    text: &str,
    windows: bool,
    home: Option<&Path>,
    var: impl Fn(&str) -> Option<String>,
) -> String {
    let mut out = match (text.strip_prefix('~'), home) {
        (Some(rest), Some(home)) if rest.is_empty() || rest.starts_with(['/', '\\']) => {
            format!("{}{rest}", home.display())
        }
        _ => text.to_string(),
    };
    out = if windows {
        windows_vars(&out, &var)
    } else {
        unix_vars(&out, &var)
    };
    let whole = if windows {
        let b = out.as_bytes();
        (b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':') || out.starts_with(r"\\")
    } else {
        out.starts_with('/')
    };
    if !whole {
        return if windows { out.replace('\\', "/") } else { out };
    }
    if windows {
        // As `app_path` has it on Windows, written out here so it's tested on every system.
        if let Some(unc) = out.strip_prefix(r"\\") {
            return format!("//{}", unc.replace('\\', "/").trim_end_matches('/'));
        }
        let p = out.replace('\\', "/");
        return format!("/{}", p.trim_end_matches('/'));
    }
    out
}

/// `%NAME%` replaced by the variable's value, when it's set.
fn windows_vars(s: &str, var: &impl Fn(&str) -> Option<String>) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(at) = rest.find('%') {
        out.push_str(&rest[..at]);
        let after = &rest[at + 1..];
        match after.find('%').map(|end| (&after[..end], end)) {
            Some((name, end)) if !name.is_empty() => match var(name) {
                Some(v) => {
                    out.push_str(&v);
                    rest = &after[end + 1..];
                }
                None => {
                    out.push('%');
                    rest = after;
                }
            },
            _ => {
                out.push('%');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// `$NAME` and `${NAME}` replaced by the variable's value, when it's set.
fn unix_vars(s: &str, var: &impl Fn(&str) -> Option<String>) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(at) = rest.find('$') {
        out.push_str(&rest[..at]);
        let after = &rest[at + 1..];
        let (name, len) = match after.strip_prefix('{') {
            Some(b) => match b.find('}') {
                Some(end) => (&b[..end], end + 2),
                None => ("", 0),
            },
            None => {
                let end = after
                    .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                    .unwrap_or(after.len());
                (&after[..end], end)
            }
        };
        match (!name.is_empty()).then(|| var(name)).flatten() {
            Some(v) => {
                out.push_str(&v);
                rest = &after[len..];
            }
            None => {
                out.push('$');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// The app path for a path on the computer (an absolute one).
pub fn app_path(path: &Path) -> String {
    #[cfg(windows)]
    {
        let s = path.to_string_lossy();
        // A network share, \\nas\Photos (or `canonicalize`'s \\?\UNC\nas\Photos), is "//nas/Photos".
        if let Some(unc) = s
            .strip_prefix(r"\\?\UNC\")
            .or_else(|| s.strip_prefix(r"\\").filter(|r| !r.starts_with(['?', '.'])))
        {
            return format!("//{}", unc.replace('\\', "/").trim_end_matches('/'));
        }
        // `canonicalize` gives \\?\C:\..., which is still C:\...
        let s = s.strip_prefix(r"\\?\").unwrap_or(&s).replace('\\', "/");
        format!("/{}", s.trim_end_matches('/'))
    }
    #[cfg(not(windows))]
    path.display().to_string()
}

/// Opens a file in its default app, or a folder in the file manager.
pub fn open(path: &Path) -> Result<(), String> {
    // As Tauri's opener plugin did: a missing file is an error, not a dialog from the system.
    path.metadata()
        .and_then(|_| open::that_detached(path))
        .map_err(|e| format!("Can't open {}: {e}", path.display()))
}

/// Opens a web or mail address in its default app.
pub fn open_url(url: &str) -> Result<(), String> {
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
        use windows::core::PCWSTR;
        use windows::Win32::UI::Shell::{SHObjectProperties, SHOP_FILEPATH};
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
            SystemParametersInfoW, SPIF_SENDCHANGE, SPIF_UPDATEINIFILE, SPI_SETDESKWALLPAPER,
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
fn file_uri(path: &Path) -> String {
    use percent_encoding::{utf8_percent_encode, AsciiSet, NON_ALPHANUMERIC};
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

/// Follows disks and shares being mounted and unmounted: `changed` runs, on a thread of its own,
/// after each. macOS tells when /Volumes changes (kqueue), Linux when the mount table does (poll
/// on /proc/self/mountinfo); on Windows the drive letters in use are compared every 2 s, a call
/// that asks no drive anything. False where that can't be followed.
pub fn watch_mounts(changed: impl Fn() + Send + 'static) -> bool {
    #[cfg(target_os = "macos")]
    {
        let Ok(dir) = std::ffi::CString::new("/Volumes") else {
            return false;
        };
        // SAFETY: plain system calls on descriptors opened here; the event is filled in before use.
        unsafe {
            let fd = libc::open(dir.as_ptr(), libc::O_EVTONLY);
            if fd < 0 {
                return false;
            }
            let kq = libc::kqueue();
            if kq < 0 {
                libc::close(fd);
                return false;
            }
            let mut ev: libc::kevent = std::mem::zeroed();
            ev.ident = fd as usize;
            ev.filter = libc::EVFILT_VNODE;
            ev.flags = libc::EV_ADD | libc::EV_CLEAR;
            ev.fflags = libc::NOTE_WRITE;
            if libc::kevent(kq, &ev, 1, std::ptr::null_mut(), 0, std::ptr::null()) < 0 {
                libc::close(kq);
                libc::close(fd);
                return false;
            }
            std::thread::Builder::new()
                .name("mount-watch".into())
                .spawn(move || loop {
                    let mut got: libc::kevent = std::mem::zeroed();
                    let n = libc::kevent(kq, std::ptr::null(), 0, &mut got, 1, std::ptr::null());
                    if n > 0 {
                        changed();
                    } else if n < 0
                        && std::io::Error::last_os_error().kind() != std::io::ErrorKind::Interrupted
                    {
                        break;
                    }
                })
                .is_ok()
        }
    }
    #[cfg(target_os = "linux")]
    {
        use std::os::fd::AsRawFd;
        let Ok(table) = std::fs::File::open("/proc/self/mountinfo") else {
            return false;
        };
        std::thread::Builder::new()
            .name("mount-watch".into())
            .spawn(move || loop {
                let mut p = libc::pollfd {
                    fd: table.as_raw_fd(),
                    events: libc::POLLPRI,
                    revents: 0,
                };
                // SAFETY: one pollfd for a file this thread keeps open.
                let n = unsafe { libc::poll(&mut p, 1, -1) };
                if n > 0 && p.revents & (libc::POLLPRI | libc::POLLERR) != 0 {
                    changed();
                } else if n < 0
                    && std::io::Error::last_os_error().kind() != std::io::ErrorKind::Interrupted
                {
                    break;
                }
            })
            .is_ok()
    }
    #[cfg(windows)]
    {
        use windows::Win32::Storage::FileSystem::GetLogicalDrives;
        std::thread::Builder::new()
            .name("mount-watch".into())
            .spawn(move || {
                let mut last = unsafe { GetLogicalDrives() };
                loop {
                    std::thread::sleep(std::time::Duration::from_secs(2));
                    let now = unsafe { GetLogicalDrives() };
                    if now != last {
                        last = now;
                        changed();
                    }
                }
            })
            .is_ok()
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
    {
        let _ = changed;
        false
    }
}

/// The disks, as (name, app path), in the order of their paths (drive letters on Windows). On
/// Windows every drive, C: too; elsewhere those other than the one the system is on (USB drives,
/// SD cards, disk images). Network shares aren't disks: they're under Servers, with Unmount.
pub fn drives() -> Vec<(String, String)> {
    let mut out = drives_here();
    let net: Vec<String> = net_mounted().into_iter().map(|(_, at)| at).collect();
    out.retain(|(_, at)| !net.contains(at));
    out.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(&b.0)));
    out
}

/// The drives, "C:" and so on, on Windows; nothing elsewhere. The letters in use come from
/// GetLogicalDrives, where each of the 26 was tried in turn. Only a removable or optical drive is
/// looked into, to leave out a card reader or disc drive with nothing in it; a network drive
/// isn't, as one that's not connected held the listing up for seconds (it fails when opened).
pub fn drive_letters() -> Vec<String> {
    #[cfg(windows)]
    {
        use windows::Win32::Storage::FileSystem::{GetDriveTypeW, GetLogicalDrives};
        // GetDriveTypeW's documented return values.
        const DRIVE_NO_ROOT_DIR: u32 = 1;
        const DRIVE_REMOVABLE: u32 = 2;
        const DRIVE_CDROM: u32 = 5;
        let used = unsafe { GetLogicalDrives() };
        (0..26u8)
            .filter(|i| used & (1 << i) != 0)
            .map(|i| format!("{}:", (b'A' + i) as char))
            .filter(|d| {
                let root: Vec<u16> = format!("{d}\\").encode_utf16().chain([0]).collect();
                match unsafe { GetDriveTypeW(windows::core::PCWSTR(root.as_ptr())) } {
                    DRIVE_NO_ROOT_DIR => false,
                    DRIVE_REMOVABLE | DRIVE_CDROM => Path::new(&format!("{d}\\")).is_dir(),
                    _ => true,
                }
            })
            .collect()
    }
    #[cfg(not(windows))]
    {
        vec![]
    }
}

/// Every drive of this PC's own, as native paths ("C:\\"), for fsd to index by default: the
/// disks, inside it or on USB, and removable drives. Network and optical drives are left out.
/// One that's away is offline to fsd, not an error, and caught up when it's back. Only on
/// Windows; empty elsewhere.
pub fn fixed_drives() -> Vec<PathBuf> {
    #[cfg(windows)]
    {
        use windows::Win32::Storage::FileSystem::GetDriveTypeW;
        // GetDriveTypeW's documented return values for a removable drive and a fixed disk.
        const DRIVE_REMOVABLE: u32 = 2;
        const DRIVE_FIXED: u32 = 3;
        (b'A'..=b'Z')
            .map(|c| format!("{}:", c as char))
            .filter(|d| {
                let root: Vec<u16> = format!("{d}\\").encode_utf16().chain([0]).collect();
                let kind = unsafe { GetDriveTypeW(windows::core::PCWSTR(root.as_ptr())) };
                kind == DRIVE_FIXED || kind == DRIVE_REMOVABLE
            })
            .map(|d| PathBuf::from(format!("{d}\\")))
            .collect()
    }
    #[cfg(not(windows))]
    {
        vec![]
    }
}

/// Whether the disk at app path `path` (one of `drives()`) can be ejected: on Windows a
/// removable or optical drive, or a disk on USB, FireWire or an SD card reader (not one inside
/// the computer); elsewhere every disk `drives()` lists.
pub fn ejectable(path: &str) -> bool {
    if !is_drive(path) {
        return false;
    }
    #[cfg(windows)]
    {
        external_drive(path.trim_start_matches('/'))
    }
    #[cfg(not(windows))]
    {
        true
    }
}

/// Whether drive `d` ("E:") can be taken out: GetDriveTypeW says removable or optical, or the
/// disk's bus (IOCTL_STORAGE_QUERY_PROPERTY) is USB, FireWire, SD or MMC.
#[cfg(windows)]
fn external_drive(d: &str) -> bool {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::Storage::FileSystem::{
        BusType1394, BusTypeMmc, BusTypeSd, BusTypeUsb, CreateFileW, GetDriveTypeW,
        FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
    };
    use windows::Win32::System::Ioctl::{
        PropertyStandardQuery, StorageDeviceProperty, IOCTL_STORAGE_QUERY_PROPERTY,
        STORAGE_DEVICE_DESCRIPTOR, STORAGE_PROPERTY_QUERY,
    };
    use windows::Win32::System::IO::DeviceIoControl;
    // GetDriveTypeW's documented return values.
    const DRIVE_REMOVABLE: u32 = 2;
    const DRIVE_CDROM: u32 = 5;
    let root: Vec<u16> = format!("{d}\\").encode_utf16().chain([0]).collect();
    let kind = unsafe { GetDriveTypeW(windows::core::PCWSTR(root.as_ptr())) };
    if kind == DRIVE_REMOVABLE || kind == DRIVE_CDROM {
        return true;
    }
    // The volume, opened with no access rights: enough to ask about its disk, without admin.
    let volume: Vec<u16> = format!("\\\\.\\{d}").encode_utf16().chain([0]).collect();
    let Ok(h) = (unsafe {
        CreateFileW(
            windows::core::PCWSTR(volume.as_ptr()),
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            None,
            OPEN_EXISTING,
            FILE_FLAGS_AND_ATTRIBUTES(0),
            None,
        )
    }) else {
        return false;
    };
    let query = STORAGE_PROPERTY_QUERY {
        PropertyId: StorageDeviceProperty,
        QueryType: PropertyStandardQuery,
        AdditionalParameters: [0],
    };
    // The descriptor is followed by its strings; only its fixed part is read.
    let mut desc = STORAGE_DEVICE_DESCRIPTOR::default();
    let mut got = 0u32;
    let asked = unsafe {
        DeviceIoControl(
            h,
            IOCTL_STORAGE_QUERY_PROPERTY,
            Some(&query as *const _ as *const std::ffi::c_void),
            std::mem::size_of::<STORAGE_PROPERTY_QUERY>() as u32,
            Some(&mut desc as *mut _ as *mut std::ffi::c_void),
            std::mem::size_of::<STORAGE_DEVICE_DESCRIPTOR>() as u32,
            Some(&mut got),
            None,
        )
    };
    unsafe {
        let _ = CloseHandle(h);
    }
    asked.is_ok()
        && got as usize >= std::mem::offset_of!(STORAGE_DEVICE_DESCRIPTOR, RawPropertiesLength)
        && [BusTypeUsb, BusType1394, BusTypeSd, BusTypeMmc].contains(&desc.BusType)
}

/// The largest file the disk holding app path `dir` can take, when it's smaller than files can
/// be: 4 GB less a byte on FAT (FAT32, as many USB sticks and SD cards come).
pub fn max_file_size(dir: &str) -> Option<u64> {
    let fs = fs_type(dir)?.to_ascii_lowercase();
    ["fat", "fat12", "fat16", "fat32", "vfat", "msdos"]
        .contains(&fs.as_str())
        .then_some(u32::MAX as u64)
}

/// The file system of the disk holding app path `dir`: "NTFS", "FAT32", "exFAT" on Windows;
/// "apfs", "msdos", "exfat" on macOS; "ext4", "vfat", "exfat" on Linux.
fn fs_type(dir: &str) -> Option<String> {
    #[cfg(windows)]
    {
        use windows::Win32::Storage::FileSystem::GetVolumeInformationW;
        let d = dir
            .trim_start_matches('/')
            .get(..2)
            .filter(|d| d.ends_with(':'))?;
        let root: Vec<u16> = format!("{d}\\").encode_utf16().chain([0]).collect();
        let mut name = [0u16; 64];
        unsafe {
            GetVolumeInformationW(
                windows::core::PCWSTR(root.as_ptr()),
                None,
                None,
                None,
                None,
                Some(&mut name),
            )
        }
        .ok()?;
        let len = name.iter().position(|&c| c == 0).unwrap_or(0);
        Some(String::from_utf16_lossy(&name[..len]))
    }
    #[cfg(target_os = "macos")]
    {
        let out = command("mount").output().ok()?;
        fs_in_mount(&String::from_utf8_lossy(&out.stdout), dir)
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let text = std::fs::read_to_string("/proc/self/mounts").ok()?;
        mounts_typed(&text)
            .into_iter()
            .filter(|(_, at, _)| holds(at, dir))
            .max_by_key(|(_, at, _)| at.len())
            .map(|(_, _, t)| t)
    }
}

/// Whether mount point `at` holds `dir`.
#[cfg(any(unix, test))]
fn holds(at: &str, dir: &str) -> bool {
    let at = at.trim_end_matches('/');
    at.is_empty() || dir == at || dir.starts_with(&format!("{at}/"))
}

/// The file system type of the mount holding `dir`, from macOS's `mount` output:
/// "/dev/disk4s1 on /Volumes/STICK (msdos, local, nodev, nosuid, noowners)".
#[cfg(any(target_os = "macos", test))]
fn fs_in_mount(out: &str, dir: &str) -> Option<String> {
    out.lines()
        .filter_map(|l| {
            let (_, rest) = l.split_once(" on ")?;
            let (at, opts) = rest.rsplit_once(" (")?;
            Some((
                at.to_string(),
                opts.split([',', ')']).next()?.trim().to_string(),
            ))
        })
        .filter(|(at, _)| holds(at, dir))
        .max_by_key(|(at, _)| at.len())
        .map(|(_, t)| t)
}

#[cfg(target_os = "macos")]
fn drives_here() -> Vec<(String, String)> {
    let root = std::fs::canonicalize("/").ok();
    std::fs::read_dir("/Volumes")
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') || name.starts_with("com.apple.") {
                return None;
            }
            let path = e.path();
            // The startup disk shows in /Volumes as a link to "/".
            if std::fs::canonicalize(&path).ok() == root || !path.is_dir() {
                return None;
            }
            Some((name, path.display().to_string()))
        })
        .collect()
}

/// What's mounted under /media, /run/media or /mnt (where desktops and people put removable
/// disks), from /proc/self/mounts.
#[cfg(all(unix, not(target_os = "macos")))]
fn drives_here() -> Vec<(String, String)> {
    let text = std::fs::read_to_string("/proc/self/mounts").unwrap_or_default();
    mounts(&text)
        .into_iter()
        .filter(|(_, at)| {
            ["/media/", "/run/media/", "/mnt/"]
                .iter()
                .any(|p| at.starts_with(p))
        })
        .filter(|(_, at)| Path::new(at).is_dir())
        .map(|(_, at)| (crate::device::basename(&at).to_string(), at))
        .collect()
}

/// (device, mount point) of each line of /proc/mounts.
#[cfg(all(unix, not(target_os = "macos")))]
pub fn mounts(text: &str) -> Vec<(String, String)> {
    mounts_typed(text)
        .into_iter()
        .map(|(dev, at, _)| (dev, at))
        .collect()
}

/// (device, mount point, file system type) of each line of /proc/mounts, whose spaces and such
/// are written `\040`.
#[cfg(any(all(unix, not(target_os = "macos")), test))]
pub fn mounts_typed(text: &str) -> Vec<(String, String, String)> {
    fn unescape(s: &str) -> String {
        let b = s.as_bytes();
        let mut out = Vec::with_capacity(b.len());
        let mut i = 0;
        while i < b.len() {
            if b[i] == b'\\'
                && i + 3 < b.len()
                && b[i + 1..i + 4].iter().all(|c| (b'0'..=b'7').contains(c))
            {
                out.push((b[i + 1] - b'0') * 64 + (b[i + 2] - b'0') * 8 + (b[i + 3] - b'0'));
                i += 4;
            } else {
                out.push(b[i]);
                i += 1;
            }
        }
        String::from_utf8_lossy(&out).into_owned()
    }
    text.lines()
        .filter_map(|l| {
            let mut f = l.split(' ');
            Some((
                unescape(f.next()?),
                unescape(f.next()?),
                f.next().unwrap_or_default().to_string(),
            ))
        })
        .collect()
}

/// Every drive (a card reader without a card isn't one), named like File Explorer does:
/// "USB stick (E:)", "Local Disk (C:)".
#[cfg(windows)]
fn drives_here() -> Vec<(String, String)> {
    use windows::Win32::Storage::FileSystem::{
        GetDriveTypeW, GetLogicalDrives, GetVolumeInformationW,
    };
    // GetDriveTypeW's documented return value for a network drive.
    const DRIVE_REMOTE: u32 = 4;
    let mask = unsafe { GetLogicalDrives() };
    let remote = |d: &str| {
        let root: Vec<u16> = format!("{d}\\").encode_utf16().chain([0]).collect();
        unsafe { GetDriveTypeW(windows::core::PCWSTR(root.as_ptr())) == DRIVE_REMOTE }
    };
    (0..26u8)
        .filter(|i| mask & (1 << i) != 0)
        .map(|i| format!("{}:", (b'A' + i) as char))
        .map(|d| {
            let r = remote(&d);
            (d, r)
        })
        // A network drive isn't looked into: one not connected held the list up for seconds.
        .filter(|(d, remote)| *remote || Path::new(&format!("{d}\\")).is_dir())
        .map(|(d, remote)| {
            if remote {
                return (format!("Network Drive ({d})"), format!("/{d}"));
            }
            let root: Vec<u16> = format!("{d}\\").encode_utf16().chain([0]).collect();
            let mut label = [0u16; 261];
            let ok = unsafe {
                GetVolumeInformationW(
                    windows::core::PCWSTR(root.as_ptr()),
                    Some(&mut label),
                    None,
                    None,
                    None,
                    None,
                )
            }
            .is_ok();
            let len = label.iter().position(|&c| c == 0).unwrap_or(0);
            let label = if ok {
                String::from_utf16_lossy(&label[..len])
            } else {
                String::new()
            };
            let name = if !label.is_empty() {
                format!("{label} ({d})")
            } else if fixed_disk(Path::new(&d)) {
                format!("Local Disk ({d})")
            } else {
                format!("Drive ({d})")
            };
            (name, format!("/{d}"))
        })
        .collect()
}

/// Moves `from` to `to` on one disk, never over something already at `to`: on Windows the
/// system refuses (MoveFileExW without MOVEFILE_REPLACE_EXISTING); elsewhere the caller has just
/// checked that `to` is free, under the device's lock. Fails across disks; see `other_disk`.
pub fn move_no_replace(from: &Path, to: &Path) -> std::io::Result<()> {
    #[cfg(windows)]
    {
        use windows::Win32::Storage::FileSystem::{MoveFileExW, MOVE_FILE_FLAGS};
        let wide = |p: &Path| -> Vec<u16> {
            p.as_os_str()
                .to_string_lossy()
                .encode_utf16()
                .chain([0])
                .collect()
        };
        let (f, t) = (wide(from), wide(to));
        unsafe {
            MoveFileExW(
                windows::core::PCWSTR(f.as_ptr()),
                windows::core::PCWSTR(t.as_ptr()),
                MOVE_FILE_FLAGS(0),
            )
        }
        // The Win32 error code is the HRESULT's low 16 bits.
        .map_err(|e| std::io::Error::from_raw_os_error((e.code().0 as u32 & 0xFFFF) as i32))
    }
    #[cfg(not(windows))]
    {
        std::fs::rename(from, to)
    }
}

/// Whether a move failed only because the two places are on different disks, so the files have
/// to be copied instead: EXDEV on macOS and Linux, ERROR_NOT_SAME_DEVICE on Windows.
pub fn other_disk(e: &std::io::Error) -> bool {
    #[cfg(windows)]
    const CODE: i32 = 17;
    #[cfg(not(windows))]
    const CODE: i32 = 18;
    e.kind() == std::io::ErrorKind::CrossesDevices || e.raw_os_error() == Some(CODE)
}

/// The system's Trash, as used here: on the Mac through NSFileManager, since the default asks
/// the Finder through AppleScript, which can bring up a permission prompt.
pub fn trash_context() -> trash::TrashContext {
    #[allow(unused_mut)]
    let mut t = trash::TrashContext::default();
    #[cfg(target_os = "macos")]
    {
        use trash::macos::{DeleteMethod, TrashContextExtMacos};
        t.set_delete_method(DeleteMethod::NsFileManager);
    }
    t
}

/// Moves a file or folder on the computer to the Trash (the Recycle Bin on Windows). Ok(false)
/// when the disk has none, so nothing changed. On Windows only fixed disks are tried: a network
/// or removable drive has no Recycle Bin, and Windows would delete the file for good instead.
/// Elsewhere a disk with no Trash makes the move fail, which also gives Ok(false).
pub fn to_trash(path: &Path) -> Result<bool, String> {
    #[cfg(windows)]
    if !fixed_disk(path) {
        return Ok(false);
    }
    Ok(trash_context().delete(path).is_ok())
}

/// Whether `path` is on a fixed disk (not a network, removable or optical drive).
#[cfg(windows)]
fn fixed_disk(path: &Path) -> bool {
    use windows::Win32::Storage::FileSystem::GetDriveTypeW;
    // DRIVE_FIXED, from GetDriveTypeW's documented return values.
    const DRIVE_FIXED: u32 = 3;
    let s = path.to_string_lossy();
    let Some(d) = s.get(..2).filter(|d| d.ends_with(':')) else {
        return false;
    };
    let root: Vec<u16> = format!("{d}\\").encode_utf16().chain([0]).collect();
    unsafe { GetDriveTypeW(windows::core::PCWSTR(root.as_ptr())) == DRIVE_FIXED }
}

/// Free and total bytes of the disk holding the folder at app path `dir`.
pub fn free_space(dir: &str) -> Option<(u64, u64)> {
    #[cfg(windows)]
    {
        use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
        let path: Vec<u16> = native(dir)
            .as_os_str()
            .to_string_lossy()
            .encode_utf16()
            .chain([0])
            .collect();
        let (mut free, mut total) = (0u64, 0u64);
        unsafe {
            GetDiskFreeSpaceExW(
                windows::core::PCWSTR(path.as_ptr()),
                Some(&mut free),
                Some(&mut total),
                None,
            )
        }
        .ok()?;
        Some((free, total))
    }
    #[cfg(not(windows))]
    {
        // -P: one line per disk however long its name, the same on macOS and Linux.
        let out = command("df").args(["-Pk", dir]).output().ok()?;
        parse_df(&String::from_utf8_lossy(&out.stdout))
    }
}

/// The second line of `df -Pk` (or of adb's `df -k`): name, 1K-blocks, used, available, ...
pub fn parse_df(out: &str) -> Option<(u64, u64)> {
    let line = out.lines().nth(1)?;
    let cols: Vec<&str> = line.split_whitespace().collect();
    let total: u64 = cols.get(1)?.parse().ok()?;
    let free: u64 = cols.get(3)?.parse().ok()?;
    Some((free * 1024, total * 1024))
}

/// Whether `path` is one of `drives()`.
fn is_drive(path: &str) -> bool {
    drives().iter().any(|(_, p)| p == path)
}

/// Ejects a disk from `drives()` (its app path) that's `ejectable`.
pub fn eject(path: &str) -> Result<(), String> {
    if !ejectable(path) {
        return Err(format!("{path} isn't a disk that can be ejected."));
    }
    let name = crate::device::basename(path).to_string();
    let failed = |why: String| {
        let why = if why.trim().is_empty() {
            "the disk is in use".to_string()
        } else {
            why.trim().to_string()
        };
        Err(format!(
            "Couldn't eject {name}: {why}. Close files open on it and try again."
        ))
    };
    #[cfg(target_os = "macos")]
    {
        let out = command("diskutil")
            .args(["eject", path])
            .output()
            .map_err(|e| format!("Can't run diskutil: {e}"))?;
        if out.status.success() {
            Ok(())
        } else {
            failed(String::from_utf8_lossy(&out.stderr).into_owned())
        }
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        // udisks (what desktops mount removable disks with) unmounts it, then powers the
        // disk off where it can; without it, `umount`, which works for disks in /etc/fstab.
        let text = std::fs::read_to_string("/proc/self/mounts").unwrap_or_default();
        let dev = mounts(&text)
            .into_iter()
            .find(|(_, at)| at == path)
            .map(|(d, _)| d);
        let unmounted = match &dev {
            Some(dev) => command("udisksctl").args(["unmount", "-b", dev]).output(),
            None => command("umount").arg(path).output(),
        };
        let out = match unmounted {
            Ok(out) => out,
            Err(_) => command("umount")
                .arg(path)
                .output()
                .map_err(|e| format!("Can't run umount: {e}"))?,
        };
        if !out.status.success() {
            return failed(String::from_utf8_lossy(&out.stderr).into_owned());
        }
        if let Some(dev) = dev {
            let _ = command("udisksctl")
                .args(["power-off", "-b", &dev])
                .output();
        }
        Ok(())
    }
    #[cfg(windows)]
    {
        // File Explorer's own Eject, through the shell.
        let drive = path.trim_start_matches('/');
        let script = format!("(New-Object -ComObject Shell.Application).Namespace(17).ParseName('{drive}').InvokeVerb('Eject')");
        let out = command("powershell")
            .args(["-NoProfile", "-NonInteractive", "-Command", &script])
            .output()
            .map_err(|e| format!("Can't run PowerShell: {e}"))?;
        if !out.status.success() {
            return failed(String::from_utf8_lossy(&out.stderr).into_owned());
        }
        // The verb doesn't say whether it worked: the drive going away does.
        for _ in 0..20 {
            if !Path::new(&format!("{drive}\\")).exists() {
                return Ok(());
            }
            std::thread::sleep(std::time::Duration::from_millis(250));
        }
        failed(String::new())
    }
}

/// The network shares mounted now (SMB, NFS, WebDAV, FTP, AFP; by the app or not), as (address
/// like "smb://me@nas/Share" or "nfs://nas/export/photos", the app path it's at).
pub fn net_mounted() -> Vec<(String, String)> {
    #[cfg(target_os = "macos")]
    {
        let out = command("mount")
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
            .unwrap_or_default();
        net_in_mount(&out)
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let text = std::fs::read_to_string("/proc/self/mounts").unwrap_or_default();
        let mut out = net_in_proc(&text);
        // gvfs (what `gio mount` uses) keeps each share in a folder like smb-share:server=host,share=name.
        let run = std::env::var("XDG_RUNTIME_DIR").unwrap_or_default();
        let dir = Path::new(&run).join("gvfs");
        out.extend(
            std::fs::read_dir(&dir)
                .into_iter()
                .flatten()
                .flatten()
                .filter_map(|e| {
                    let url = gvfs_url(&e.file_name().to_string_lossy())?;
                    Some((url, e.path().display().to_string()))
                }),
        );
        out
    }
    #[cfg(windows)]
    {
        let out = command("net")
            .arg("use")
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
            .unwrap_or_default();
        net_in_net_use(&out)
    }
}

/// "host:/path" (how NFS names what's mounted) as "nfs://host/path".
#[cfg(any(unix, test))]
fn nfs_of(what: &str) -> Option<String> {
    let (host, path) = what.split_once(":/")?;
    (!host.is_empty() && !host.contains('/')).then(|| {
        format!("nfs://{host}/{}", path.trim_end_matches('/'))
            .trim_end_matches('/')
            .to_string()
    })
}

/// Network mounts in `mount`'s output: "//me@nas/Share on /Volumes/Share (smbfs, ...)",
/// "nas:/export on /Volumes/export (nfs, ...)", "https://cloud/dav on /Volumes/dav (webdav, ...)".
#[cfg(any(target_os = "macos", test))]
pub fn net_in_mount(out: &str) -> Vec<(String, String)> {
    out.lines()
        .filter_map(|l| {
            let (what, rest) = l.split_once(" on ")?;
            let (at, kind) = rest.rsplit_once(" (")?;
            let kind = kind.split([',', ')']).next()?.trim();
            let url = match kind {
                "smbfs" => format!("smb:{what}"),
                "afpfs" => format!("afp:{what}"),
                "nfs" => nfs_of(what)?,
                "webdav" | "ftp" => what.to_string(),
                _ => return None,
            };
            Some((url, at.to_string()))
        })
        .collect()
}

/// Network mounts in /proc/self/mounts, wherever they're mounted: NFS, SMB (cifs), sshfs, davfs.
#[cfg(any(all(unix, not(target_os = "macos")), test))]
pub fn net_in_proc(text: &str) -> Vec<(String, String)> {
    mounts_typed(text)
        .into_iter()
        .filter_map(|(what, at, kind)| {
            let url = match kind.as_str() {
                "nfs" | "nfs4" => nfs_of(&what)?,
                "cifs" | "smb3" | "smbfs" => format!("smb:{}", what.replace('\\', "/")),
                "fuse.sshfs" => {
                    let (host, path) = what.split_once(':')?;
                    format!("sftp://{host}/{}", path.trim_start_matches('/'))
                }
                "davfs" | "fuse.davfs2" => what,
                _ => return None,
            };
            Some((url, at))
        })
        .collect()
}

/// The address of a gvfs mount folder: "smb-share:server=nas,share=photos,user=me",
/// "nfs:host=nas,prefix=%2Fexport", "dav:host=cloud,ssl=true,prefix=%2Fdav", "ftp:host=box".
#[cfg(any(all(unix, not(target_os = "macos")), test))]
pub fn gvfs_url(name: &str) -> Option<String> {
    let (kind, spec) = name.split_once(':')?;
    let field = |k: &str| {
        spec.split(',')
            .find_map(|f| f.strip_prefix(k).and_then(|v| v.strip_prefix('=')))
            .map(|v| {
                percent_encoding::percent_decode_str(v)
                    .decode_utf8_lossy()
                    .into_owned()
            })
    };
    let user = field("user").map(|u| format!("{u}@")).unwrap_or_default();
    let port = field("port").map(|p| format!(":{p}")).unwrap_or_default();
    let prefix = field("prefix").unwrap_or_default();
    let prefix = prefix.trim_matches('/');
    let rest = if prefix.is_empty() {
        String::new()
    } else {
        format!("/{prefix}")
    };
    Some(match kind {
        "smb-share" => format!("smb://{user}{}{port}/{}", field("server")?, field("share")?),
        "nfs" => format!("nfs://{}{port}{rest}", field("host")?),
        "dav" | "davs" => {
            let tls = kind == "davs" || field("ssl").as_deref() == Some("true");
            format!(
                "{}://{user}{}{port}{rest}",
                if tls { "https" } else { "http" },
                field("host")?
            )
        }
        "ftp" | "sftp" | "afp-volume" => {
            let scheme = if kind == "afp-volume" { "afp" } else { kind };
            let vol = field("volume").map(|v| format!("/{v}")).unwrap_or_default();
            format!("{scheme}://{user}{}{port}{vol}{rest}", field("host")?)
        }
        _ => return None,
    })
}

/// Connected shares in `net use`'s output: "OK  Z:  \\nas\Share  Microsoft Windows Network",
/// or "... NFS Network" for an NFS export.
#[cfg(any(windows, test))]
pub fn net_in_net_use(out: &str) -> Vec<(String, String)> {
    out.lines()
        .filter_map(|l| {
            let words: Vec<&str> = l.split_whitespace().collect();
            let unc = words.iter().position(|w| w.starts_with(r"\\"))?;
            let letter = words[..unc]
                .iter()
                .find(|w| w.len() == 2 && w.ends_with(':'))?;
            let path = words[unc].trim_start_matches('\\').replace('\\', "/");
            let scheme = if words[unc + 1..]
                .iter()
                .any(|w| w.eq_ignore_ascii_case("NFS"))
            {
                "nfs"
            } else {
                "smb"
            };
            Some((
                format!("{scheme}://{path}"),
                format!("/{}", letter.to_uppercase()),
            ))
        })
        .collect()
}

/// A login for an SMB share: user name, domain (may be empty) and password.
pub struct SmbLogin<'a> {
    pub user: &'a str,
    pub domain: &'a str,
    pub password: &'a str,
}

/// Runs `c` with `input` written to it, and waits for it.
fn run_with_input(mut c: Command, input: &str) -> std::io::Result<std::process::Output> {
    use std::io::Write;
    use std::process::Stdio;
    let mut child = c
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    if let Some(mut i) = child.stdin.take() {
        // A program that stops reading early isn't an error here: its exit says what happened.
        let _ = i.write_all(input.as_bytes());
    }
    child.wait_with_output()
}

/// Text in an AppleScript string literal.
#[cfg(any(target_os = "macos", test))]
fn applescript_text(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

/// Text in a PowerShell single-quoted string.
#[cfg(any(windows, test))]
fn powershell_text(s: &str) -> String {
    s.replace('\'', "''")
}

/// Mounts the SMB share at `url` ("smb://[user@]host/share"), or the NFS export at
/// "nfs://host/export" (always without `login`: NFS goes by this computer's user). Without
/// `login`, the system asks for the password when the share needs one (and may keep it in its
/// keychain). A login is given to the system on its input, so it's never in a command line.
pub fn smb_mount(url: &str, login: Option<&SmbLogin>) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    let out = {
        let mut script = format!("mount volume \"{}\"", applescript_text(url));
        if let Some(l) = login {
            let user = if l.domain.is_empty() {
                l.user.to_string()
            } else {
                format!("{};{}", l.domain, l.user)
            };
            script += &format!(
                " as user name \"{}\" with password \"{}\"",
                applescript_text(&user),
                applescript_text(l.password)
            );
        }
        let mut c = command("osascript");
        c.arg("-");
        run_with_input(c, &script)
    };
    #[cfg(all(unix, not(target_os = "macos")))]
    let out = {
        let mut c = command("gio");
        c.args(["mount", url]);
        // gio asks in turn for what the server wants: user, domain, password.
        let answers = login.map(|l| {
            format!(
                "{}\n{}\n{}\n",
                l.user,
                if l.domain.is_empty() {
                    "WORKGROUP"
                } else {
                    l.domain
                },
                l.password
            )
        });
        run_with_input(c, &answers.unwrap_or_default())
    };
    #[cfg(windows)]
    let out = {
        let unc = url
            .trim_start_matches("smb:")
            .trim_start_matches("nfs:")
            .replace('/', "\\");
        // NFS: the NFS client's mount, on the next free letter, without a login.
        match (url.starts_with("nfs:"), login) {
            (true, _) => command("mount")
                .args(["-o", "anon", &unc, "*"])
                .stdin(std::process::Stdio::null())
                .output(),
            (false, None) => command("net")
                .args(["use", "*", &unc, "/persistent:no"])
                .stdin(std::process::Stdio::null())
                .output(),
            (false, Some(l)) => {
                let user = if l.domain.is_empty() {
                    l.user.to_string()
                } else {
                    format!("{}\\{}", l.domain, l.user)
                };
                // The script (password included) goes in on PowerShell's input.
                let script = format!(
                    "$ErrorActionPreference = 'Stop'\n\
                     $p = ConvertTo-SecureString '{}' -AsPlainText -Force\n\
                     $c = New-Object System.Management.Automation.PSCredential('{}', $p)\n\
                     $l = [char[]](68..90) | Where-Object {{ -not (Test-Path \"$($_):\\\") }} | Select-Object -Last 1\n\
                     if (-not $l) {{ throw 'There is no free drive letter.' }}\n\
                     New-PSDrive -Name $l -PSProvider FileSystem -Root '{}' -Credential $c -Persist -Scope Global | Out-Null\n",
                    powershell_text(l.password),
                    powershell_text(&user),
                    powershell_text(&unc)
                );
                let mut c = command("powershell");
                c.args(["-NoProfile", "-NonInteractive", "-Command", "-"]);
                run_with_input(c, &script)
            }
        }
    };
    let out = out.map_err(|e| format!("Couldn't mount {url}: {e}"))?;
    if out.status.success() {
        return Ok(());
    }
    let why = String::from_utf8_lossy(if out.stderr.is_empty() {
        &out.stdout
    } else {
        &out.stderr
    })
    .trim()
    .to_string();
    // osascript: "execution error: ... (-128)" is the password dialog's Cancel.
    if why.contains("(-128)") {
        return Err("Cancelled.".into());
    }
    Err(if why.is_empty() {
        format!("Couldn't mount {url}.")
    } else {
        format!("Couldn't mount {url}: {why}")
    })
}

/// Unmounts the network share mounted at `path` (an app path from `net_mounted`).
pub fn smb_unmount(path: &str) -> Result<(), String> {
    let tries: Vec<Command> = {
        #[cfg(target_os = "macos")]
        {
            let mut d = command("diskutil");
            d.args(["unmount", path]);
            let mut u = command("umount");
            u.arg(path);
            vec![d, u]
        }
        #[cfg(all(unix, not(target_os = "macos")))]
        {
            // gio for what gvfs mounted; umount for NFS or SMB mounted by the system (which
            // works when /etc/fstab lets users unmount it).
            let mut g = command("gio");
            g.args(["mount", "-u", path]);
            let mut u = command("umount");
            u.arg(path);
            vec![g, u]
        }
        #[cfg(windows)]
        {
            let letter = path.trim_start_matches('/');
            let mut n = command("net");
            n.args(["use", letter, "/delete", "/y"]);
            // NFS drives (Windows' NFS client) are also unmounted with its own umount.
            let mut u = command("umount");
            u.args(["-f", letter]);
            vec![n, u]
        }
    };
    let mut why = String::new();
    for mut c in tries {
        match c.output() {
            Ok(out) if out.status.success() => return Ok(()),
            Ok(out) if why.is_empty() => {
                why = String::from_utf8_lossy(if out.stderr.is_empty() {
                    &out.stdout
                } else {
                    &out.stderr
                })
                .trim()
                .to_string()
            }
            Ok(_) => {}
            Err(e) if why.is_empty() => why = e.to_string(),
            Err(_) => {}
        }
    }
    Err(format!(
        "Couldn't unmount {path}: {}. Close files open on it and try again.",
        if why.is_empty() { "it's in use" } else { &why }
    ))
}

/// An item of a folder with its details, as `listed` gives it.
#[derive(Debug, PartialEq)]
pub struct Listed {
    pub name: String,
    pub dir: bool,
    /// 0 for a folder.
    pub size: u64,
    /// Seconds since 1970, 0 before it.
    pub mtime: i64,
    /// Marked hidden by the system (UF_HIDDEN).
    pub hidden: bool,
    /// Its details are to be asked for again by name: a link (these are the link's own, and the
    /// listing follows it), or an item the system couldn't describe.
    pub again: bool,
}

/// The items of folder `dir` with their details, many at a time, where the system can give them
/// that way: on macOS with `getattrlistbulk`, which took 120–140 ms for a folder of 100,000
/// against 230–330 ms for a `stat` of each. None elsewhere, or when the call fails (a file system
/// without it): then list the folder the usual way, which also says what went wrong.
#[cfg(target_os = "macos")]
pub fn listed(dir: &Path) -> Option<Vec<Listed>> {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(dir.as_os_str().as_bytes()).ok()?;
    let fd = unsafe {
        libc::open(
            c.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        return None;
    }
    struct Close(i32);
    impl Drop for Close {
        fn drop(&mut self) {
            unsafe { libc::close(self.0) };
        }
    }
    let _close = Close(fd);
    // sys/attr.h's; the libc crate doesn't have it.
    const ATTR_CMN_ERROR: u32 = 0x2000_0000;
    let mut want: libc::attrlist = unsafe { std::mem::zeroed() };
    want.bitmapcount = libc::ATTR_BIT_MAP_COUNT;
    want.commonattr = libc::ATTR_CMN_RETURNED_ATTRS
        | ATTR_CMN_ERROR
        | libc::ATTR_CMN_NAME
        | libc::ATTR_CMN_OBJTYPE
        | libc::ATTR_CMN_MODTIME
        | libc::ATTR_CMN_FLAGS;
    want.fileattr = libc::ATTR_FILE_DATALENGTH;
    let mut buf = vec![0u8; 256 << 10];
    let mut out = vec![];
    loop {
        let n = unsafe {
            libc::getattrlistbulk(
                fd,
                &mut want as *mut libc::attrlist as *mut libc::c_void,
                buf.as_mut_ptr() as *mut libc::c_void,
                buf.len(),
                0,
            )
        };
        if n < 0 {
            return None;
        }
        if n == 0 {
            return Some(out);
        }
        let mut at = 0;
        for _ in 0..n {
            let len = u32::from_ne_bytes(buf.get(at..at + 4)?.try_into().ok()?) as usize;
            out.push(listed_one(buf.get(at..at + len)?)?);
            at += len;
        }
    }
}

#[cfg(not(target_os = "macos"))]
pub fn listed(_dir: &Path) -> Option<Vec<Listed>> {
    None
}

/// One item of `getattrlistbulk`'s answer, laid out as its manual says: its length, the
/// attributes returned, then each in turn (the error first), skipping those not returned.
#[cfg(any(target_os = "macos", test))]
fn listed_one(e: &[u8]) -> Option<Listed> {
    const ATTR_CMN_ERROR: u32 = 0x2000_0000;
    const ATTR_CMN_NAME: u32 = 0x1;
    const ATTR_CMN_OBJTYPE: u32 = 0x8;
    const ATTR_CMN_MODTIME: u32 = 0x400;
    const ATTR_CMN_FLAGS: u32 = 0x4_0000;
    const ATTR_FILE_DATALENGTH: u32 = 0x200;
    const UF_HIDDEN: u32 = 0x8000;
    const VDIR: u32 = 2;
    const VLNK: u32 = 5;
    let u32_at = |o: usize| Some(u32::from_ne_bytes(e.get(o..o + 4)?.try_into().ok()?));
    let i64_at = |o: usize| Some(i64::from_ne_bytes(e.get(o..o + 8)?.try_into().ok()?));
    // The attribute_set_t returned: common, volume, folder, file and fork attributes.
    let common = u32_at(4)?;
    let file = u32_at(16)?;
    let mut o = 24;
    let mut again = false;
    if common & ATTR_CMN_ERROR != 0 {
        again = u32_at(o)? != 0;
        o += 4;
    }
    if common & ATTR_CMN_NAME == 0 {
        return None;
    }
    // An attrreference_t: where the name is from here, and its length with the closing NUL.
    let start =
        o.checked_add_signed(i32::from_ne_bytes(e.get(o..o + 4)?.try_into().ok()?) as isize)?;
    let len = u32_at(o + 4)? as usize;
    let name = String::from_utf8_lossy(e.get(start..start + len.checked_sub(1)?)?).into_owned();
    o += 8;
    let mut kind = 0;
    if common & ATTR_CMN_OBJTYPE != 0 {
        kind = u32_at(o)?;
        o += 4;
    } else {
        again = true;
    }
    let mut mtime = 0;
    if common & ATTR_CMN_MODTIME != 0 {
        // A timespec: seconds, then nanoseconds.
        mtime = i64_at(o)?.max(0);
        o += 16;
    }
    let mut hidden = false;
    if common & ATTR_CMN_FLAGS != 0 {
        hidden = u32_at(o)? & UF_HIDDEN != 0;
        o += 4;
    }
    let dir = kind == VDIR;
    let size = match file & ATTR_FILE_DATALENGTH {
        0 => 0,
        _ if dir => 0,
        _ => i64_at(o)?.max(0) as u64,
    };
    Some(Listed {
        name,
        dir,
        size,
        mtime,
        hidden,
        again: again || kind == VLNK,
    })
}

#[cfg(test)]
mod tests;

/// Where a link on the computer leads, as an app path: a symlink's real path, a macOS alias's
/// target or a Windows shortcut's (.lnk). None for anything else, or a link to something gone.
pub fn link_target(path: &str) -> Option<String> {
    let p = native(path);
    let meta = std::fs::symlink_metadata(&p).ok()?;
    let to = if meta.file_type().is_symlink() {
        std::fs::canonicalize(&p).ok()?
    } else if meta.is_file() {
        alias_target(&p)?
    } else {
        return None;
    };
    to.exists().then(|| app_path(&to))
}

/// A macOS alias's target, through the bookmark it holds. Resolved without asking the user or
/// mounting a server: an alias to a disk not there is left alone.
#[cfg(target_os = "macos")]
fn alias_target(p: &Path) -> Option<PathBuf> {
    use std::ffi::c_void;
    use std::os::unix::ffi::{OsStrExt, OsStringExt};
    type Ref = *const c_void;
    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        fn CFURLCreateFromFileSystemRepresentation(
            alloc: Ref,
            buf: *const u8,
            len: isize,
            is_dir: u8,
        ) -> Ref;
        fn CFURLCreateBookmarkDataFromFile(alloc: Ref, url: Ref, err: *mut Ref) -> Ref;
        fn CFURLCreateByResolvingBookmarkData(
            alloc: Ref,
            data: Ref,
            options: usize,
            relative_to: Ref,
            keys: Ref,
            stale: *mut u8,
            err: *mut Ref,
        ) -> Ref;
        fn CFURLGetFileSystemRepresentation(url: Ref, resolve: u8, buf: *mut u8, max: isize) -> u8;
        fn CFRelease(r: Ref);
    }
    const WITHOUT_UI: usize = 1 << 8;
    const WITHOUT_MOUNTING: usize = 1 << 9;
    let bytes = p.as_os_str().as_bytes();
    // SAFETY: each CF object made here is released once; the buffers outlive the calls reading
    // or writing them, with their lengths given.
    unsafe {
        let url = CFURLCreateFromFileSystemRepresentation(
            std::ptr::null(),
            bytes.as_ptr(),
            bytes.len() as isize,
            0,
        );
        if url.is_null() {
            return None;
        }
        // Null for a file that isn't an alias.
        let data = CFURLCreateBookmarkDataFromFile(std::ptr::null(), url, std::ptr::null_mut());
        CFRelease(url);
        if data.is_null() {
            return None;
        }
        let target = CFURLCreateByResolvingBookmarkData(
            std::ptr::null(),
            data,
            WITHOUT_UI | WITHOUT_MOUNTING,
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        );
        CFRelease(data);
        if target.is_null() {
            return None;
        }
        let mut buf = vec![0u8; 4096];
        let ok = CFURLGetFileSystemRepresentation(target, 1, buf.as_mut_ptr(), buf.len() as isize);
        CFRelease(target);
        if ok == 0 {
            return None;
        }
        let end = buf.iter().position(|&b| b == 0)?;
        buf.truncate(end);
        Some(PathBuf::from(std::ffi::OsString::from_vec(buf)))
    }
}

/// A Windows shortcut's (.lnk) target, through the shell's IShellLink.
#[cfg(windows)]
fn alias_target(p: &Path) -> Option<PathBuf> {
    use windows::core::{Interface, HSTRING};
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, IPersistFile, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED,
        STGM_READ,
    };
    use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
    let lnk = p.extension().is_some_and(|x| x.eq_ignore_ascii_case("lnk"));
    if !lnk {
        return None;
    }
    // SAFETY: COM calls on this thread, set up first; the buffer outlives GetPath, which is
    // given its length.
    unsafe {
        // Fails harmlessly when the thread already has COM set up another way.
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        let file: IPersistFile = link.cast().ok()?;
        file.Load(&HSTRING::from(p.as_os_str()), STGM_READ).ok()?;
        let mut buf = [0u16; 32768];
        link.GetPath(&mut buf, std::ptr::null_mut(), 0).ok()?;
        let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        // A shortcut to something that isn't a file (a Control Panel item) has no path.
        (end > 0).then(|| PathBuf::from(String::from_utf16_lossy(&buf[..end])))
    }
}

#[cfg(not(any(target_os = "macos", windows)))]
fn alias_target(_: &Path) -> Option<PathBuf> {
    None
}
