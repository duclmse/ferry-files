//! `watcher.elevate`: asks for the rights a disk's change log needs, as fsd
//! starts outside a service (a service has them).
//!
//! On Windows the USN journal needs an elevated process: a UAC prompt starts
//! fsd again elevated (`daemon --elevated`), and this one ends. That fsd
//! shares its pipe as a service does, since the person's own programs run
//! unelevated, and refuses what a service refuses.
//!
//! On Linux fanotify needs CAP_SYS_ADMIN and CAP_DAC_READ_SEARCH. Rather
//! than run as root, which would leave the index and its socket root's,
//! pkexec gives the fsd program those two capabilities (`setcap`) and fsd
//! starts itself again as the same user. A new build of the program loses
//! them, and asks again.

/// What asking did.
#[derive(Debug, PartialEq, Eq)]
pub enum Asked {
    /// Nothing more to do: fsd has the rights, or wasn't given them and
    /// follows folder by folder.
    Continue,
    /// An elevated fsd was started: this one ends.
    Restarted,
}

/// Asks for the rights when this process lacks them. `elevated` says this
/// is the process started with them, which doesn't ask again. The error is
/// for the person starting fsd: the logger isn't running yet.
pub fn ask(elevated: bool) -> Result<Asked, String> {
    if elevated {
        return Ok(Asked::Continue);
    }
    imp::ask()
}

#[cfg(windows)]
mod imp {
    use super::Asked;

    fn is_elevated() -> bool {
        use windows::Win32::Foundation::{CloseHandle, HANDLE};
        use windows::Win32::Security::{
            GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation,
        };
        use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
        // SAFETY: the token handle is closed before returning; `elevation`
        // is the size passed.
        unsafe {
            let mut token = HANDLE::default();
            if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).is_err() {
                return false;
            }
            let mut elevation = TOKEN_ELEVATION::default();
            let mut len = 0u32;
            let read = GetTokenInformation(
                token,
                TokenElevation,
                Some(&mut elevation as *mut TOKEN_ELEVATION as *mut std::ffi::c_void),
                std::mem::size_of::<TOKEN_ELEVATION>() as u32,
                &mut len,
            );
            let _ = CloseHandle(token);
            read.is_ok() && elevation.TokenIsElevated != 0
        }
    }

    /// One argument as Windows' command-line parsing reads it back.
    fn quoted(arg: &str) -> String {
        if !arg.is_empty() && !arg.contains([' ', '\t', '"']) {
            return arg.to_owned();
        }
        let mut out = String::from('"');
        let mut slashes = 0;
        for c in arg.chars() {
            match c {
                '\\' => slashes += 1,
                '"' => {
                    out.extend(std::iter::repeat_n('\\', slashes * 2 + 1));
                    out.push('"');
                    slashes = 0;
                }
                _ => {
                    out.extend(std::iter::repeat_n('\\', slashes));
                    out.push(c);
                    slashes = 0;
                }
            }
        }
        out.extend(std::iter::repeat_n('\\', slashes * 2));
        out.push('"');
        out
    }

    pub(super) fn ask() -> Result<Asked, String> {
        use windows::Win32::UI::Shell::{SHELLEXECUTEINFOW, ShellExecuteExW};
        use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;
        use windows::core::{HSTRING, PCWSTR, w};

        if is_elevated() {
            return Ok(Asked::Continue);
        }
        let exe = std::env::current_exe().map_err(|e| format!("this program's path: {e}"))?;
        let mut args: Vec<String> = std::env::args().skip(1).map(|a| quoted(&a)).collect();
        args.push("--elevated".into());
        let file = HSTRING::from(exe.as_os_str());
        let params = HSTRING::from(args.join(" "));
        let mut info = SHELLEXECUTEINFOW {
            cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
            lpVerb: w!("runas"),
            lpFile: PCWSTR(file.as_ptr()),
            lpParameters: PCWSTR(params.as_ptr()),
            nShow: SW_HIDE.0,
            ..Default::default()
        };
        // SAFETY: `info` and the strings it points to live across the call.
        match unsafe { ShellExecuteExW(&mut info) } {
            Ok(()) => Ok(Asked::Restarted),
            Err(e) => Err(format!(
                "fsd wasn't started as administrator ({e}); following the watch paths \
                 folder by folder"
            )),
        }
    }

    #[cfg(test)]
    mod tests {
        #[test]
        fn arguments_survive_the_command_line() {
            assert_eq!(super::quoted("daemon"), "daemon");
            assert_eq!(
                super::quoted(r"C:\my dir\fs.toml"),
                r#""C:\my dir\fs.toml""#
            );
            assert_eq!(super::quoted(r"C:\dir\"), r"C:\dir\");
            assert_eq!(super::quoted(r"a b\"), r#""a b\\""#);
            assert_eq!(super::quoted(r#"a"b"#), r#""a\"b""#);
        }
    }
}

#[cfg(target_os = "linux")]
mod imp {
    use std::os::unix::process::CommandExt;

    use super::Asked;

    /// Whether fanotify may mark a file system: the capability is checked
    /// as the group is made.
    fn fanotify_allowed() -> bool {
        // SAFETY: plain syscall; the descriptor is closed at once.
        unsafe {
            let fd = libc::fanotify_init(
                libc::FAN_CLASS_NOTIF | libc::FAN_CLOEXEC | libc::FAN_REPORT_DFID_NAME,
                libc::O_RDONLY as libc::c_uint,
            );
            if fd >= 0 {
                libc::close(fd);
                return true;
            }
        }
        std::io::Error::last_os_error().raw_os_error() != Some(libc::EPERM)
    }

    pub(super) fn ask() -> Result<Asked, String> {
        if fanotify_allowed() {
            return Ok(Asked::Continue);
        }
        let exe = std::env::current_exe().map_err(|e| format!("this program's path: {e}"))?;
        let setcap = ["/usr/sbin/setcap", "/sbin/setcap", "/usr/bin/setcap"]
            .into_iter()
            .find(|p| std::path::Path::new(p).exists())
            .ok_or("setcap isn't installed (libcap2-bin or libcap)")?;
        let status = std::process::Command::new("pkexec")
            .arg(setcap)
            .arg("cap_sys_admin,cap_dac_read_search+ep")
            .arg(&exe)
            .status()
            .map_err(|e| format!("pkexec: {e}"))?;
        if !status.success() {
            return Err(format!(
                "{} wasn't given fanotify's capabilities (pkexec: {status}); following \
                 the watch paths folder by folder",
                exe.display()
            ));
        }
        // Capabilities apply from the program's next start.
        let e = std::process::Command::new(&exe)
            .args(std::env::args_os().skip(1))
            .arg("--elevated")
            .exec();
        Err(format!("cannot start {} again: {e}", exe.display()))
    }
}

#[cfg(not(any(windows, target_os = "linux")))]
mod imp {
    use super::Asked;

    /// FSEvents needs no rights.
    pub(super) fn ask() -> Result<Asked, String> {
        Ok(Asked::Continue)
    }
}
