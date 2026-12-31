//! What differs between macOS, Windows and Linux, kept in one place: the app's folders, opening
//! files, disks (listing, free space, ejecting) and how the computer's paths map to the app's.
//!
//! The app's paths are "/a/b" on every system. On Windows the top folder "/" holds the drives,
//! so "/C:/Users" is `C:\Users`; `native` and `app_path` convert between the two.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::Command;
mod links;
pub use links::*;
mod attributes;
pub use attributes::*;
mod browser;
pub use browser::*;
mod listing;
pub use listing::*;
mod follow;
pub use follow::*;
mod shares;
pub use shares::*;
mod mounts;
pub use mounts::*;
mod speed;
pub use speed::*;
mod cloud;
pub use cloud::*;
mod shell;
pub use shell::*;
mod vars;
pub use vars::*;
mod admin;
pub use admin::*;
mod system;
pub use system::*;
#[cfg(windows)]
mod thumbs;
#[cfg(windows)]
pub use thumbs::*;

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

/// Whether the system can mark a file hidden besides its name (`local::flagged_hidden`).
pub(crate) const HIDDEN_FLAG: bool = cfg!(any(target_os = "macos", windows));

/// Whether "\\" parts the names of a path too, as it's typed.
pub const BACKSLASH: bool = cfg!(windows);

/// Whether listing `path` lists the computer's drives rather than a folder ("/" on Windows).
pub fn lists_drives(path: &str) -> bool {
    cfg!(windows) && path == "/"
}

/// A path under a folder of the computer's, as app paths are written: with "/" between names.
pub(crate) fn relative(path: &std::path::Path) -> std::borrow::Cow<'_, str> {
    let path = path.to_string_lossy();
    if BACKSLASH && path.contains('\\') {
        path.replace('\\', "/").into()
    } else {
        path
    }
}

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

/// The process that leads what runs in front in a terminal: the shell itself at its prompt. None
/// when it isn't known, as on Windows, whose terminals don't tell.
pub fn in_front(master: &dyn portable_pty::MasterPty) -> Option<u32> {
    #[cfg(unix)]
    return master
        .process_group_leader()
        .and_then(|p| u32::try_from(p).ok());
    #[cfg(not(unix))]
    {
        let _ = master;
        None
    }
}

/// The memory that process `pid`, one Ferry started, and those it started hold, in bytes; 0 when
/// it isn't known.
#[cfg(feature = "bun")]
pub fn memory_of(pid: u32) -> u64 {
    #[cfg(target_os = "macos")]
    {
        // Only itself: `confined` lets it start no others.
        let mut info = std::mem::MaybeUninit::<libc::rusage_info_v4>::zeroed();
        // SAFETY: the buffer is a rusage_info_v4, the flavor asked for, zeroed before.
        unsafe {
            libc::proc_pid_rusage(
                pid as libc::c_int,
                libc::RUSAGE_INFO_V4,
                info.as_mut_ptr().cast(),
            );
            info.assume_init().ri_phys_footprint
        }
    }
    #[cfg(target_os = "linux")]
    {
        // Each process's parent and resident memory.
        let mut all = vec![];
        for e in std::fs::read_dir("/proc").into_iter().flatten().flatten() {
            let Some(id) = e.file_name().to_str().and_then(|n| n.parse::<u32>().ok()) else {
                continue;
            };
            let Ok(status) = std::fs::read_to_string(e.path().join("status")) else {
                continue;
            };
            let field = |name: &str| {
                let line = status.lines().find_map(|l| l.strip_prefix(name))?;
                line.split_whitespace().next()?.parse::<u64>().ok()
            };
            all.push((
                id,
                field("PPid:").unwrap_or(0) as u32,
                field("VmRSS:").unwrap_or(0) << 10,
            ));
        }
        let mut family = vec![pid];
        let mut n = 0;
        while let Some(&parent) = family.get(n) {
            family.extend(all.iter().filter(|p| p.1 == parent).map(|p| p.0));
            n += 1;
        }
        all.iter()
            .filter(|p| family.contains(&p.0))
            .map(|p| p.2)
            .sum()
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = pid;
        0
    }
}

