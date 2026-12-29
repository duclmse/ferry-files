//! Running fsd under the system's service manager: the Windows SCM, systemd
//! on Linux, launchd on macOS.
//!
//! A service is either for one user (`Scope::User`: a systemd user unit or a
//! LaunchAgent, running as that user while they are signed in) or for the
//! whole computer (`Scope::System`: the SCM, a systemd system unit or a
//! LaunchDaemon, started at boot). Windows services are always `System`.
//!
//! A `System` service starts the daemon with `daemon --service`, which lets
//! every local user connect over IPC (see `api::ipc_server`).
//!
//!   fsd --config /path/config.toml install-service [--user | --system]
//!   fsd uninstall-service [--user | --system]
//!   fsd service-status [--user | --system]
//!   fsd restart-service [--user | --system]

use std::path::{Path, PathBuf};
use std::process::Command;

use crate::error::{AppError, Result};

/// Name of the Windows service, the systemd unit (`fs.daemon.service`) and, as
/// a launchd label, the job.
pub const SERVICE_NAME: &str = if cfg!(windows) {
    "FsDaemon"
} else {
    "fs.daemon"
};

/// What people see it called: Windows' list of services and systemd's.
const DISPLAY_NAME: &str = "Ferry Service";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    User,
    System,
}

impl Scope {
    /// Windows services belong to the computer; elsewhere a desktop user's
    /// index of their own files is the common case and needs no root.
    pub fn default_for_os() -> Scope {
        if cfg!(windows) {
            Scope::System
        } else {
            Scope::User
        }
    }
}

/// What `install` did, for the user.
#[derive(Debug)]
pub struct Installed {
    /// The unit or plist written, if the service manager uses one.
    pub file: Option<PathBuf>,
    pub notes: Vec<String>,
}

/// How long an fsd may take to save its index as it makes room for the service.
const STOP_WAIT: std::time::Duration = std::time::Duration::from_secs(60);

/// Stops the fsd that uses `config`'s index, if one does: the service would
/// refuse to start beside it. Returns a line about it for the user, unless it
/// was the service itself.
fn make_room(config: &Path, scope: Scope) -> Result<Option<String>> {
    use crate::stop::{Outcome, holder, is_running, stop};
    let data_dir = crate::config::load(config)?.data_dir;
    // The service reads a relative path from the config's folder.
    let data_dir = work_dir(config).join(data_dir);
    if !is_running(&data_dir) {
        return Ok(None);
    }
    let pid = holder(&data_dir);
    let who = pid.map(|p| format!(" (PID {p})")).unwrap_or_default();
    let is_service = status(scope).is_ok_and(|st| {
        let fact = |label: &str| st.facts.iter().find(|f| f.0 == label).map(|f| &f.1);
        match pid {
            Some(p) => fact("pid") == Some(&p.to_string()),
            None => fact("state").is_some_and(|s| s.starts_with("running")),
        }
    });
    match stop(&data_dir, STOP_WAIT) {
        Ok(Outcome::Stopped) if !is_service => Ok(Some(format!(
            "Stopped the fsd that was using this index{who}."
        ))),
        Ok(Outcome::Stopped | Outcome::NotRunning) => Ok(None),
        Ok(Outcome::Stopping) => Err(AppError::Service(format!(
            "the fsd using this index{who} is still saving it after {}s: try again once it has stopped",
            STOP_WAIT.as_secs()
        ))),
        Err(e) => Err(AppError::Service(format!(
            "another fsd{who} is using this index and could not be stopped: {e}"
        ))),
    }
}

/// The config file the installed service starts fsd with.
fn installed_config(scope: Scope) -> Option<PathBuf> {
    #[cfg(windows)]
    let args = {
        let _ = scope;
        windows::command_line()?
    };
    #[cfg(target_os = "macos")]
    let args = launchd::arguments(&std::fs::read_to_string(launchd::plist_path(scope).ok()?).ok()?);
    #[cfg(all(unix, not(target_os = "macos")))]
    let args = systemd::arguments(&std::fs::read_to_string(systemd::unit_path(scope).ok()?).ok()?);
    #[cfg(not(any(windows, unix)))]
    let args: Vec<String> = {
        let _ = scope;
        vec![]
    };
    config_arg(&args)
}

/// What follows `--config` in a command line.
fn config_arg(args: &[String]) -> Option<PathBuf> {
    let at = args.iter().position(|a| a == "--config" || a == "-c")?;
    args.get(at + 1).map(PathBuf::from)
}

/// One of fsd's registrations on systemd or launchd.
#[cfg_attr(windows, allow(dead_code))]
#[derive(Debug, Clone, PartialEq)]
struct Registration {
    /// The unit's or plist's file name.
    file: &'static str,
    config: Option<PathBuf>,
}

/// fsd's registrations in `dir`: `files` are the names it has had, the one
/// used now first. Under an earlier name only one that runs fsd counts, as
/// `fs.service` could be another program's.
#[cfg_attr(windows, allow(dead_code))]
fn registrations(
    dir: &Path,
    files: &[&'static str],
    arguments: fn(&str) -> Vec<String>,
) -> Vec<Registration> {
    let mut found = vec![];
    for (i, file) in files.iter().enumerate() {
        let Ok(text) = std::fs::read_to_string(dir.join(file)) else {
            continue;
        };
        let args = arguments(&text);
        let config = config_arg(&args);
        if i == 0 || (config.is_some() && args.iter().any(|a| a == "daemon")) {
            found.push(Registration { file, config });
        }
    }
    found
}

/// Which of `found` a new registration for `config` takes the place of:
/// `own`, the name `install-service` used before, as installing always
/// replaced its own, and any other for the same config. Another config's
/// fsd is left alone.
#[cfg_attr(windows, allow(dead_code))]
fn replaced(found: &[Registration], own: &str, config: &Path) -> Vec<&'static str> {
    found
        .iter()
        .filter(|r| !r.file.starts_with(SERVICE_NAME))
        .filter(|r| r.file == own || same_config(r, Some(config)))
        .map(|r| r.file)
        .collect()
}

/// The registrations `uninstall-service` removes: the one in use, and any
/// other for the same config.
#[cfg_attr(windows, allow(dead_code))]
fn removed(found: &[Registration]) -> Vec<&'static str> {
    let Some(first) = found.first() else {
        return vec![];
    };
    found
        .iter()
        .filter(|r| r.file == first.file || same_config(r, first.config.as_deref()))
        .map(|r| r.file)
        .collect()
}

