//! What this app remembers between runs: the favourite folders, and the panes as they were left
//! (their folders, views and whether there were two). Kept in `ferry.settings.json` with the app's
//! data.
//!
//! A phone or server gets a new id each time it's connected, so a folder on one is kept by the
//! device's lasting key (`Device::key`), as favourites and sync pairs are, or not at all.

use crate::pane::View;
use ferry_core::panes::{Node, Side};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Saved {
    /// Favourite folders in the order kept: the computer's as app paths, a phone's or server's as
    /// "key|path" (`sidebar::fav_of`).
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
    /// Searches of the computer kept in the sidebar, run again when opened.
    #[serde(default)]
    pub searches: Vec<SavedSearch>,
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

/// A search of the computer with fsd, kept in the sidebar: its name there and its query.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SavedSearch {
    pub name: String,
    pub query: String,
}

/// The panes' tabs and which one each shows: the session, or a named workspace.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Workspace {
    pub name: String,
    /// As before a tab held several panes, for those Ferrys: each side's tabs, left to right.
    /// Now one side, with each tab's file browser used last.
    pub sides: Vec<Vec<SavedPane>>,
    /// The tab each side shows.
    pub on: Vec<usize>,
    /// The tabs, with all their panes.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tabs: Vec<SavedTab>,
}

/// A tab's panes, and the one with the keyboard.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedTab {
    pub layout: Node<SavedPane>,
    pub on: usize,
}

