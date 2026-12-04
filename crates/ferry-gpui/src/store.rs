//! What this app remembers between runs: the favourite folders, and the panes as they were left
//! (their folders, views and whether there were two). Kept in `gpui.json` with the app's data;
//! the Tauri app keeps its own in the web view's storage.
//!
//! Only the computer's folders are remembered: a phone or server gets a new id each time it's
//! connected, so a folder on one can't be found again by it.

use crate::pane::View;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Saved {
    /// Favourite folders on the computer, as app paths, in the order they were added.
    #[serde(default)]
    pub favs: Vec<String>,
    /// The panes, left to right.
    #[serde(default)]
    pub panes: Vec<SavedPane>,
    /// The choices made in Settings.
    #[serde(default)]
    pub prefs: crate::settings::Prefs,
    /// Syncs kept in the sidebar.
    #[serde(default)]
    pub pairs: Vec<crate::sync::Pair>,
    /// Phones connected over Wi-Fi, as (name, address), newest first.
    #[serde(default)]
    pub wifi: Vec<(String, String)>,
    /// The computer's folders shown lately, newest first, for the palette.
    #[serde(default)]
    pub recent: Vec<String>,
    /// The folder each side was last in on each phone and server: "side|kind:name" → path.
    #[serde(default)]
    pub last: std::collections::BTreeMap<String, String>,
    /// Every tab as it was left, brought back at launch (with Settings' "Bring back the panes").
    #[serde(default)]
    pub session: Option<Workspace>,
    /// Named workspaces, opened from the sidebar.
    #[serde(default)]
    pub workspaces: Vec<Workspace>,
    /// Copies and moves between the computer's folders not finished when Ferry quit, offered
    /// again at launch.
    #[serde(default)]
    pub unfinished: Vec<crate::pane::Again>,
    /// Set by `load` when the file couldn't be read: what to tell the user. Never saved.
    #[serde(skip)]
    pub warning: Option<String>,
}

/// The panes' tabs and which one each shows: the session, or a named workspace.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Workspace {
    pub name: String,
    /// Each side's tabs, left to right.
    pub sides: Vec<Vec<SavedPane>>,
    /// The tab each side shows.
    pub on: Vec<usize>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SavedPane {
    /// The folder on the computer, as an app path.
    pub path: String,
    #[serde(default)]
    pub thumbs: bool,
    #[serde(default)]
    pub columns: bool,
    /// Shown as the Editor.
    #[serde(default)]
    pub code: bool,
    #[serde(default)]
    pub preview: bool,
    /// The list shows as a tree, and what its headings go by.
    #[serde(default)]
    pub tree: bool,
    #[serde(default)]
    pub group: crate::folder::Group,
}

impl SavedPane {
    pub fn view(&self) -> View {
        if self.code {
            View::Code
        } else if self.columns {
            View::Columns
        } else if self.thumbs {
            View::Thumbs
        } else {
            View::List
        }
    }
}

pub fn file() -> PathBuf {
    dirs::data_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("ferry-files")
        .join("gpui.json")
}

/// What was remembered, or nothing (a first run). A file that can't be read is kept as
/// `gpui.json.bak` (or `.bak2`, ..., never over an older copy), so the next save can't lose it,
/// and `warning` says so.
pub fn load(at: &Path) -> Saved {
    let bytes = match std::fs::read(at) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Saved::default(),
        Err(e) => {
            return Saved {
                warning: Some(format!(
                    "Can't read {}: {e}. Your settings were not loaded; saving them again would replace that file.",
                    at.display()
                )),
                ..Default::default()
            }
        }
    };
    match serde_json::from_slice(&bytes) {
        Ok(saved) => saved,
        Err(e) => {
            let kept = (1..)
                .map(|n| match n {
                    1 => at.with_extension("json.bak"),
                    n => at.with_extension(format!("json.bak{n}")),
                })
                .find(|p| !p.exists())
                .expect("a free name");
            let words = match std::fs::rename(at, &kept) {
                Ok(()) => format!("kept as {}", kept.display()),
                Err(e) => format!("couldn't be kept aside ({e}), so it will be replaced"),
            };
            Saved {
                warning: Some(format!(
                    "Your settings file couldn't be read ({e}), so Ferry started with the defaults. The old file was {words}."
                )),
                ..Default::default()
            }
        }
    }
}