#[cfg_attr(windows, allow(dead_code))]
fn same_config(r: &Registration, config: Option<&Path>) -> bool {
    let whole = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
    match (r.config.as_deref(), config) {
        (Some(a), Some(b)) => whole(a) == whole(b),
        _ => false,
    }
}

/// Splits a command line into words: double quotes group, and a backslash
/// keeps a quote (and with `escapes`, itself) as it is.
#[cfg_attr(target_os = "macos", allow(dead_code))]
fn words(line: &str, escapes: bool) -> Vec<String> {
    let mut out = vec![];
    let mut word = String::new();
    let (mut quoted, mut started) = (false, false);
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' if chars
                .peek()
                .is_some_and(|n| *n == '"' || (escapes && *n == '\\')) =>
            {
                word.extend(chars.next());
                started = true;
            }
            '"' => {
                quoted = !quoted;
                started = true;
            }
            c if c.is_whitespace() && !quoted => {
                if std::mem::take(&mut started) {
                    out.push(std::mem::take(&mut word));
                }
            }
            c => {
                word.push(c);
                started = true;
            }
        }
    }
    if started {
        out.push(word);
    }
    out
}

/// Registers fsd with the service manager and starts it. Installing again
/// replaces the earlier registration. Another fsd using the config's index is
/// stopped first; when it can't be, nothing changes.
pub fn install(exe: &Path, config: &Path, scope: Scope) -> Result<Installed> {
    #[cfg(windows)]
    windows_only(scope)?;
    let stopped = make_room(config, scope)?;
    let mut installed = register(exe, config, scope)?;
    installed.notes.splice(0..0, stopped);
    Ok(installed)
}

fn register(exe: &Path, config: &Path, scope: Scope) -> Result<Installed> {
    #[cfg(windows)]
    {
        let _ = scope;
        windows::install(exe, config)?;
        Ok(Installed {
            file: None,
            notes: vec![format!(
                "Runs as LocalSystem at boot. Stop it with `sc stop {SERVICE_NAME}`."
            )],
        })
    }
    #[cfg(target_os = "macos")]
    {
        launchd::install(exe, config, scope)
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        systemd::install(exe, config, scope)
    }
    #[cfg(not(any(windows, unix)))]
    {
        let _ = (exe, config, scope);
        Err(AppError::Service(
            "no service manager on this platform".into(),
        ))
    }
}

/// Stops the service and removes its registration.
pub fn uninstall(scope: Scope) -> Result<()> {
    #[cfg(windows)]
    {
        if scope == Scope::User {
            return Err(AppError::Service(
                "Windows services run for the whole computer; leave out --user".into(),
            ));
        }
        windows::uninstall()
    }
    #[cfg(target_os = "macos")]
    {
        launchd::uninstall(scope)
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        systemd::uninstall(scope)
    }
    #[cfg(not(any(windows, unix)))]
    {
        let _ = scope;
        Err(AppError::Service(
            "no service manager on this platform".into(),
        ))
    }
}

/// What the service manager says about the service.
#[derive(Debug, Default)]
pub struct Status {
    /// Labelled facts, in the order shown.
    pub facts: Vec<(&'static str, String)>,
    /// Things that look wrong, with what to do about them.
    pub warnings: Vec<String>,
}

impl Status {
    #[cfg_attr(windows, allow(dead_code))]
    fn fact(&mut self, label: &'static str, value: impl Into<String>) {
        let value = value.into();
        if !value.is_empty() {
            self.facts.push((label, value));
        }
    }
}

/// Asks the service manager whether the service is installed and running, and
/// which file and program it runs.
pub fn status(scope: Scope) -> Result<Status> {
    #[cfg(windows)]
    {
        windows_only(scope)?;
        windows::status()
    }
    #[cfg(target_os = "macos")]
    {
        launchd::status(scope)
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        systemd::status(scope)
    }
    #[cfg(not(any(windows, unix)))]
    {
        let _ = scope;
        Err(AppError::Service(
            "no service manager on this platform".into(),
        ))
    }
}

/// Stops the service and starts it again from its installed file, so a
/// service manager still holding an older or another registration under the
/// same name runs the installed one afterwards. Another fsd using its index is
/// stopped first, as `install` does. Returns lines for the user.
pub fn restart(scope: Scope) -> Result<Vec<String>> {
    #[cfg(windows)]
    windows_only(scope)?;
    let stopped = match installed_config(scope) {
        Some(config) => make_room(&config, scope)?,
        None => None,
    };
    start_again(scope)?;
    Ok(stopped.into_iter().collect())
}

fn start_again(scope: Scope) -> Result<()> {
    #[cfg(windows)]
    {
        let _ = scope;
        windows::restart()
    }
    #[cfg(target_os = "macos")]
    {
        launchd::restart(scope)
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        systemd::restart(scope)
    }
    #[cfg(not(any(windows, unix)))]
    {
        let _ = scope;
        Err(AppError::Service(
            "no service manager on this platform".into(),
        ))
    }
}

#[cfg(windows)]
fn windows_only(scope: Scope) -> Result<()> {
    if scope == Scope::User {
        return Err(AppError::Service(
            "Windows services run for the whole computer; leave out --user".into(),
        ));
    }
    Ok(())
}

/// The arguments the service manager starts fsd with.
fn daemon_args(config: &Path, scope: Scope) -> Vec<String> {
    let mut args = vec![
        "--config".to_owned(),
        config.to_string_lossy().into_owned(),
        "daemon".to_owned(),
    ];
    if scope == Scope::System {
        args.push("--service".to_owned());
    }
    args
}

/// Runs a service-manager command, turning a failure into its own words.
#[cfg_attr(windows, allow(dead_code))]
fn run(program: &str, args: &[&str]) -> Result<()> {
    capture(program, args).map(drop)
}

/// Runs a service-manager command and returns what it printed.
#[cfg_attr(windows, allow(dead_code))]
fn capture(program: &str, args: &[&str]) -> Result<String> {
    let out = Command::new(program)
        .args(args)
        .output()
        .map_err(|e| AppError::Service(format!("cannot run {program}: {e}")))?;
    if out.status.success() {
        return Ok(String::from_utf8_lossy(&out.stdout).into_owned());
    }
    let stderr = String::from_utf8_lossy(&out.stderr);
    Err(AppError::Service(format!(
        "`{program} {}` failed: {}",
        args.join(" "),
        stderr.trim()
    )))
}

#[cfg_attr(windows, allow(dead_code))]
fn home() -> Result<PathBuf> {
    std::env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .map(PathBuf::from)
        .ok_or_else(|| AppError::Service("HOME is not set".into()))
}

#[cfg_attr(windows, allow(dead_code))]
fn write_file(path: &Path, text: &str) -> Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)
            .map_err(|e| AppError::Service(format!("cannot create {}: {e}", dir.display())))?;
    }
    std::fs::write(path, text)
        .map_err(|e| AppError::Service(format!("cannot write {}: {e}", path.display())))
}