/// `exe` (its own path, not a link to it) run where the system gives it no files but its own and
/// the system's libraries, no other programs and nothing of those running, no network and no
/// environment (but a HOME and USER of nobody's on macOS): macOS's sandbox, or bubblewrap on
/// Linux. Why not, where there's nothing that can: it's never run without.
#[cfg(feature = "bun")]
pub fn confined(exe: &Path) -> Result<Command, String> {
    #[cfg(target_os = "macos")]
    {
        // The last rule that matches counts. Apple's system.sb, which most profiles start from,
        // allows every sysctl, and one of them (KERN_PROCARGS2) gives the arguments and
        // environment of the user's other programs: only what Bun asks for is allowed here.
        const PROFILE: &str = r#"(version 1)
(deny default)
(import "dyld-support.sb")
(allow file-read* file-test-existence
  (subpath "/usr/lib") (subpath "/usr/share/icu") (subpath "/private/var/db/timezone")
  (literal "/private/etc/localtime")
  (literal "/dev/urandom") (literal "/dev/random") (literal "/dev/null"))
(allow file-read-metadata (literal "/etc") (literal "/var"))
(allow file-write-data (literal "/dev/null"))
(allow file-map-executable (subpath "/usr/lib"))
(allow process-exec (literal (param "EXE")))
(allow file-read* (literal (param "EXE")))
(allow sysctl-read (sysctl-name-prefix "hw.")
  (sysctl-name "kern.osversion" "kern.osrelease" "kern.ostype" "kern.osproductversion"
    "kern.argmax" "kern.maxfilesperproc" "kern.usrstack64"))
(deny sysctl-write)
(deny process-info*)
(allow process-info* (target self))
(deny iokit-get-properties)
(deny syscall-unix (syscall-number SYS_getfsstat SYS_getfsstat64 SYS_gethostuuid))
"#;
        let mut param = std::ffi::OsString::from("EXE=");
        param.push(exe);
        // Apple calls it deprecated: a macOS without it runs no scripts.
        const SANDBOX: &str = "/usr/bin/sandbox-exec";
        if !Path::new(SANDBOX).is_file() {
            return Err("This macOS has no sandbox-exec to keep them from your files.".into());
        }
        let mut c = command(SANDBOX);
        c.arg("-D").arg(param).args(["-p", PROFILE]).arg(exe);
        c.env_clear().current_dir("/");
        // It can't ask the system who runs it, and os.homedir() and os.userInfo() need an answer.
        c.env("HOME", "/").env("USER", "nobody");
        Ok(c)
    }
    #[cfg(target_os = "linux")]
    {
        let bwrap = ["/usr/bin/bwrap", "/usr/local/bin/bwrap", "/bin/bwrap"]
            .into_iter()
            .find(|p| Path::new(p).is_file())
            .ok_or(
                "Install bubblewrap (bwrap) with your package manager: it keeps them from your \
                 files and the network.",
            )?;
        let mut c = command(bwrap);
        c.args(["--unshare-all", "--die-with-parent", "--new-session"]);
        c.args(["--ro-bind", "/usr", "/usr"]);
        for dir in ["/lib", "/lib64", "/bin", "/nix/store"] {
            c.args(["--ro-bind-try", dir, dir]);
        }
        c.args(["--proc", "/proc", "--dev", "/dev", "--ro-bind"])
            .arg(exe)
            .arg("/ferry-program");
        // What's left to write is in memory, which `memory_of` wouldn't count.
        c.args(["--remount-ro", "/dev", "--remount-ro", "/"]);
        c.args(["--chdir", "/", "/ferry-program"]);
        c.env_clear().current_dir("/");
        Ok(c)
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = exe;
        Err(format!(
            "Ferry can't keep them from your files and the network on a {COMPUTER} yet."
        ))
    }
}

