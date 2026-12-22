//! What runs as the system's administrator: fsd's rules for the whole computer (`scripts::service`)
//! and the app asking it to change them.

use super::command;
use std::path::{Path, PathBuf};

/// Whether this program runs as an administrator: root on Unix, an elevated program (or the
/// system's own account, as a service is) on Windows.
pub fn is_admin() -> bool {
    #[cfg(unix)]
    {
        // SAFETY: geteuid has no preconditions and can't fail.
        unsafe { libc::geteuid() == 0 }
    }
    #[cfg(windows)]
    {
        // SAFETY: IsUserAnAdmin has no preconditions; it reads this process's token.
        #[allow(deprecated)]
        unsafe {
            windows::Win32::UI::Shell::IsUserAnAdmin().as_bool()
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        false
    }
}

/// Runs `program` as the system's administrator, which the system asks the user for, and gives
/// what it wrote to stdout: osascript's prompt on macOS, pkexec's on Linux, Windows' own on
/// Windows. Arguments are passed as they are, so they shouldn't need quoting on Windows (no `"`).
pub fn run_as_admin(program: &Path, args: &[String]) -> Result<String, String> {
    #[cfg(windows)]
    {
        elevated(program, args, true)
    }
    #[cfg(target_os = "macos")]
    {
        let quote = |s: &str| format!("'{}'", s.replace('\'', "'\\''"));
        let mut line = quote(&program.to_string_lossy());
        for a in args {
            line.push(' ');
            line.push_str(&quote(a));
        }
        let script = format!(
            "do shell script \"{}\" with administrator privileges without altering line endings",
            line.replace('\\', "\\\\").replace('"', "\\\"")
        );
        let out = command("osascript")
            .args(["-e", &script])
            .output()
            .map_err(|e| format!("Can't run osascript: {e}"))?;
        if out.status.success() {
            return Ok(String::from_utf8_lossy(&out.stdout).into_owned());
        }
        let said = String::from_utf8_lossy(&out.stderr);
        if said.contains("(-128)") {
            return Err(NOT_ALLOWED.into());
        }
        Err(said_or_code(&said, out.status))
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let out = command("pkexec")
            .arg(program)
            .args(args)
            .output()
            .map_err(|e| format!("Can't run pkexec, which asks for an administrator: {e}"))?;
        if out.status.success() {
            return Ok(String::from_utf8_lossy(&out.stdout).into_owned());
        }
        // pkexec's codes when the prompt is dismissed or refused.
        if matches!(out.status.code(), Some(126 | 127)) {
            return Err(NOT_ALLOWED.into());
        }
        Err(said_or_code(
            &String::from_utf8_lossy(&out.stderr),
            out.status,
        ))
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (program, args);
        Err("Can't ask for an administrator on this system.".into())
    }
}

#[cfg(unix)]
const NOT_ALLOWED: &str =
    "The system didn't get an administrator's permission, so nothing changed.";

#[cfg(any(unix, windows))]
fn said_or_code(said: &str, status: std::process::ExitStatus) -> String {
    let said = said.trim();
    if said.is_empty() {
        format!("it stopped with code {}", status.code().unwrap_or(-1))
    } else {
        said.to_string()
    }
}

/// Runs `program` with an administrator's permission through PowerShell, which can't capture
/// its output, so cmd sends it to files. `stdout`: give what it wrote there too.
#[cfg(windows)]
pub(super) fn elevated(program: &Path, args: &[String], stdout: bool) -> Result<String, String> {
    let tmp = std::env::temp_dir();
    let id = std::process::id();
    let err_file = tmp.join(format!("ferry-admin-{id}.err.txt"));
    let out_file = tmp.join(format!("ferry-admin-{id}.out.txt"));
    let mut line = format!("\"{}\"", program.display());
    for a in args {
        line.push_str(&format!(" \"{a}\""));
    }
    if stdout {
        line.push_str(&format!(" > \"{}\"", out_file.display()));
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
    let printed = std::fs::read_to_string(&out_file).unwrap_or_default();
    let _ = std::fs::remove_file(&err_file);
    let _ = std::fs::remove_file(&out_file);
    if out.status.success() {
        return Ok(printed);
    }
    let ps_err = String::from_utf8_lossy(&out.stderr);
    if ps_err.contains("canceled") || ps_err.contains("cancelled") {
        return Err("Windows didn't get an administrator's permission, so nothing changed.".into());
    }
    Err(if written.trim().is_empty() {
        said_or_code(&ps_err, out.status)
    } else {
        written.trim().to_string()
    })
}

/// Whether the folder `dir` holds only what an administrator put there, so a program running as
/// one may run its scripts: on Unix it and every folder above it belong to root (or this
/// program's user) and nobody else may write to them (a sticky folder above, as /tmp, can't
/// have it swapped), nor to anything in it, and nothing in it is a link; on Windows it's in
/// Program Files, which only administrators change. The folder, resolved, when it is.
pub fn admins_only(dir: &Path) -> Result<PathBuf, String> {
    let root = dir
        .canonicalize()
        .map_err(|e| format!("{}: {e}", dir.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        // SAFETY: geteuid has no preconditions and can't fail.
        let me = unsafe { libc::geteuid() };
        let check = |p: &Path, sticky_ok: bool| -> Result<(), String> {
            let m = std::fs::symlink_metadata(p).map_err(|e| format!("{}: {e}", p.display()))?;
            if m.file_type().is_symlink() {
                return Err(format!("{} is a link", p.display()));
            }
            if m.uid() != 0 && m.uid() != me {
                return Err(format!("{} doesn't belong to root", p.display()));
            }
            let mode = m.permissions().mode();
            if mode & 0o022 != 0 && !(sticky_ok && mode & 0o1000 != 0) {
                return Err(format!("others may change {}", p.display()));
            }
            Ok(())
        };
        check(&root, false)?;
        for up in root.ancestors().skip(1) {
            check(up, true)?;
        }
        let mut todo = vec![root.clone()];
        let mut seen = 0usize;
        while let Some(d) = todo.pop() {
            let es = std::fs::read_dir(&d).map_err(|e| format!("{}: {e}", d.display()))?;
            for e in es.flatten() {
                let p = e.path();
                check(&p, false)?;
                seen += 1;
                if seen > 100_000 {
                    return Err(format!("{} holds too many files to check", root.display()));
                }
                if e.file_type().is_ok_and(|t| t.is_dir()) {
                    todo.push(p);
                }
            }
        }
        Ok(root)
    }
    #[cfg(windows)]
    {
        let trusted = std::env::var_os("ProgramFiles")
            .map(PathBuf::from)
            .and_then(|p| p.canonicalize().ok())
            .ok_or("Can't tell where Program Files is.")?;
        if !root.starts_with(&trusted) {
            return Err(format!(
                "{} isn't inside {}",
                root.display(),
                trusted.display()
            ));
        }
        Ok(root)
    }
    #[cfg(not(any(unix, windows)))]
    {
        Err(format!("Can't check who may change {}.", root.display()))
    }
}
