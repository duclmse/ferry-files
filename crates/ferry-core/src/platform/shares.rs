//! Network shares: which are mounted, and mounting and unmounting SMB ones.

use super::*;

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
pub(super) fn nfs_of(what: &str) -> Option<String> {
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
pub(super) fn run_with_input(mut c: Command, input: &str) -> std::io::Result<std::process::Output> {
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
pub(super) fn applescript_text(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

/// Text in a PowerShell single-quoted string.
#[cfg(any(windows, test))]
pub(super) fn powershell_text(s: &str) -> String {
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