/// Remembers `saved`: written beside the file first, then put in its place.
pub fn save(at: &Path, saved: &Saved) -> Result<(), String> {
    if let Some(dir) = at.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("Can't make {}: {e}", dir.display()))?;
    }
    let text = serde_json::to_vec_pretty(saved).map_err(|e| e.to_string())?;
    let new = at.with_extension("json.part");
    std::fs::write(&new, text).map_err(|e| format!("Can't write {}: {e}", new.display()))?;
    std::fs::rename(&new, at).map_err(|e| format!("Can't write {}: {e}", at.display()))
}

static PENDING: Mutex<Option<Saved>> = Mutex::new(None);
static WRITING: Mutex<()> = Mutex::new(());
static SCHEDULED: AtomicBool = AtomicBool::new(false);

/// Writes the newest state asked for, if any. One write at a time, so the last state is the last
/// written.
pub fn flush() {
    let _writing = WRITING.lock().unwrap_or_else(|e| e.into_inner());
    let saved = PENDING.lock().unwrap_or_else(|e| e.into_inner()).take();
    if let Some(saved) = saved {
        if let Err(e) = save(&file(), &saved) {
            eprintln!("{e}");
        }
    }
}

/// Asks for `saved` to be remembered soon: a burst of changes (a drag, typing in Settings) makes
/// one write, on the background executor. `flush` writes at once, for quitting.
pub fn save_soon(saved: Saved, cx: &gpui::App) {
    *PENDING.lock().unwrap_or_else(|e| e.into_inner()) = Some(saved);
    if SCHEDULED.swap(true, Ordering::SeqCst) {
        return;
    }
    cx.spawn(async move |cx| {
        cx.background_executor()
            .timer(std::time::Duration::from_millis(500))
            .await;
        SCHEDULED.store(false, Ordering::SeqCst);
        cx.background_executor().spawn(async { flush() }).await;
    })
    .detach();
}

/// Remembers `saved` now, with whatever was waiting.
pub fn save_now(saved: Saved) {
    *PENDING.lock().unwrap_or_else(|e| e.into_inner()) = Some(saved);
    flush();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_was_left_comes_back() {
        let dir = std::env::temp_dir().join(format!("ferry-gpui-store-{}", std::process::id()));
        let at = dir.join("gpui.json");
        assert_eq!(load(&at), Saved::default());
        let saved = Saved {
            favs: vec!["/C:/Users/me/Photos".into()],
            panes: vec![SavedPane {
                path: "/C:/Users/me".into(),
                thumbs: true,
                columns: false,
                code: false,
                preview: false,
                tree: true,
                group: crate::folder::Group::Date,
            }],
            prefs: Default::default(),
            pairs: vec![],
            wifi: vec![],
            recent: vec![],
            last: [("0|adb:Pixel 7".to_string(), "/sdcard/DCIM".to_string())].into(),
            session: None,
            workspaces: vec![],
            unfinished: vec![crate::pane::Again {
                src: "mac".into(),
                paths: vec!["/C:/Users/me/Photos/a.jpg".into()],
                to: ("mac".into(), "/D:/Backup".into()),
                moving: false,
                replace: true,
            }],
            warning: None,
        };
        save(&at, &saved).unwrap();
        assert_eq!(load(&at), saved);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_file_that_cant_be_read_is_kept_not_replaced() {
        let dir = std::env::temp_dir().join(format!("ferry-gpui-bad-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let at = dir.join("gpui.json");
        std::fs::write(&at, b"{").unwrap();
        let got = load(&at);
        assert_eq!(got.favs, Saved::default().favs);
        assert!(got.warning.unwrap().contains("gpui.json.bak"));
        assert!(!at.exists());
        assert_eq!(std::fs::read(dir.join("gpui.json.bak")).unwrap(), b"{");
        // A second bad file doesn't take the first one's place.
        std::fs::write(&at, b"[").unwrap();
        assert!(load(&at).warning.is_some());
        assert_eq!(std::fs::read(dir.join("gpui.json.bak")).unwrap(), b"{");
        assert_eq!(std::fs::read(dir.join("gpui.json.bak2")).unwrap(), b"[");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