impl Workspace {
    /// Its tabs, and the one shown. Of a workspace kept when there were two sides, the first
    /// side's tabs, its shown one sharing its room with the second's, then the second's others.
    pub fn tabs(&self) -> (Vec<SavedTab>, usize) {
        if !self.tabs.is_empty() {
            let on = self.on.first().copied().unwrap_or(0);
            return (self.tabs.clone(), on.min(self.tabs.len() - 1));
        }
        let shown = |side: usize| {
            let last = self.sides.get(side).map_or(0, Vec::len).saturating_sub(1);
            self.on.get(side).copied().unwrap_or(0).min(last)
        };
        let one = |p: &SavedPane| SavedTab {
            layout: Node::Leaf(p.clone()),
            on: 0,
        };
        let mut sides = self.sides.iter().enumerate();
        let mut sides = sides.by_ref().filter(|(_, s)| !s.is_empty()).take(2);
        let Some((a, first)) = sides.next() else {
            return (vec![], 0);
        };
        let mut tabs: Vec<SavedTab> = first.iter().map(one).collect();
        if let Some((b, second)) = sides.next() {
            let other = second[shown(b)].clone();
            let tab = &mut tabs[shown(a)];
            tab.layout = tab.layout.clone().insert(0, Side::Right, Node::Leaf(other));
            let rest = second.iter().enumerate().filter(|(i, _)| *i != shown(b));
            tabs.extend(rest.map(|(_, p)| one(p)));
        }
        (tabs, shown(a))
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SavedPane {
    /// The folder on the computer, as an app path.
    pub path: String,
    /// A terminal, whose shell starts in `path`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub term: bool,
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
    /// As `search`, for one from the path bar: in the tab's folder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub search_here: Option<String>,
    /// A database file on the computer shown in the tab, opened again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub db_file: Option<String>,
    /// A kept connection shown in the tab, connected again when the tab is first shown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub db: Option<crate::db::connect::Saved>,
    /// One file of the computer's, or two compared, shown without the folder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub one: Option<crate::pane::Opening>,
}

impl SavedPane {
    /// What the tab opens again once its folder is listed.
    pub fn reopen(&self) -> Option<crate::pane::Reopen> {
        use crate::pane::Reopen;
        if let Some(o) = &self.one {
            Some(Reopen::One(o.clone()))
        } else if let Some(q) = &self.search {
            Some(Reopen::Search(q.clone()))
        } else if let Some(q) = &self.search_here {
            Some(Reopen::SearchHere(q.clone()))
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

/// The settings file, `ferry.settings.json` in the app's data.
pub fn file() -> PathBuf {
    // A test's window has a file of its own, never the user's.
    if cfg!(test) {
        return std::env::temp_dir()
            .join(format!("ferry-ui-test-{}", std::process::id()))
            .join("ferry.settings.json");
    }
    dirs::data_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("ferry-files")
        .join("ferry.settings.json")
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
            };
        }
    };
    match serde_json::from_slice::<Saved>(&bytes) {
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
    if let Some(saved) = saved
        && let Err(e) = save(&file(), &saved)
    {
        eprintln!("{e}");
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
    use ferry_core::transfer::Choice;

    #[test]
    fn two_sides_kept_before_come_back_as_a_tab_with_two_panes() {
        let p = |s: &str| SavedPane {
            path: s.into(),
            ..Default::default()
        };
        let old = r#"{"name":"w","sides":[[{"path":"/a"},{"path":"/b"}],[{"path":"/x"},{"path":"/y"}]],"on":[1,0]}"#;
        let w: Workspace = serde_json::from_str(old).unwrap();
        let (tabs, on) = w.tabs();
        let paths: Vec<Vec<&str>> = tabs
            .iter()
            .map(|t| t.layout.leaves().iter().map(|p| p.path.as_str()).collect())
            .collect();
        assert_eq!(paths, [vec!["/a"], vec!["/b", "/x"], vec!["/y"]]);
        assert_eq!(on, 1);
        // A number past the end, no tabs, and an empty side.
        let w = |sides: Vec<Vec<SavedPane>>| Workspace {
            sides,
            on: vec![9, 9],
            ..Default::default()
        };
        assert_eq!(w(vec![vec![p("/a"), p("/b")]]).tabs().1, 1);
        assert_eq!(w(vec![]).tabs(), (vec![], 0));
        assert_eq!(w(vec![vec![], vec![p("/a")]]).tabs().0.len(), 1);
        // Tabs with panes win over them, and are read back as they were.
        let term = SavedPane {
            term: true,
            ..p("/t")
        };
        let mut new = w(vec![vec![p("/a")]]);
        new.tabs = vec![SavedTab {
            layout: Node::Leaf(p("/a")).insert(0, Side::Down, Node::Leaf(term)),
            on: 1,
        }];
        let json = serde_json::to_string(&new).unwrap();
        assert_eq!(serde_json::from_str::<Workspace>(&json).unwrap(), new);
        assert_eq!(new.tabs(), (new.tabs.clone(), 0));
    }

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
            searches: vec![crate::store::SavedSearch {
                name: "Big videos".into(),
                query: "ext:mp4;mov size:>1gb".into(),
            }],
            unfinished: vec![crate::pane::Again {
                src: "pc".into(),
                paths: vec!["/C:/Users/me/Photos/a.jpg".into()],
                to: ("pc".into(), "/D:/Backup".into()),
                moving: false,
                replace: true,
                choices: [
                    ("/C:/Users/me/Photos/a.jpg".into(), Choice::KeepBoth),
                    ("/b".into(), Choice::Named("b copy".into())),
                ]
                .into(),
            }],
            warning: None,
        };
        save(&at, &saved).unwrap();
        assert_eq!(load(&at), saved);
        // As it was before the choices were kept.
        let mut old = serde_json::to_value(&saved).unwrap();
        let again = old["unfinished"][0].as_object_mut().unwrap();
        assert!(again.remove("choices").is_some());
        std::fs::write(&at, old.to_string()).unwrap();
        let got = load(&at);
        assert_eq!(got.warning, None);
        assert!(got.unfinished[0].choices.is_empty());
        assert_eq!(got.unfinished[0].paths, saved.unfinished[0].paths);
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
        let here = SavedPane {
            search_here: Some("*.pdf".into()),
            ..Default::default()
        };
        assert!(matches!(here.reopen(), Some(Reopen::SearchHere(q)) if q == "*.pdf"));
        let file = SavedPane {
            db_file: Some("/Users/me/a.sqlite".into()),
            ..Default::default()
        };
        assert!(matches!(file.reopen(), Some(Reopen::DbFile(f)) if f == "/Users/me/a.sqlite"));
        let conn = crate::db::connect::Saved {
            name: "Prod".into(),
            driver: "ferry-db-postgres".into(),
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
