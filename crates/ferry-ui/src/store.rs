//! What this app remembers between runs: the favourite folders, and the panes as they were left
//! (their folders, views and whether there were two). Kept in `ferry.settings.json` with the app's data;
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
    /// Phones and iPhones connected over USB before, newest first: listed in the sidebar while
    /// they aren't plugged in.
    #[serde(default)]
    pub known: Vec<KnownDevice>,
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

/// A device connected before, known again by `key`: its USB serial number (an adb serial, an
/// iPhone's UDID), which stays the same however it's connected.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct KnownDevice {
    pub key: String,
    pub name: String,
    /// How it was last connected: "adb", "mtp" or "iphone".
    pub transport: String,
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
    /// In columns, the folder the first column lists (the folder shown, or one it's in).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub col_root: Option<String>,
    /// The list's columns' widths as dragged in the tab, by key.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub list_w: std::collections::BTreeMap<String, f32>,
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
    /// A Search tab: the search, run again when it's put back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub search: Option<String>,
    /// A database file on the computer shown in the tab, opened again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub db_file: Option<String>,
    /// A kept connection shown in the tab, connected again when the tab is first shown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub db: Option<crate::db::connect::Saved>,
}

impl SavedPane {
    /// What the tab opens again once its folder is listed.
    pub fn reopen(&self) -> Option<crate::pane::Reopen> {
        use crate::pane::Reopen;
        if let Some(q) = &self.search {
            Some(Reopen::Search(q.clone()))
        } else if let Some(f) = &self.db_file {
            Some(Reopen::DbFile(f.clone()))
        } else {
            self.db.clone().map(Reopen::DbConn)
        }
    }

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

/// The settings file, `ferry.settings.json` in the app's data. It was `gpui.json` before: one
/// still there takes the new name, once.
pub fn file() -> PathBuf {
    let dir = dirs::data_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("ferry-files");
    let at = dir.join("ferry.settings.json");
    let old = dir.join("gpui.json");
    if !at.exists() && old.is_file() {
        if let Err(e) = std::fs::rename(&old, &at) {
            eprintln!("Couldn't rename {} to {}: {e}", old.display(), at.display());
            return old;
        }
    }
    at
}

impl Saved {
    /// The computer's files were "mac" before they were "pc", on every system: what was saved
    /// then names them the new way.
    fn computer_was_mac(&mut self) {
        let pc = |s: &mut String| {
            if s == "mac" {
                *s = "pc".into();
            }
        };
        for p in &mut self.pairs {
            pc(&mut p.from);
            pc(&mut p.to);
        }
        for a in &mut self.unfinished {
            pc(&mut a.src);
            pc(&mut a.to.0);
        }
        let p = &mut self.prefs;
        p.side_order.iter_mut().for_each(pc);
        for set in [&mut p.side_hidden, &mut p.side_folded] {
            if set.remove("mac") {
                set.insert("pc".into());
            }
        }
        self.last = std::mem::take(&mut self.last)
            .into_iter()
            .map(|(k, v)| match k.strip_suffix("|mac") {
                Some(side) => (format!("{side}|pc"), v),
                None => (k, v),
            })
            .collect();
    }
}

/// What was remembered, or nothing (a first run). A file that can't be read is kept as
/// `ferry.settings.json.bak` (or `.bak2`, ..., never over an older copy), so the next save
/// can't lose it, and `warning` says so.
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
    match serde_json::from_slice::<Saved>(&bytes) {
        Ok(mut saved) => {
            saved.computer_was_mac();
            saved
        }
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
        let dir = std::env::temp_dir().join(format!("ferry-ui-store-{}", std::process::id()));
        let at = dir.join("ferry.settings.json");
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
                ..Default::default()
            }],
            prefs: Default::default(),
            pairs: vec![],
            wifi: vec![],
            known: vec![KnownDevice {
                key: "R5CT1234".into(),
                name: "Galaxy S21".into(),
                transport: "adb".into(),
            }],
            recent: vec![],
            last: [("0|adb:Pixel 7".to_string(), "/sdcard/DCIM".to_string())].into(),
            session: None,
            workspaces: vec![],
            unfinished: vec![crate::pane::Again {
                src: "pc".into(),
                paths: vec!["/C:/Users/me/Photos/a.jpg".into()],
                to: ("pc".into(), "/D:/Backup".into()),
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
    fn what_named_the_computer_mac_names_it_pc() {
        let dir = std::env::temp_dir().join(format!("ferry-ui-mac-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let at = dir.join("ferry.settings.json");
        let json = r#"{
            "pairs": [{"from": "mac", "from_dir": "/a", "to": "adb:Pixel 7", "to_dir": "/b", "mode": "copy"}],
            "unfinished": [{"src": "mac", "paths": ["/a/x"], "to": ["mac", "/b"], "moving": false, "replace": false}],
            "prefs": {"side_order": ["favs", "mac"], "side_hidden": ["mac"], "side_folded": []},
            "last": {"0|mac": "/a", "1|adb:Pixel 7": "/sdcard"}
        }"#;
        std::fs::write(&at, json).unwrap();
        let got = load(&at);
        assert_eq!(
            (got.pairs[0].from.as_str(), got.pairs[0].to.as_str()),
            ("pc", "adb:Pixel 7")
        );
        assert_eq!(got.unfinished[0].src, "pc");
        assert_eq!(got.unfinished[0].to.0, "pc");
        assert_eq!(got.prefs.side_order, ["favs", "pc"]);
        assert!(got.prefs.side_hidden.contains("pc") && !got.prefs.side_hidden.contains("mac"));
        assert_eq!(got.last.get("0|pc").map(String::as_str), Some("/a"));
        assert!(got.last.contains_key("1|adb:Pixel 7"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_file_that_cant_be_read_is_kept_not_replaced() {
        let dir = std::env::temp_dir().join(format!("ferry-ui-bad-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let at = dir.join("ferry.settings.json");
        std::fs::write(&at, b"{").unwrap();
        let got = load(&at);
        assert_eq!(got.favs, Saved::default().favs);
        assert!(got.warning.unwrap().contains("ferry.settings.json.bak"));
        assert!(!at.exists());
        assert_eq!(
            std::fs::read(dir.join("ferry.settings.json.bak")).unwrap(),
            b"{"
        );
        // A second bad file doesn't take the first one's place.
        std::fs::write(&at, b"[").unwrap();
        assert!(load(&at).warning.is_some());
        assert_eq!(
            std::fs::read(dir.join("ferry.settings.json.bak")).unwrap(),
            b"{"
        );
        assert_eq!(
            std::fs::read(dir.join("ferry.settings.json.bak2")).unwrap(),
            b"["
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_columns_first_folder_is_kept() {
        let p = SavedPane {
            path: "/Users/me/a/b".into(),
            columns: true,
            col_root: Some("/Users/me".into()),
            ..Default::default()
        };
        let back: SavedPane = serde_json::from_str(&serde_json::to_string(&p).unwrap()).unwrap();
        assert_eq!(back.col_root.as_deref(), Some("/Users/me"));
        // Saved before it was kept: none, so the columns start at the folder shown.
        let old: SavedPane = serde_json::from_str(r#"{"path":"/x","columns":true}"#).unwrap();
        assert_eq!(old.col_root, None);
    }

    #[test]
    fn a_search_or_database_tab_is_kept_and_opened_again() {
        use crate::pane::Reopen;
        let plain: SavedPane = serde_json::from_str(r#"{"path":"/Users/me"}"#).unwrap();
        assert!(plain.reopen().is_none());
        let search = SavedPane {
            path: "/Users/me".into(),
            search: Some("ext:pdf".into()),
            ..Default::default()
        };
        let back: SavedPane =
            serde_json::from_str(&serde_json::to_string(&search).unwrap()).unwrap();
        assert_eq!(back, search);
        assert!(matches!(back.reopen(), Some(Reopen::Search(q)) if q == "ext:pdf"));
        let file = SavedPane {
            db_file: Some("/Users/me/a.sqlite".into()),
            ..Default::default()
        };
        assert!(matches!(file.reopen(), Some(Reopen::DbFile(f)) if f == "/Users/me/a.sqlite"));
        let conn = crate::db::connect::Saved {
            name: "Prod".into(),
            driver: "postgres".into(),
            fields: vec![("host".into(), "db.local".into())],
            ssh: String::new(),
            secret: "db:postgres:host=db.local".into(),
            allow: false,
            sql_dir: String::new(),
        };
        let db = SavedPane {
            db: Some(conn.clone()),
            ..Default::default()
        };
        let back: SavedPane = serde_json::from_str(&serde_json::to_string(&db).unwrap()).unwrap();
        assert!(matches!(back.reopen(), Some(Reopen::DbConn(c)) if c == conn));
        // Nothing extra is written for a folder's tab.
        assert!(!serde_json::to_string(&plain).unwrap().contains("search"));
    }
}