#[cfg_attr(windows, allow(dead_code))]
fn remove_file(path: &Path) -> Result<()> {
    std::fs::remove_file(path)
        .map_err(|e| AppError::Service(format!("cannot remove {}: {e}", path.display())))
}

/// The folder relative paths in the config are read from: the config's own,
/// since a service starts in `/` or `System32`.
#[cfg_attr(windows, allow(dead_code))]
fn work_dir(config: &Path) -> PathBuf {
    config
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("/"))
}

// ---------------------------------------------------------------------------
// systemd
// ---------------------------------------------------------------------------

#[cfg_attr(not(all(unix, not(target_os = "macos"))), allow(dead_code))]
mod systemd {
    use super::*;

    const UNIT: &str = "fs.daemon.service";
    /// What `install-service` named it before.
    const OWN_EARLIER: &str = "fsd.service";
    /// The last is `ferry.sh install fs`'s.
    const UNITS: [&str; 3] = [UNIT, OWN_EARLIER, "fs.service"];

    fn unit_dir(scope: Scope) -> Result<PathBuf> {
        Ok(match scope {
            Scope::System => PathBuf::from("/etc/systemd/system"),
            Scope::User => {
                let base = match std::env::var_os("XDG_CONFIG_HOME").filter(|d| !d.is_empty()) {
                    Some(d) => PathBuf::from(d),
                    None => home()?.join(".config"),
                };
                base.join("systemd/user")
            }
        })
    }

    /// The installed unit's file name, or the one an install would write.
    fn unit_name(scope: Scope) -> Result<&'static str> {
        let found = registrations(&unit_dir(scope)?, &UNITS, arguments);
        Ok(found.first().map_or(UNIT, |r| r.file))
    }

    pub(super) fn unit_path(scope: Scope) -> Result<PathBuf> {
        Ok(unit_dir(scope)?.join(unit_name(scope)?))
    }

    /// One word of `ExecStart=`: quoted, with systemd's specifier (`%`) and
    /// variable (`$`) characters doubled so they stay literal.
    pub(super) fn quote(word: &str) -> String {
        let mut out = String::with_capacity(word.len() + 2);
        out.push('"');
        for c in word.chars() {
            match c {
                '"' => out.push_str("\\\""),
                '\\' => out.push_str("\\\\"),
                '%' => out.push_str("%%"),
                '$' => out.push_str("$$"),
                c => out.push(c),
            }
        }
        out.push('"');
        out
    }

    /// The words of a unit file's `ExecStart=`: `quote` undone.
    pub(super) fn arguments(unit: &str) -> Vec<String> {
        unit.lines()
            .find_map(|l| l.strip_prefix("ExecStart="))
            .map(|line| words(line, true))
            .unwrap_or_default()
            .iter()
            .map(|w| w.replace("%%", "%").replace("$$", "$"))
            .collect()
    }

    pub(super) fn unit(exe: &Path, config: &Path, scope: Scope) -> String {
        let mut exec = quote(&exe.to_string_lossy());
        for a in daemon_args(config, scope) {
            exec.push(' ');
            exec.push_str(&quote(&a));
        }
        let wanted_by = match scope {
            Scope::System => "multi-user.target",
            Scope::User => "default.target",
        };
        let dir = work_dir(config).to_string_lossy().replace('%', "%%");
        // Type=notify: the daemon reports ready over sd_notify once its APIs
        // are up. TimeoutStopSec leaves time to flush the index on SIGTERM.
        format!(
            "[Unit]\n\
             Description={DISPLAY_NAME}\n\
             After=local-fs.target\n\
             \n\
             [Service]\n\
             Type=notify\n\
             ExecStart={exec}\n\
             WorkingDirectory={dir}\n\
             Restart=on-failure\n\
             RestartSec=5\n\
             TimeoutStopSec=60\n\
             \n\
             [Install]\n\
             WantedBy={wanted_by}\n"
        )
    }

    fn systemctl(scope: Scope, args: &[&str]) -> Result<()> {
        systemctl_out(scope, args).map(drop)
    }

    fn systemctl_out(scope: Scope, args: &[&str]) -> Result<String> {
        let mut all = Vec::with_capacity(args.len() + 1);
        if scope == Scope::User {
            all.push("--user");
        }
        all.extend_from_slice(args);
        capture("systemctl", &all)
    }

    /// `systemctl show`'s `Key=value` lines.
    pub(super) fn show_value<'a>(text: &'a str, key: &str) -> &'a str {
        text.lines()
            .find_map(|l| l.strip_prefix(key)?.strip_prefix('='))
            .unwrap_or("")
    }

    /// The program and arguments in `ExecStart`'s `argv[]=… ;` part.
    pub(super) fn exec_argv(exec_start: &str) -> &str {
        exec_start
            .split_once("argv[]=")
            .map_or(exec_start, |(_, rest)| {
                rest.split(" ;").next().unwrap_or(rest)
            })
            .trim()
    }

    pub(super) fn status(scope: Scope) -> Result<Status> {
        let path = unit_path(scope)?;
        let text = systemctl_out(
            scope,
            &[
                "show",
                unit_name(scope)?,
                "-p",
                "LoadState,ActiveState,SubState,MainPID,ExecStart,FragmentPath",
            ],
        )?;
        let mut st = Status::default();
        let load = show_value(&text, "LoadState");
        if load == "not-found" {
            st.fact("state", "not installed");
            if path.exists() {
                st.warnings.push(format!(
                    "{} exists but systemd hasn't read it: `fsd restart-service` loads it",
                    path.display()
                ));
            }
            return Ok(st);
        }
        st.fact(
            "state",
            format!(
                "{} ({})",
                show_value(&text, "ActiveState"),
                show_value(&text, "SubState")
            ),
        );
        let pid = show_value(&text, "MainPID");
        if pid != "0" {
            st.fact("pid", pid);
        }
        st.fact("runs", exec_argv(show_value(&text, "ExecStart")));
        let loaded = show_value(&text, "FragmentPath");
        st.fact("unit", loaded);
        if !loaded.is_empty() && Path::new(loaded) != path {
            st.warnings.push(format!(
                "systemd runs {loaded}, not {}, which install-service writes",
                path.display()
            ));
        }
        Ok(st)
    }

    pub(super) fn restart(scope: Scope) -> Result<()> {
        let path = unit_path(scope)?;
        if !path.exists() {
            return Err(AppError::Service(format!(
                "no service installed at {}; install it with `fsd install-service`",
                path.display()
            )));
        }
        // The unit file may have changed since systemd last read it.
        systemctl(scope, &["daemon-reload"])?;
        systemctl(scope, &["restart", unit_name(scope)?])
    }

    pub(super) fn install(exe: &Path, config: &Path, scope: Scope) -> Result<Installed> {
        let dir = unit_dir(scope)?;
        let earlier = replaced(&registrations(&dir, &UNITS, arguments), OWN_EARLIER, config);
        let path = dir.join(UNIT);
        let was_there = path.exists();
        write_file(&path, &unit(exe, config, scope))?;
        let started = (|| {
            // `disable --now` waits for it to save its index and let go of it.
            for old in &earlier {
                systemctl(scope, &["disable", "--now", old])?;
            }
            systemctl(scope, &["daemon-reload"])?;
            systemctl(scope, &["enable", UNIT])?;
            // `restart`, not `start`: a reinstall must pick up the new unit.
            systemctl(scope, &["restart", UNIT])
        })();
        if let Err(e) = started {
            // Someone whose fsd worked until now keeps the one they had.
            if !earlier.is_empty() && !was_there {
                let _ = systemctl(scope, &["disable", "--now", UNIT]);
                let _ = remove_file(&path);
                let _ = systemctl(scope, &["daemon-reload"]);
                for old in &earlier {
                    let _ = systemctl(scope, &["enable", "--now", old]);
                }
            }
            return Err(e);
        }
        let mut notes = vec![];
        for old in &earlier {
            remove_file(&dir.join(old))?;
            notes.push(format!("Replaced the earlier service {old}."));
        }
        if !earlier.is_empty() {
            systemctl(scope, &["daemon-reload"])?;
        }
        match scope {
            Scope::User => {
                notes.push("Runs while you are signed in. To keep it running after you sign out: `loginctl enable-linger`.".into());
                notes.push(format!("Logs: `journalctl --user -u {SERVICE_NAME}`."));
            }
            Scope::System => {
                notes.push(format!(
                    "Runs as root at boot. Logs: `journalctl -u {SERVICE_NAME}`."
                ));
            }
        }
        Ok(Installed {
            file: Some(path),
            notes,
        })
    }

    pub(super) fn uninstall(scope: Scope) -> Result<()> {
        let dir = unit_dir(scope)?;
        let units = removed(&registrations(&dir, &UNITS, arguments));
        if units.is_empty() {
            return Err(AppError::Service(format!(
                "no service installed at {}",
                dir.join(UNIT).display()
            )));
        }
        for unit in units {
            // Not installed as running is fine; the unit still goes.
            let _ = systemctl(scope, &["disable", "--now", unit]);
            remove_file(&dir.join(unit))?;
        }
        systemctl(scope, &["daemon-reload"])
    }
}

