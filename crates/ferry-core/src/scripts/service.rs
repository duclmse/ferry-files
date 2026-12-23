//! The rules run by fsd: `ferry-rules` is fsd's extension `rules`, which fsd starts with its
//! config (`ferry-rules --config FILE run`) and asks over its extension protocol.
//!
//! - fsd run by the user (Ferry's service on macOS and Linux) runs the user's rules, the ones
//!   Settings > Scripts shows, also while the app is closed. The app changes them in the user's
//!   files as before; the extension sees `rules.json` change and finds them again.
//! - fsd run for the whole computer (as root, or as Windows' system account) runs the computer's
//!   rules instead: the scripts in the folders its config names
//!   (`[extensions.rules] scripts = [...]`), each only while nobody but an administrator may
//!   change it, kept in `folder` (else `rules` in fsd's `data_dir`). fsd lets only an
//!   administrator ask its extensions, so the app asks through `ferry-rules ask` run as one
//!   (`ask_as_admin`), which the system asks the user for.

use super::rules::{self, Ran, Runner, Status};
use crate::device::Device;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub use fs_protocol::extension::{ExtensionReply, HostMessage};

/// The extension's name to fsd, and its folder in fsd's `extensions_dir`.
pub const NAME: &str = "rules";

/// What the extension is asked: JSON (`{"do":"set-enabled",...}`), or one word for those
/// without fields (`list`, as `fs ext rules list` would ask).
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(tag = "do", rename_all = "kebab-case")]
pub enum Ask {
    /// Find the rules again: a script changed.
    Refresh,
    /// The rules and what they did (`Listed`), which the changes below answer too.
    List,
    SetEnabled {
        script: String,
        on: String,
        enabled: bool,
    },
    AllOff {
        off: bool,
    },
    /// Try a rule (a trial run, which changes nothing), so it can be turned on (`Tried`).
    Try {
        script: String,
        on: String,
    },
}

impl Ask {
    pub fn parse(text: &str) -> Result<Ask, String> {
        let t = text.trim();
        if !t.starts_with('{') {
            return serde_json::from_value(serde_json::json!({ "do": t }))
                .map_err(|_| format!("ferry-rules doesn't know \"{t}\"."));
        }
        serde_json::from_str(t)
            .map_err(|e| format!("ferry-rules can't read what it was asked: {e}"))
    }

    pub fn text(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }
}