/// The program at `found`, once it's sure that running it is all that happens. On a Mac the
/// tools in /usr/bin (git) stand in for those of Apple's developer tools, and without these ask
/// to install them: the tool itself then, or None.
pub fn real_program(found: PathBuf) -> Option<PathBuf> {
    if !cfg!(target_os = "macos") || !found.starts_with("/usr/bin") {
        return Some(found);
    }
    let out = command("/usr/bin/xcode-select").arg("-p").output().ok()?;
    let tools = String::from_utf8(out.stdout).ok()?;
    let real = Path::new(tools.trim())
        .join("usr/bin")
        .join(found.file_name()?);
    (out.status.success() && real.is_absolute() && real.is_file()).then_some(real)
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

/// What the system calls this computer, the same until it's installed again (the hardware's on
/// macOS): None when it doesn't say. Not a secret, but not in Ferry's files either.
pub fn machine_id() -> Option<String> {
    #[cfg(target_os = "macos")]
    {
        let mut id = [0u8; 16];
        let wait = libc::timespec {
            tv_sec: 5,
            tv_nsec: 0,
        };
        // SAFETY: it writes the 16 bytes of a uuid_t to `id`, and reads `wait`.
        let ok = unsafe { libc::gethostuuid(id.as_mut_ptr(), &wait) } == 0;
        ok.then(|| hex::encode(id))
    }
    #[cfg(windows)]
    {
        use windows::Win32::System::Registry::{
            HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RRF_SUBKEY_WOW6464KEY, RegGetValueW,
        };
        use windows::core::w;
        let mut text = [0u16; 64];
        let mut size = std::mem::size_of_val(&text) as u32;
        // SAFETY: at most `size` bytes are written to `text`, with a zero at the end.
        let done = unsafe {
            RegGetValueW(
                HKEY_LOCAL_MACHINE,
                w!("SOFTWARE\\Microsoft\\Cryptography"),
                w!("MachineGuid"),
                RRF_RT_REG_SZ | RRF_SUBKEY_WOW6464KEY,
                None,
                Some(text.as_mut_ptr().cast()),
                Some(&mut size),
            )
        };
        let len = text.iter().position(|&c| c == 0).unwrap_or(text.len());
        (done.is_ok() && len > 0).then(|| String::from_utf16_lossy(&text[..len]))
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        ["/etc/machine-id", "/var/lib/dbus/machine-id"]
            .iter()
            .filter_map(|f| std::fs::read_to_string(f).ok())
            .map(|id| id.trim().to_string())
            .find(|id| !id.is_empty())
    }
}

/// Whether this is a test build: ferry-core's own tests, or another crate's that turn on
/// `test-support` (ferry-ui's). The app's folders are then scratch folders of their own, so tests
/// never add to, change or read the user's.
pub const TESTING: bool = cfg!(any(test, feature = "test-support"));

/// Where backups of replaced and deleted files go: with the app's data rather than its cache,
/// since a cache may be cleared by the system (and Time Machine skips macOS's): Application
/// Support on macOS, `~/.local/share` (`$XDG_DATA_HOME`) on Linux, `%LOCALAPPDATA%` on Windows
/// (not the roaming folder, which a domain account copies to every PC it signs in on).
pub fn backup_dir() -> PathBuf {
    // The tests' replaced and deleted scratch files are backed up too: in a folder of their
    // own, not among the user's backups (which Settings > Files and Restore list).
    if crate::platform::TESTING {
        return std::env::temp_dir().join("ferry-test-backups");
    }
    dirs::data_local_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("ferry-files")
        .join("backups")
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
    // The tests' guide and example go in a folder of their own, not over the user's.
    if crate::platform::TESTING {
        return std::env::temp_dir().join("ferry-test-scripts");
    }
    dirs::data_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("ferry-files")
        .join("scripts")
}

/// What scripts keep from run to run (`ferry.state`), and the rules (scripts run by themselves)
/// with what they did: with the app's data, beside the scripts folder.
pub fn rules_dir() -> PathBuf {
    if let Some(d) = RULES_DIR.get() {
        return d.clone();
    }
    if cfg!(test) {
        return std::env::temp_dir().join("ferry-test-rules");
    }
    dirs::data_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("ferry-files")
        .join("rules")
}

static RULES_DIR: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

/// Keeps the rules (and scripts' state) in `dir` instead, from now on: fsd's rules for the whole
/// computer, kept with fsd's data. Only the first call counts.
pub fn use_rules_dir(dir: PathBuf) {
    let _ = RULES_DIR.set(dir);
}

/// Each script's `ferry.state`.
pub fn script_state_dir() -> PathBuf {
    rules_dir().join("state")
}

/// Where the settings, index and logs of the fsd service Ferry installs are: with the app's
/// local data, since an index is big and made again from the files.
pub fn fsd_dir() -> PathBuf {
    dirs::data_local_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("ferry-files")
        .join("fsd")
}

/// A place a service can start `exe` from each time, since it's registered by its path.
///
/// On macOS that's Ferry's own copy in `fsd_dir()`, which only installing again replaces. macOS
/// lets a program into folders by its exact build (fsd isn't signed with a certificate), so the
/// service can't run fsd from where it's built or updated: each `cargo run`, or an update of the
/// app, would have macOS ask about every folder again and forget its Full Disk Access. A Mac app
/// opened from a disk image, or moved aside by macOS because it came from the internet, has to be
/// moved to Applications first, since that's where it would be updated.
///
/// An AppImage's programs are only there while it runs, so on Linux one from inside it is
/// copied too.
pub fn lasting_exe(exe: &Path) -> Result<PathBuf, String> {
    if cfg!(target_os = "macos") {
        let s = exe.to_string_lossy();
        if s.starts_with("/Volumes/") || s.contains("/AppTranslocation/") {
            return Err("Ferry is running from a disk image or a temporary folder, where Ferry Service can't be found later. Move it to Applications, open it from there and install again.".into());
        }
        return copy_for_service(exe);
    }
    if cfg!(target_os = "linux")
        && let Some(mount) =
            std::env::var_os("APPDIR").filter(|_| std::env::var_os("APPIMAGE").is_some())
        && exe.starts_with(&mount)
    {
        return copy_for_service(exe);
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
        elevated(program, args, false).map(drop)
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

/// An app path of the computer's as the computer writes it, for showing only: "C:\Users\me" for
/// "/C:/Users/me" on Windows, the same elsewhere, with `~` for the home folder. A path under a
/// folder ("a/b") too. What's copied or handed to a program takes `native`, as few of them know
/// `~`; one typed back is read by `expand`.
pub fn shown(path: &str) -> String {
    let s = native(path).display().to_string();
    if s.is_empty() {
        return path.to_string();
    }
    match dirs::home_dir() {
        Some(h) => with_tilde(&s, &h.display().to_string()),
        None => s,
    }
}

/// A path of the computer's as the system writes it, for showing as `shown` does.
pub fn shown_native(path: &Path) -> String {
    shown(&app_path(path))
}

/// `path` with `~` in place of `home` at its start, both as the system writes them.
fn with_tilde(path: &str, home: &str) -> String {
    let sep = std::path::MAIN_SEPARATOR;
    let home = home.trim_end_matches(sep);
    match path.strip_prefix(home) {
        // A home of "/" (some services') would put `~` before every path.
        Some(rest) if !home.is_empty() && (rest.is_empty() || rest.starts_with(sep)) => {
            format!("~{rest}")
        }
        _ => path.to_string(),
    }
}

/// A path on device `src` for showing: the computer's as it writes them (`shown`), another
/// device's as it is.
pub fn shown_on(src: &str, path: &str) -> String {
    if src == "pc" {
        shown(path)
    } else {
        path.to_string()
    }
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

/// `path` as Windows' own functions take it, ending with a NUL. One too long for them as it is
/// (260 characters) goes in the form that has no such limit, as the standard library does.
#[cfg(windows)]
pub(crate) fn wide(path: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    let plain = |p: &Path| -> Vec<u16> { p.as_os_str().encode_wide().collect() };
    let mut w = plain(path);
    let is = |w: &[u16], start: &str| w.starts_with(&start.encode_utf16().collect::<Vec<_>>());
    // A folder's limit is 248.
    if w.len() >= 248 && !is(&w, r"\\?\") {
        // That form is taken as it is: no "/", "." or "..".
        let whole = std::path::absolute(path).map_or_else(|_| w.clone(), |p| plain(&p));
        let (start, rest) = match is(&whole, r"\\") {
            true => (r"\\?\UNC\", &whole[2..]),
            false => (r"\\?\", &whole[..]),
        };
        w = start.encode_utf16().chain(rest.iter().copied()).collect();
    }
    w.push(0);
    w
}

/// Puts `from`, a file just made in the temporary folder, at `to`, a name nothing has: moved there
/// on a Mac, when that's on the same disk, and copied otherwise. The system makes a copy there
/// without copying anything, but then nothing of it is in memory, and whoever opens it next waits
/// for the disk. Elsewhere it's always copied: a file moved out of the temporary folder keeps that
/// folder's permissions on Windows, and can keep its SELinux label on Linux.
pub(crate) fn move_made(from: &Path, to: &Path) -> std::io::Result<()> {
    if cfg!(target_os = "macos") && std::fs::rename(from, to).is_ok() {
        return Ok(());
    }
    std::fs::copy(from, to).map(|_| ())
}

/// Moves `from` to `to` on one disk, never over something already at `to`: the system refuses
/// (AlreadyExists), however late it came. On a macOS or Linux disk that can't refuse, `to` is
/// looked at just before, which another program's file could still slip past; this program's
/// moves there take turns. Fails across disks; see `other_disk`.
pub fn move_no_replace(from: &Path, to: &Path) -> std::io::Result<()> {
    #[cfg(windows)]
    {
        use windows::Win32::Storage::FileSystem::{MOVE_FILE_FLAGS, MoveFileExW};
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
        match rename_excl(from, to) {
            // ENOTSUP: macOS on a disk without it. EINVAL: Linux on one. ENOSYS: an old Linux.
            Err(e)
                if matches!(
                    e.raw_os_error(),
                    Some(libc::ENOTSUP | libc::EINVAL | libc::ENOSYS)
                ) =>
            {
                look_then_rename(from, to)
            }
            r => r,
        }
    }
}

#[cfg(not(windows))]
fn rename_excl(from: &Path, to: &Path) -> std::io::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    let c = |p: &Path| std::ffi::CString::new(p.as_os_str().as_bytes());
    let (f, t) = (c(from)?, c(to)?);
    #[cfg(target_os = "macos")]
    let r = unsafe { libc::renamex_np(f.as_ptr(), t.as_ptr(), libc::RENAME_EXCL) };
    // By number, as glibc has had a function for it only since 2.28.
    #[cfg(target_os = "linux")]
    let r = unsafe {
        libc::syscall(
            libc::SYS_renameat2,
            libc::AT_FDCWD,
            f.as_ptr(),
            libc::AT_FDCWD,
            t.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    if r == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

#[cfg(not(windows))]
fn look_then_rename(from: &Path, to: &Path) -> std::io::Result<()> {
    static TURN: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _g = TURN.lock().unwrap_or_else(|e| e.into_inner());
    // Not `exists`, which says no for a link that leads nowhere.
    match std::fs::symlink_metadata(to) {
        Ok(_) => Err(std::io::ErrorKind::AlreadyExists.into()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => std::fs::rename(from, to),
        Err(e) => Err(e),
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
    #[cfg(target_os = "macos")]
    let done = mac_trash(path).is_some();
    #[cfg(not(target_os = "macos"))]
    let done = trash_context().delete(path).is_ok();
    Ok(done)
}

/// Where each item moved to the Trash this run went, on the Mac (which has no list of the
/// Trash to look in), for `put_back`.
#[cfg(target_os = "macos")]
static TRASHED: std::sync::Mutex<Vec<(std::path::PathBuf, std::path::PathBuf)>> =
    std::sync::Mutex::new(Vec::new());

/// Moves `path` to the Trash through NSFileManager, and keeps where it went.
#[cfg(target_os = "macos")]
fn mac_trash(path: &Path) -> Option<std::path::PathBuf> {
    use objc2_foundation::{NSFileManager, NSString, NSURL};
    let url = NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()));
    let mut went = None;
    NSFileManager::defaultManager()
        .trashItemAtURL_resultingItemURL_error(&url, Some(&mut went))
        .ok()?;
    let at = std::path::PathBuf::from(went?.path()?.to_string());
    if let Ok(mut t) = TRASHED.lock() {
        t.push((path.to_path_buf(), at.clone()));
    }
    Some(at)
}

/// Puts `path`, moved to the Trash, back where it was: the last item that went from there.
pub fn put_back(path: &Path) -> Result<(), String> {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    if path.symlink_metadata().is_ok() {
        return Err(format!("Something called {name} is there again."));
    }
    #[cfg(target_os = "macos")]
    {
        let mut t = TRASHED.lock().map_err(|e| e.to_string())?;
        let i = t
            .iter()
            .rposition(|(from, _)| from == path)
            .ok_or_else(|| format!("{name} wasn't moved to the Trash from here."))?;
        let at = t[i].1.clone();
        std::fs::rename(&at, path)
            .map_err(|e| format!("Couldn't take {name} out of the Trash: {e}"))?;
        t.remove(i);
        Ok(())
    }
    #[cfg(not(target_os = "macos"))]
    {
        let items = trash::os_limited::list().map_err(|e| e.to_string())?;
        let last = items
            .into_iter()
            .filter(|i| i.original_parent.join(&i.name) == path)
            .max_by_key(|i| i.time_deleted)
            .ok_or_else(|| format!("{name} isn't in the {} any more.", trash_label()))?;
        trash::os_limited::restore_all([last])
            .map_err(|e| format!("Couldn't take {name} out of the {}: {e}", trash_label()))
    }
}

/// What the computer calls its Trash.
pub(crate) fn trash_label() -> &'static str {
    if cfg!(windows) {
        "Recycle Bin"
    } else {
        "Trash"
    }
}

/// What tells a file on the computer apart whatever path reaches it: its volume and its number
/// on that volume. Two paths with the same id are one file: a folder reached two ways (on macOS
/// `/Users/me` is also `/System/Volumes/Data/Users/me`), a link to a folder, or a hard link.
/// None when it can't be read.
pub fn file_id(path: &Path) -> Option<(u64, u64)> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let m = std::fs::metadata(path).ok()?;
        Some((m.dev(), m.ino()))
    }
    #[cfg(windows)]
    {
        use windows::Win32::Foundation::CloseHandle;
        use windows::Win32::Storage::FileSystem::{
            BY_HANDLE_FILE_INFORMATION, CreateFileW, FILE_FLAG_BACKUP_SEMANTICS, FILE_SHARE_DELETE,
            FILE_SHARE_READ, FILE_SHARE_WRITE, GetFileInformationByHandle, OPEN_EXISTING,
        };
        let wide = wide(path);
        // No access rights asked for: enough to read its id. Backup semantics open folders too.
        let h = unsafe {
            CreateFileW(
                windows::core::PCWSTR(wide.as_ptr()),
                0,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                None,
                OPEN_EXISTING,
                FILE_FLAG_BACKUP_SEMANTICS,
                None,
            )
        }
        .ok()?;
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        let got = unsafe { GetFileInformationByHandle(h, &mut info) };
        let _ = unsafe { CloseHandle(h) };
        got.ok()?;
        Some((
            info.dwVolumeSerialNumber as u64,
            (info.nFileIndexHigh as u64) << 32 | info.nFileIndexLow as u64,
        ))
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = path;
        None
    }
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

/// Whether this user may write file `p`: not one marked read-only (which a save would still
/// take the place of), nor one the system refuses (another's, locked, a disk only read).
pub fn writable(p: &Path) -> bool {
    if !std::fs::metadata(p).is_ok_and(|m| !m.permissions().readonly()) {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        let Ok(c) = std::ffi::CString::new(p.as_os_str().as_bytes()) else {
            return false;
        };
        // SAFETY: a C string that outlives the call.
        unsafe { libc::access(c.as_ptr(), libc::W_OK) == 0 }
    }
    #[cfg(not(unix))]
    true
}

/// Opens the file at the native path `p` to read it, never waiting: a pipe or a device put where a
/// file was opens at once, and its metadata says what it is.
pub fn open_to_read(p: &Path) -> std::io::Result<std::fs::File> {
    let mut how = std::fs::OpenOptions::new();
    how.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        how.custom_flags(libc::O_NONBLOCK);
    }
    how.open(p)
}

#[cfg(test)]
mod tests;