// ---------------------------------------------------------------------------
// launchd
// ---------------------------------------------------------------------------

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
mod launchd {
    use super::*;

    const LABEL: &str = "fs.daemon";
    const PLIST: &str = "fs.daemon.plist";
    /// What `install-service` named it before.
    const OWN_EARLIER: &str = "fs.fsd.plist";
    /// The last is `ferry.sh install fs`'s.
    const PLISTS: [&str; 3] = [PLIST, OWN_EARLIER, "com.fs.daemon.plist"];

    fn plist_dir(scope: Scope) -> Result<PathBuf> {
        Ok(match scope {
            Scope::System => PathBuf::from("/Library/LaunchDaemons"),
            Scope::User => home()?.join("Library/LaunchAgents"),
        })
    }

    /// The installed plist's file name, or the one an install would write.
    fn plist_name(scope: Scope) -> Result<&'static str> {
        let found = registrations(&plist_dir(scope)?, &PLISTS, arguments);
        Ok(found.first().map_or(PLIST, |r| r.file))
    }

    pub(super) fn plist_path(scope: Scope) -> Result<PathBuf> {
        Ok(plist_dir(scope)?.join(plist_name(scope)?))
    }

    /// The label of the job in a plist of ours, which is named after it.
    fn label(plist: &'static str) -> &'static str {
        plist.strip_suffix(".plist").unwrap_or(plist)
    }

    /// Stops a job, and waits until launchd has let go of it: it may still be
    /// saving its index (ExitTimeOut is 60 s), which the next fsd needs.
    fn bootout(domain: &str, label: &str) {
        let target = format!("{domain}/{label}");
        let _ = run("launchctl", &["bootout", &target]);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(65);
        while std::time::Instant::now() < deadline
            && capture("launchctl", &["print", &target]).is_ok()
        {
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
    }

    fn log_path(scope: Scope) -> Result<PathBuf> {
        Ok(match scope {
            Scope::System => PathBuf::from("/Library/Logs/fsd.log"),
            Scope::User => home()?.join("Library/Logs/fsd.log"),
        })
    }

    pub(super) fn xml_escape(s: &str) -> String {
        s.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
            .replace('"', "&quot;")
    }

    /// A plist's `ProgramArguments`, as `plist` writes them.
    pub(super) fn arguments(plist: &str) -> Vec<String> {
        let array = plist
            .split_once("<key>ProgramArguments</key>")
            .and_then(|(_, rest)| rest.split_once("</array>"))
            .map_or("", |(array, _)| array);
        array
            .split("<string>")
            .skip(1)
            .filter_map(|s| s.split_once("</string>"))
            .map(|(s, _)| {
                s.replace("&lt;", "<")
                    .replace("&gt;", ">")
                    .replace("&quot;", "\"")
                    .replace("&apos;", "'")
                    .replace("&amp;", "&")
            })
            .collect()
    }

    pub(super) fn plist(exe: &Path, config: &Path, scope: Scope, log: &Path) -> String {
        let s = |v: &str| format!("<string>{}</string>", xml_escape(v));
        let mut args = vec![s(&exe.to_string_lossy())];
        args.extend(daemon_args(config, scope).iter().map(|a| s(a)));
        // KeepAlive restarts it after a crash but not after a clean stop.
        // ProcessType Standard: the default throttles a background job's CPU
        // and disk, which would slow searches. ExitTimeOut leaves time to
        // flush the index on SIGTERM.
        format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
             <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
             <plist version=\"1.0\">\n\
             <dict>\n\
             \t<key>Label</key>{label}\n\
             \t<key>ProgramArguments</key>\n\
             \t<array>\n\t\t{args}\n\t</array>\n\
             \t<key>WorkingDirectory</key>{dir}\n\
             \t<key>RunAtLoad</key><true/>\n\
             \t<key>KeepAlive</key>\n\
             \t<dict><key>SuccessfulExit</key><false/></dict>\n\
             \t<key>ProcessType</key><string>Standard</string>\n\
             \t<key>ExitTimeOut</key><integer>60</integer>\n\
             \t<key>StandardErrorPath</key>{log}\n\
             </dict>\n\
             </plist>\n",
            label = s(LABEL),
            args = args.join("\n\t\t"),
            dir = s(&work_dir(config).to_string_lossy()),
            log = s(&log.to_string_lossy()),
        )
    }

    /// launchctl's domain: the signed-in user's GUI session, or the system.
    fn domain(scope: Scope) -> Result<String> {
        match scope {
            Scope::System => Ok("system".into()),
            Scope::User => {
                let out = Command::new("id")
                    .arg("-u")
                    .output()
                    .map_err(|e| AppError::Service(format!("cannot run id: {e}")))?;
                let uid = String::from_utf8_lossy(&out.stdout).trim().to_owned();
                if uid.is_empty() {
                    return Err(AppError::Service("cannot tell the user id".into()));
                }
                Ok(format!("gui/{uid}"))
            }
        }
    }

    pub(super) fn install(exe: &Path, config: &Path, scope: Scope) -> Result<Installed> {
        let dir = plist_dir(scope)?;
        let path = dir.join(PLIST);
        let log = log_path(scope)?;
        let domain = domain(scope)?;
        let earlier = replaced(
            &registrations(&dir, &PLISTS, arguments),
            OWN_EARLIER,
            config,
        );
        let was_there = path.exists();
        write_file(&path, &plist(exe, config, scope, &log))?;
        // A job already loaded refuses a second bootstrap.
        bootout(&domain, LABEL);
        for old in &earlier {
            bootout(&domain, label(old));
        }
        if let Err(e) = bootstrap(&domain, &path) {
            // Someone whose fsd worked until now keeps the one they had.
            if !earlier.is_empty() && !was_there {
                let _ = remove_file(&path);
                for old in &earlier {
                    let _ = bootstrap(&domain, &dir.join(old));
                }
            }
            return Err(e);
        }
        let mut notes = vec![];
        for old in &earlier {
            remove_file(&dir.join(old))?;
            notes.push(format!("Replaced the earlier service {}.", label(old)));
        }
        notes.extend([
            format!("Errors before logging starts go to {}.", log.display()),
            "macOS keeps background programs out of Desktop, Documents, Downloads, other \
                 apps' data, cloud folders, the Photos, Music and TV libraries and other \
                 disks, and fsd stays out of them: to index \
                 them, add fsd under System Settings > Privacy & Security > Full Disk Access."
                .into(),
        ]);
        Ok(Installed {
            file: Some(path),
            notes,
        })
    }

    /// What `launchctl print` says about a job.
    #[derive(Debug, Default, PartialEq)]
    pub(super) struct Job {
        pub path: String,
        pub state: String,
        pub pid: String,
        pub arguments: Vec<String>,
    }

    /// Reads `launchctl print`'s top-level `key = value` lines (one tab in)
    /// and the `arguments = { … }` block. Apple doesn't promise this format,
    /// so whatever isn't found stays empty.
    pub(super) fn parse_print(text: &str) -> Job {
        let mut job = Job::default();
        let mut in_args = false;
        for line in text.lines() {
            if in_args {
                match line.strip_prefix("\t\t") {
                    Some(arg) => job.arguments.push(arg.to_owned()),
                    None => in_args = false,
                }
                continue;
            }
            let Some(line) = line.strip_prefix('\t').filter(|l| !l.starts_with('\t')) else {
                continue;
            };
            let Some((key, value)) = line.split_once(" = ") else {
                continue;
            };
            match key {
                "path" => job.path = value.to_owned(),
                "state" => job.state = value.to_owned(),
                "pid" => job.pid = value.to_owned(),
                "arguments" if value == "{" => in_args = true,
                _ => {}
            }
        }
        job
    }

    pub(super) fn status(scope: Scope) -> Result<Status> {
        let path = plist_path(scope)?;
        let domain = domain(scope)?;
        let label = label(plist_name(scope)?);
        let mut st = Status::default();
        let Ok(text) = capture("launchctl", &["print", &format!("{domain}/{label}")]) else {
            if path.exists() {
                st.fact("state", "not loaded");
                st.fact("plist", path.to_string_lossy());
                st.warnings.push(
                    "installed but launchd isn't running it: `fsd restart-service` starts it"
                        .into(),
                );
            } else {
                st.fact("state", "not installed");
            }
            return Ok(st);
        };
        let job = parse_print(&text);
        st.fact("state", job.state.clone());
        st.fact("pid", job.pid.clone());
        st.fact("runs", job.arguments.join(" "));
        st.fact("plist", job.path.clone());
        if !path.exists() {
            st.warnings.push(format!(
                "launchd runs {label} from {}, but {} isn't there: \
                 `fsd uninstall-service` can't remove it; `launchctl bootout {domain}/{label}` does",
                job.path,
                path.display()
            ));
        } else if !job.path.is_empty() && Path::new(&job.path) != path {
            st.warnings.push(format!(
                "launchd runs another {label}, from {}, not the installed {}: \
                 `fsd restart-service` puts the installed one back",
                job.path,
                path.display()
            ));
        }
        Ok(st)
    }

    pub(super) fn restart(scope: Scope) -> Result<()> {
        let path = plist_path(scope)?;
        if !path.exists() {
            return Err(AppError::Service(format!(
                "no service installed at {}; install it with `fsd install-service`",
                path.display()
            )));
        }
        let domain = domain(scope)?;
        // `kickstart -k` would restart whichever plist is loaded under the
        // label; bootout and bootstrap load the installed one.
        bootout(&domain, label(plist_name(scope)?));
        bootstrap(&domain, &path)
    }

    /// Loads the job. The old one may still be flushing its index (ExitTimeOut
    /// is 60 s), and launchd refuses the label until it is gone.
    fn bootstrap(domain: &str, path: &Path) -> Result<()> {
        let path = path.to_string_lossy();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(65);
        loop {
            match run("launchctl", &["bootstrap", domain, &path]) {
                Ok(()) => return Ok(()),
                Err(e) if std::time::Instant::now() >= deadline => return Err(e),
                Err(_) => std::thread::sleep(std::time::Duration::from_millis(500)),
            }
        }
    }

    pub(super) fn uninstall(scope: Scope) -> Result<()> {
        let dir = plist_dir(scope)?;
        let plists = removed(&registrations(&dir, &PLISTS, arguments));
        if plists.is_empty() {
            return Err(AppError::Service(format!(
                "no service installed at {}",
                dir.join(PLIST).display()
            )));
        }
        let domain = domain(scope)?;
        for plist in plists {
            bootout(&domain, label(plist));
            remove_file(&dir.join(plist))?;
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Windows SCM
// ---------------------------------------------------------------------------

/// Registers `SERVICE_ACCEPT_PRESHUTDOWN` so the SCM gives ~20s for a clean
/// index flush before force-terminating, instead of the 5s given for SHUTDOWN.
#[cfg(target_os = "windows")]
pub mod windows {
    use std::ffi::OsString;
    use std::path::PathBuf;
    use std::sync::OnceLock;
    use std::time::{Duration, Instant};

    use tokio_util::sync::CancellationToken;
    use windows_service::{
        define_windows_service,
        service::{
            ServiceAccess, ServiceControl, ServiceControlAccept, ServiceErrorControl,
            ServiceExitCode, ServiceInfo, ServiceStartType, ServiceState, ServiceStatus,
            ServiceType,
        },
        service_control_handler::{self, ServiceControlHandlerResult},
        service_dispatcher,
        service_manager::{ServiceManager, ServiceManagerAccess},
    };

    use super::{DISPLAY_NAME, SERVICE_NAME, Scope, daemon_args};
    use crate::daemon::RunOptions;
    use crate::error::{AppError, Result};

    const DESCRIPTION: &str = "Keeps the index of files that Ferry's searches use up to date.";

    // Config path is stashed here before the SCM dispatcher hijacks the thread.
    static CONFIG_PATH: OnceLock<PathBuf> = OnceLock::new();

    define_windows_service!(ffi_service_main, service_main);

    fn err(what: &str, e: impl std::fmt::Display) -> AppError {
        AppError::Service(format!("{what}: {e}"))
    }

    /// Called from `main` when `daemon --service` is passed.
    /// Hands control to the Windows SCM dispatcher; returns only after the service stops.
    pub fn run_as_service(config_path: PathBuf) -> Result<()> {
        CONFIG_PATH
            .set(config_path)
            .map_err(|_| AppError::Service("CONFIG_PATH already set".into()))?;
        service_dispatcher::start(SERVICE_NAME, ffi_service_main)
            .map_err(|e| err("service dispatcher", e))
    }

    fn service_main(_args: Vec<OsString>) {
        if let Err(e) = run_service() {
            tracing::error!("Windows service error: {e}");
        }
    }

    fn run_service() -> Result<()> {
        let shutdown = CancellationToken::new();
        let shutdown_svc = shutdown.clone();

        let status_handle = service_control_handler::register(SERVICE_NAME, move |control| {
            match control {
                // PRESHUTDOWN fires first and gives ~20s - enough to flush the index.
                // Cancelling the token triggers daemon graceful shutdown (flush + commit).
                ServiceControl::Preshutdown | ServiceControl::Stop | ServiceControl::Shutdown => {
                    shutdown_svc.cancel();
                    ServiceControlHandlerResult::NoError
                }
                ServiceControl::Interrogate => ServiceControlHandlerResult::NoError,
                _ => ServiceControlHandlerResult::NotImplemented,
            }
        })
        .map_err(|e| err("register service handler", e))?;

        set_status(
            &status_handle,
            ServiceState::Running,
            ServiceControlAccept::STOP | ServiceControlAccept::PRESHUTDOWN,
            ServiceExitCode::Win32(0),
        );

        let config_path = CONFIG_PATH
            .get()
            .cloned()
            .unwrap_or_else(|| PathBuf::from("config.toml"));

        let rt = tokio::runtime::Runtime::new().map_err(|e| err("tokio runtime", e))?;

        let opts = RunOptions {
            system_service: true,
        };
        let exit_code = rt.block_on(async move {
            match crate::daemon::run_with_options(config_path, shutdown, opts).await {
                Ok(()) => ServiceExitCode::Win32(0),
                Err(e) => {
                    tracing::error!("daemon error: {e}");
                    ServiceExitCode::ServiceSpecific(1)
                }
            }
        });

        set_status(
            &status_handle,
            ServiceState::Stopped,
            ServiceControlAccept::empty(),
            exit_code,
        );
        Ok(())
    }

    fn set_status(
        handle: &service_control_handler::ServiceStatusHandle,
        state: ServiceState,
        controls: ServiceControlAccept,
        exit: ServiceExitCode,
    ) {
        let _ = handle.set_service_status(ServiceStatus {
            service_type: ServiceType::OWN_PROCESS,
            current_state: state,
            controls_accepted: controls,
            exit_code: exit,
            checkpoint: 0,
            wait_hint: Duration::from_secs(30),
            process_id: None,
        });
    }

    /// Registers the service with the SCM and starts it. An existing
    /// registration is replaced, so a reinstall picks up a new path.
    pub fn install(exe_path: &std::path::Path, config_path: &std::path::Path) -> Result<()> {
        let manager = ServiceManager::local_computer(
            None::<&str>,
            ServiceManagerAccess::CONNECT | ServiceManagerAccess::CREATE_SERVICE,
        )
        .map_err(|e| err("open service manager (run as administrator)", e))?;

        if manager
            .open_service(SERVICE_NAME, ServiceAccess::QUERY_STATUS)
            .is_ok()
        {
            uninstall()?;
        }

        let service = manager
            .create_service(
                &service_info(exe_path, config_path),
                ServiceAccess::CHANGE_CONFIG | ServiceAccess::START,
            )
            .map_err(|e| err("create service", e))?;
        service
            .set_description(DESCRIPTION)
            .map_err(|e| err("set description", e))?;
        service
            .start::<&str>(&[])
            .map_err(|e| err("start service", e))?;
        tracing::info!("service '{}' installed", SERVICE_NAME);
        Ok(())
    }

    /// The executable and its arguments stay separate: windows-service quotes
    /// each one, so a whole command line passed as the path became a single
    /// quoted "file name" and the service could never start.
    fn service_info(exe_path: &std::path::Path, config_path: &std::path::Path) -> ServiceInfo {
        ServiceInfo {
            name: OsString::from(SERVICE_NAME),
            display_name: OsString::from(DISPLAY_NAME),
            service_type: ServiceType::OWN_PROCESS,
            start_type: ServiceStartType::AutoStart,
            error_control: ServiceErrorControl::Normal,
            executable_path: exe_path.to_path_buf(),
            launch_arguments: daemon_args(config_path, Scope::System)
                .into_iter()
                .map(OsString::from)
                .collect(),
            dependencies: vec![],
            account_name: None,
            account_password: None,
        }
    }

    fn wait_stopped(svc: &windows_service::service::Service) -> Result<()> {
        let deadline = Instant::now() + Duration::from_secs(40);
        while Instant::now() < deadline {
            match svc.query_status() {
                Ok(s) if s.current_state == ServiceState::Stopped => return Ok(()),
                Ok(_) => std::thread::sleep(Duration::from_millis(250)),
                Err(e) => return Err(err("query service", e)),
            }
        }
        Err(AppError::Service(
            "the service is still stopping after 40 s".into(),
        ))
    }

    pub fn status() -> Result<super::Status> {
        let manager = ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT)
            .map_err(|e| err("open service manager", e))?;
        let mut st = super::Status::default();
        let Ok(svc) = manager.open_service(
            SERVICE_NAME,
            ServiceAccess::QUERY_STATUS | ServiceAccess::QUERY_CONFIG,
        ) else {
            st.facts.push(("state", "not installed".into()));
            return Ok(st);
        };
        let status = svc.query_status().map_err(|e| err("query service", e))?;
        st.facts.push((
            "state",
            format!("{:?}", status.current_state).to_lowercase(),
        ));
        if let Some(pid) = status.process_id {
            st.facts.push(("pid", pid.to_string()));
        }
        let config = svc.query_config().map_err(|e| err("query service", e))?;
        st.facts.push((
            "runs",
            config.executable_path.to_string_lossy().into_owned(),
        ));
        Ok(st)
    }

    /// The words of the command the installed service runs.
    pub fn command_line() -> Option<Vec<String>> {
        let manager =
            ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT).ok()?;
        let svc = manager
            .open_service(SERVICE_NAME, ServiceAccess::QUERY_CONFIG)
            .ok()?;
        let config = svc.query_config().ok()?;
        Some(super::words(
            &config.executable_path.to_string_lossy(),
            false,
        ))
    }

    pub fn restart() -> Result<()> {
        let manager = ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT)
            .map_err(|e| err("open service manager (run as administrator)", e))?;
        let svc = manager
            .open_service(
                SERVICE_NAME,
                ServiceAccess::QUERY_STATUS | ServiceAccess::STOP | ServiceAccess::START,
            )
            .map_err(|e| err("open service (is it installed?)", e))?;
        let status = svc.query_status().map_err(|e| err("query service", e))?;
        if status.current_state != ServiceState::Stopped {
            // Already stopping is fine; the wait covers it.
            let _ = svc.stop();
            wait_stopped(&svc)?;
        }
        svc.start::<&str>(&[]).map_err(|e| err("start service", e))
    }

    /// Stops the service, waits for it to flush its index, and removes it.
    pub fn uninstall() -> Result<()> {
        let manager = ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT)
            .map_err(|e| err("open service manager (run as administrator)", e))?;

        let svc = manager
            .open_service(
                SERVICE_NAME,
                ServiceAccess::QUERY_STATUS | ServiceAccess::STOP | ServiceAccess::DELETE,
            )
            .map_err(|e| err("open service", e))?;

        let status = svc.query_status().map_err(|e| err("query service", e))?;
        if status.current_state != ServiceState::Stopped {
            // Already stopping is fine; the wait below covers it. A service
            // still stopping is deleted anyway, as before.
            let _ = svc.stop();
            let _ = wait_stopped(&svc);
        }

        svc.delete().map_err(|e| err("delete service", e))?;
        // The SCM removes the entry once the last handle closes; a reinstall
        // right after must not find it still marked for deletion.
        drop(svc);
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline
            && manager
                .open_service(SERVICE_NAME, ServiceAccess::QUERY_STATUS)
                .is_ok()
        {
            std::thread::sleep(Duration::from_millis(100));
        }
        tracing::info!("service '{}' uninstalled", SERVICE_NAME);
        Ok(())
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn path_and_arguments_are_separate() {
            let info = service_info(
                std::path::Path::new(r"C:\Program Files\fs\fsd.exe"),
                std::path::Path::new(r"C:\ProgramData\fs\config.toml"),
            );
            assert_eq!(
                info.executable_path,
                PathBuf::from(r"C:\Program Files\fs\fsd.exe")
            );
            assert_eq!(
                info.launch_arguments,
                [
                    "--config",
                    r"C:\ProgramData\fs\config.toml",
                    "daemon",
                    "--service"
                ]
                .map(OsString::from)
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_system_service_shares_ipc() {
        let cfg = Path::new("/etc/fs/config.toml");
        assert!(!daemon_args(cfg, Scope::User).contains(&"--service".to_owned()));
        assert_eq!(
            daemon_args(cfg, Scope::System),
            ["--config", "/etc/fs/config.toml", "daemon", "--service"]
        );
    }

    #[test]
    fn systemd_words_keep_spaces_and_specifiers_literal() {
        assert_eq!(systemd::quote("/opt/my fs/fsd"), "\"/opt/my fs/fsd\"");
        assert_eq!(systemd::quote(r#"a"b\c%d$e"#), r#""a\"b\\c%%d$$e""#);
    }

    #[test]
    fn systemd_unit_runs_the_daemon_from_the_config_folder() {
        let unit = systemd::unit(
            Path::new("/usr/local/bin/fsd"),
            Path::new("/home/me/.config/fs/config.toml"),
            Scope::User,
        );
        assert!(unit.contains(
            "ExecStart=\"/usr/local/bin/fsd\" \"--config\" \"/home/me/.config/fs/config.toml\" \"daemon\"\n"
        ));
        assert!(unit.contains("WorkingDirectory=/home/me/.config/fs\n"));
        assert!(unit.contains("Type=notify\n"));
        assert!(unit.contains("WantedBy=default.target\n"));

        let system = systemd::unit(
            Path::new("/usr/bin/fsd"),
            Path::new("/etc/fs/config.toml"),
            Scope::System,
        );
        assert!(system.contains("\"daemon\" \"--service\"\n"));
        assert!(system.contains("WantedBy=multi-user.target\n"));
    }

    #[test]
    fn the_installed_config_is_read_back() {
        let exe = Path::new("/opt/A & B/fsd");
        for config in [r#"/home/me/50% "fs" $x/c\d.toml"#, "/etc/fs/config.toml"] {
            let unit = systemd::unit(exe, Path::new(config), Scope::User);
            let plist = launchd::plist(exe, Path::new(config), Scope::User, Path::new("/l"));
            for args in [systemd::arguments(&unit), launchd::arguments(&plist)] {
                assert_eq!(args[0], "/opt/A & B/fsd");
                assert_eq!(config_arg(&args), Some(PathBuf::from(config)));
            }
        }
        // As the SCM gives it.
        let line = r#""C:\Program Files\fs\fsd.exe" --config C:\ProgramData\fs\c.toml daemon"#;
        assert_eq!(
            config_arg(&words(line, false)),
            Some(PathBuf::from(r"C:\ProgramData\fs\c.toml"))
        );
        assert_eq!(config_arg(&systemd::arguments("[Unit]\n")), None);
        assert_eq!(config_arg(&launchd::arguments("<dict/>")), None);
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn another_fsd_makes_room_for_the_service() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("config.toml");
        // A relative data folder is the config folder's, as it is to the service.
        std::fs::write(
            &config,
            "watch_paths = []\ndata_dir = \"index\"\nlog_dir = \"logs\"\n",
        )
        .unwrap();
        let data = dir.path().join("index");
        std::fs::create_dir(&data).unwrap();
        let lock = data.join("fs.lock");
        std::fs::write(&lock, "").unwrap();
        assert_eq!(make_room(&config, Scope::User).unwrap(), None);

        let mut other = Command::new(std::env::current_exe().unwrap())
            .args(["--ignored", "--exact", "stop::tests::hold_a_lock"])
            .env("FSD_TEST_HOLD", &lock)
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let start = std::time::Instant::now();
        while !crate::stop::is_running(&data) && start.elapsed().as_secs() < 20 {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let said = make_room(&config, Scope::User);
        let _ = other.kill();
        other.wait().unwrap();
        let said = said.unwrap().unwrap();
        assert!(said.contains(&format!("(PID {})", other.id())), "{said}");
        assert!(!crate::stop::is_running(&data));
    }

    #[test]
    fn user_unit_goes_under_xdg_config_home() {
        // SAFETY: only this test touches XDG_CONFIG_HOME, and Rust's own reads of the environment
        // wait for its writes.
        unsafe { std::env::set_var("XDG_CONFIG_HOME", "/tmp/xdg") };
        let p = systemd::unit_path(Scope::User).unwrap();
        // SAFETY: as above.
        unsafe { std::env::remove_var("XDG_CONFIG_HOME") };
        assert_eq!(p, PathBuf::from("/tmp/xdg/systemd/user/fs.daemon.service"));
        assert_eq!(
            systemd::unit_path(Scope::System).unwrap(),
            PathBuf::from("/etc/systemd/system/fs.daemon.service")
        );
    }

    #[test]
    fn earlier_names_are_found_and_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let files = ["fs.daemon.service", "fsd.service", "fs.service"];
        let find = || registrations(dir.path(), &files, systemd::arguments);
        let put = |file: &str, config: &str| {
            let text = format!("ExecStart=/bin/fsd --config {config} daemon\n");
            std::fs::write(dir.path().join(file), text).unwrap();
        };
        assert!(find().is_empty());
        assert!(removed(&find()).is_empty());

        // Another program's fs.service isn't ours.
        std::fs::write(dir.path().join("fs.service"), "ExecStart=/bin/other\n").unwrap();
        assert!(find().is_empty());

        // Installing replaces its own earlier name whatever the config, and
        // the script's only for the same one.
        put("fsd.service", "/a.toml");
        put("fs.service", "/b.toml");
        let own = files[1];
        assert_eq!(replaced(&find(), own, Path::new("/c.toml")), [own]);
        assert_eq!(
            replaced(&find(), own, Path::new("/b.toml")),
            [own, "fs.service"]
        );
        assert_eq!(removed(&find()), [own]);

        put("fs.daemon.service", "/b.toml");
        assert_eq!(find()[0].file, "fs.daemon.service");
        assert_eq!(replaced(&find(), own, Path::new("/c.toml")), [own]);
        assert_eq!(removed(&find()), ["fs.daemon.service", "fs.service"]);
    }

    #[test]
    fn launchctl_print_gives_the_loaded_plist_and_program() {
        let text = "gui/501/fs.daemon = {\n\tactive count = 1\n\tpath = /x/fs.daemon.plist\n\
                    \tstate = running\n\n\tprogram = /x/fsd\n\targuments = {\n\
                    \t\t/x/fsd\n\t\t--config\n\t\t/x/config.toml\n\t\tdaemon\n\t}\n\n\
                    \tenvironment = {\n\t\tA => b\n\t}\n\tpid = 33934\n\
                    \tendpoints = {\n\t\tpath = /nested\n\t}\n}\n";
        assert_eq!(
            launchd::parse_print(text),
            launchd::Job {
                path: "/x/fs.daemon.plist".into(),
                state: "running".into(),
                pid: "33934".into(),
                arguments: ["/x/fsd", "--config", "/x/config.toml", "daemon"]
                    .map(String::from)
                    .into(),
            }
        );
    }

    #[test]
    fn systemctl_show_values_and_command_line() {
        let text = "LoadState=loaded\nActiveState=active\nMainPID=812\n\
                    ExecStart={ path=/usr/bin/fsd ; argv[]=/usr/bin/fsd --config /etc/fs/config.toml daemon ; ignore_errors=no ; pid=812 }\n";
        assert_eq!(systemd::show_value(text, "MainPID"), "812");
        assert_eq!(systemd::show_value(text, "State"), "");
        assert_eq!(
            systemd::exec_argv(systemd::show_value(text, "ExecStart")),
            "/usr/bin/fsd --config /etc/fs/config.toml daemon"
        );
    }

    #[test]
    fn launchd_plist_escapes_and_lists_each_argument() {
        let p = launchd::plist(
            Path::new("/Applications/A & B/fsd"),
            Path::new("/Users/me/fs/config.toml"),
            Scope::User,
            Path::new("/Users/me/Library/Logs/fsd.log"),
        );
        assert!(p.contains("<string>/Applications/A &amp; B/fsd</string>"));
        assert!(p.contains("<string>--config</string>"));
        assert!(p.contains("<string>/Users/me/fs/config.toml</string>"));
        assert!(p.contains("<string>daemon</string>\n\t</array>"));
        assert!(p.contains("<key>WorkingDirectory</key><string>/Users/me/fs</string>"));
        assert!(!p.contains("--service"));
        assert!(
            launchd::plist(
                Path::new("/usr/local/bin/fsd"),
                Path::new("/etc/fs/config.toml"),
                Scope::System,
                Path::new("/Library/Logs/fsd.log"),
            )
            .contains("<string>--service</string>")
        );
    }
}
