//! What this app remembers between runs: the favourite folders, and the panes as they were left
//! (their folders, views and whether there were two). Kept in `gpui.json` with the app's data;
//! the Tauri app keeps its own in the web view's storage.
//!
//! Only the computer's folders are remembered: a phone or server gets a new id each time it's
//! connected, so a folder on one can't be found again by it.

use crate::pane::View;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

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
        if self.columns {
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

/// What was remembered, or nothing (a first run, or a file that can't be read: it's not worth
/// stopping the app for).
pub fn load(at: &Path) -> Saved {
    std::fs::read(at)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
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
        };
        save(&at, &saved).unwrap();
        assert_eq!(load(&at), saved);
        std::fs::write(&at, b"{").unwrap();
        assert_eq!(load(&at), Saved::default());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