/// The rules, as `list` answers.
#[derive(Serialize, Deserialize, Debug, Clone, Default)]
pub struct Listed {
    /// The computer's rules (fsd runs for the whole computer), not a user's.
    pub computer: bool,
    pub all_off: bool,
    pub rules: Vec<Listed1>,
    /// The latest runs, newest last.
    pub history: Vec<Ran>,
    /// Script folders left out, and why.
    pub problems: Vec<String>,
    /// The trial asked for (`try`), when it was.
    #[serde(default)]
    pub tried: Option<Tried>,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct Listed1 {
    /// The script, as an app path.
    pub script: String,
    pub name: String,
    pub about: String,
    pub on: String,
    pub enabled: bool,
    pub status: Status,
    /// Why its line can't run.
    pub problem: Option<String>,
}

/// A trial's result, as `try` answers.
#[derive(Serialize, Deserialize, Debug, Clone, Default)]
pub struct Tried {
    pub error: Option<String>,
    pub output: Vec<String>,
}

/// What the extension takes from fsd's config.
#[derive(Debug, Default, PartialEq)]
pub struct Settings {
    /// fsd's socket or pipe, when not its usual one.
    pub ipc: Option<PathBuf>,
    pub data_dir: Option<PathBuf>,
    /// The computer's script folders.
    pub scripts: Vec<PathBuf>,
    /// Where the rules are kept: the computer's (else `rules` in `data_dir`), or a user's instead
    /// of with the app's data.
    pub folder: Option<PathBuf>,
}

impl Settings {
    pub fn read(text: &str) -> Result<Settings, String> {
        let doc: toml_edit::DocumentMut = text
            .parse()
            .map_err(|e| format!("Can't read fsd's config: {e}"))?;
        let path = |i: Option<&toml_edit::Item>| i.and_then(|i| i.as_str()).map(PathBuf::from);
        let ours = doc.get("extensions").and_then(|e| e.get(NAME));
        Ok(Settings {
            ipc: path(doc.get("api").and_then(|a| a.get("ipc_path"))),
            data_dir: path(doc.get("data_dir")),
            scripts: ours
                .and_then(|o| o.get("scripts"))
                .and_then(|s| s.as_array())
                .map(|a| {
                    a.iter()
                        .filter_map(|v| v.as_str())
                        .map(PathBuf::from)
                        .collect()
                })
                .unwrap_or_default(),
            folder: path(ours.and_then(|o| o.get("folder"))),
        })
    }
}

/// Sets this program up as fsd's extension, from fsd's config at `config`: for the computer's
/// rules when it runs as an administrator, else for its user's. Call before any thread starts
/// (it sets FERRY_FSD_IPC, for `fsd::follow`). Whether it's the computer's rules.
pub fn setup(config: &Path) -> Result<bool, String> {
    let text = std::fs::read_to_string(config)
        .map_err(|e| format!("Can't read {}: {e}", config.display()))?;
    let s = Settings::read(&text)?;
    if let Some(ipc) = &s.ipc {
        // SAFETY: called before any thread starts, as said above.
        unsafe { std::env::set_var("FERRY_FSD_IPC", ipc) };
    }
    if !crate::platform::is_admin() {
        // Kept elsewhere only when the config says: a scratch fsd's, as in tests.
        if let Some(f) = s.folder {
            crate::platform::use_rules_dir(f);
        }
        rules::use_kept_places();
        return Ok(false);
    }
    let dir = s
        .folder
        .or_else(|| s.data_dir.map(|d| d.join("rules")))
        .or_else(|| config.parent().map(|p| p.join("rules")))
        .ok_or("Can't tell where to keep the computer's rules.")?;
    crate::platform::use_rules_dir(dir);
    rules::only_computers(s.scripts);
    Ok(true)
}

/// fsd's config changed: the computer's rules take its folders again (a user's have none there).
pub fn reload(config: &Path, computer: bool) -> Result<(), String> {
    if !computer {
        return Ok(());
    }
    let text = std::fs::read_to_string(config)
        .map_err(|e| format!("Can't read {}: {e}", config.display()))?;
    rules::only_computers(Settings::read(&text)?.scripts);
    Ok(())
}

/// Answers what fsd passed on (`Ask`), for the extension running the rules with `runner`.
pub fn answer(
    text: &str,
    computer: bool,
    pc: &Arc<Device>,
    runner: &Runner,
) -> Result<String, String> {
    match Ask::parse(text)? {
        Ask::Refresh => {
            runner.refresh();
            Ok("ok".into())
        }
        Ask::List => Ok(json(&list(computer)?)),
        Ask::SetEnabled {
            script,
            on,
            enabled,
        } => {
            rules::set_enabled(&script, &on, enabled)?;
            runner.refresh();
            Ok(json(&list(computer)?))
        }
        Ask::AllOff { off } => {
            rules::set_all_off(off)?;
            if off {
                rules::stop();
            }
            runner.refresh();
            Ok(json(&list(computer)?))
        }
        Ask::Try { script, on } => {
            let (found, _) = rules::list()?;
            let rule = found
                .iter()
                .find(|r| r.script.path == script && r.on == on)
                .ok_or_else(|| format!("There's no rule \"{on}\" in {script}."))?;
            let tried = match rules::try_rule(rule, pc.clone()) {
                Ok(r) => Tried {
                    error: r.error,
                    output: r.output,
                },
                Err(e) => Tried {
                    error: Some(e),
                    output: vec![],
                },
            };
            runner.refresh();
            Ok(json(&Listed {
                tried: Some(tried),
                ..list(computer)?
            }))
        }
    }
}

fn json<T: Serialize>(v: &T) -> String {
    serde_json::to_string(v).unwrap_or_default()
}

/// The rules this program runs, as `list` answers.
pub fn list(computer: bool) -> Result<Listed, String> {
    let (found, all_off) = rules::list()?;
    let mut history = rules::history();
    let keep = history.len().saturating_sub(50);
    history.drain(..keep);
    Ok(Listed {
        computer,
        all_off,
        rules: found
            .into_iter()
            .map(|r| Listed1 {
                script: r.script.path.clone(),
                name: r.script.full_name(),
                about: r.script.about.clone(),
                on: r.on.clone(),
                enabled: r.enabled,
                status: r.status,
                problem: r.trigger.err(),
            })
            .collect(),
        history,
        problems: rules::refused(),
        tried: None,
    })
}

/// Which fsd runs rules: None when none answers or it has no `rules` extension; Some(true) when
/// it runs the computer's (it serves every user), Some(false) when it runs this user's.
#[cfg(feature = "fsd")]
pub fn fsd_runs() -> Option<bool> {
    let info = crate::fsd::about().ok()??;
    info.extensions
        .iter()
        .any(|e| e == NAME)
        .then_some(info.system_service)
}

/// Asks fsd's `rules` extension as the system's administrator, which the system asks the user
/// for: through `ferry-rules ask`, beside the app. What it answered.
#[cfg(feature = "fsd")]
pub fn ask_as_admin(ask: &Ask) -> Result<String, String> {
    let helper = rules::helper().ok_or(
        "ferry-rules isn't beside the app. Build the app with scripts/ferry.sh build, or cargo build \
         in crates/ferry-ui.",
    )?;
    // In a file, so no system's quoting gets in the way of the JSON.
    let file = std::env::temp_dir().join(format!("ferry-rules-ask-{}.json", std::process::id()));
    std::fs::write(&file, ask.text())
        .map_err(|e| format!("Can't write {}: {e}", file.display()))?;
    let args = [
        "ask".to_string(),
        "--ipc".to_string(),
        crate::fsd::ipc_path().to_string_lossy().into_owned(),
        "--in".to_string(),
        file.to_string_lossy().into_owned(),
    ];
    let r = crate::platform::run_as_admin(&helper, &args);
    let _ = std::fs::remove_file(&file);
    r.map(|out| out.trim().to_string())
}

/// Asks the computer's rules (`ask_as_admin`), which answer with the rules as they are then.
#[cfg(feature = "fsd")]
pub fn ask_computer(ask: &Ask) -> Result<Listed, String> {
    let out = ask_as_admin(ask)?;
    serde_json::from_str(&out).map_err(|_| out)
}

/// `ferry-rules ask`: passes the request in `file` to fsd's extension at `ipc`, and gives its
/// answer. Call before any thread starts (it sets FERRY_FSD_IPC).
#[cfg(feature = "fsd")]
pub fn ask_fsd(ipc: Option<&Path>, file: &Path) -> Result<String, String> {
    if let Some(ipc) = ipc {
        // SAFETY: called before any thread starts, as said above.
        unsafe { std::env::set_var("FERRY_FSD_IPC", ipc) };
    }
    let text =
        std::fs::read_to_string(file).map_err(|e| format!("Can't read {}: {e}", file.display()))?;
    Ask::parse(&text)?;
    crate::fsd::extension(NAME, &text)?.ok_or_else(|| "Ferry Service isn't running.".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asks_keep_their_json_and_words() {
        let a = Ask::SetEnabled {
            script: "/C:/Scripts/tidy \"x\".lua".into(),
            on: "added \"~/Downloads\" \"*.pdf\"".into(),
            enabled: true,
        };
        assert_eq!(Ask::parse(&a.text()), Ok(a));
        assert_eq!(
            Ask::AllOff { off: true }.text(),
            r#"{"do":"all-off","off":true}"#
        );
        assert_eq!(Ask::parse(" list\n"), Ok(Ask::List));
        assert_eq!(Ask::parse("refresh"), Ok(Ask::Refresh));
        assert!(Ask::parse("set-enabled").is_err());
        assert!(Ask::parse("delete everything").is_err());
    }

    #[test]
    fn settings_come_from_fsds_config() {
        let s = Settings::read(
            "data_dir = \"/var/lib/fsd\"\n[api]\nipc_path = \"/run/fsd.sock\"\n\
             [extensions.rules]\nscripts = [\"/etc/ferry/rules\", 3]\n[extensions.other]\nscripts = [\"/no\"]\n",
        )
        .unwrap();
        assert_eq!(
            s,
            Settings {
                ipc: Some("/run/fsd.sock".into()),
                data_dir: Some("/var/lib/fsd".into()),
                scripts: vec!["/etc/ferry/rules".into()],
                folder: None,
            }
        );
        assert_eq!(Settings::read("").unwrap(), Settings::default());
        assert!(Settings::read("[api").is_err());
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_others_may_change_is_left_out() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let open = dir.path().join("open");
        std::fs::create_dir(&open).unwrap();
        std::fs::set_permissions(&open, std::fs::Permissions::from_mode(0o777)).unwrap();
        let e = crate::platform::admins_only(&open).unwrap_err();
        assert!(e.contains("others may change"), "{e}");
        let shut = dir.path().join("shut");
        std::fs::create_dir(&shut).unwrap();
        std::fs::write(shut.join("a.lua"), "").unwrap();
        std::fs::set_permissions(shut.join("a.lua"), std::fs::Permissions::from_mode(0o666))
            .unwrap();
        let e = crate::platform::admins_only(&shut).unwrap_err();
        assert!(e.contains("a.lua"), "{e}");
        std::os::unix::fs::symlink("/etc", shut.join("link")).unwrap();
        std::fs::remove_file(shut.join("a.lua")).unwrap();
        let e = crate::platform::admins_only(&shut).unwrap_err();
        assert!(e.contains("link"), "{e}");
    }
}
