//! The window: the sidebar (the computer's places and disks, phones found and connected), one or
//! two panes, and the transfers running between them. Devices are looked for again when USB,
//! adb's list or the mounted disks change, and every minute in case (`devices::connect::look`).

use crate::batch::{BatchEvent, BatchView};
use crate::dupes::{DupesEvent, DupesView};
use crate::find_in::{FindInEvent, FindInView};
use crate::icons::Icon;
use crate::import::{ImportEvent, ImportView};
use crate::palette::{Choice, Cmd, PaletteEvent, PaletteView};
use crate::pane::{Named, Pane, PaneEvent};
use crate::places::{self, Place};
use crate::scripts::{ScriptsEvent, ScriptsView};
use crate::servers::{FormEvent, ServerForm};
use crate::settings::{Layout, Look, Prefs, ServerRow, SettingsEvent, SettingsView, prefs};
use crate::store::{Saved, SavedPane, Workspace};
use crate::sync::{Pair, SyncBar, SyncEvent, SyncSide};
use crate::theme::{Theme, theme};
use crate::widgets::{icon, icon_button, word_button};
use crate::wifi::{WifiEvent, WifiView};
use ferry_core::device::{basename, dirname};
use ferry_core::devices::connect::{self, Devices, Info};
use ferry_core::files::pasted::{Held, Pasted, Taken, taken};
use ferry_core::servers::conns::{self, Conn, Connected};
use ferry_core::servers::secrets;
use ferry_core::servers::smb::{self, SmbMount};
use ferry_core::state::AppState;
use ferry_core::transfer::{self, Opts, Progress, TransferReport};
use ferry_core::undo::{self, Undo};
use gpui::Focusable as _;
use gpui::{
    App, ClipboardEntry, Context, Entity, SharedString, Subscription, Window, actions, div,
    prelude::*, px,
};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

mod activity;
#[cfg(feature = "fsd")]
mod code_index;
mod commands;
mod compare;
mod debounce;
mod developer;
mod devices;
mod events;
mod history;
mod nearby;
mod notes;
mod panels;
mod replace;
mod servers;
mod sidebar;
mod tabs;
pub(crate) mod title;
mod web_downloads;
#[cfg(test)]
mod window_tests;

/// The narrowest a tab is (a pane's or the Editor's), so a short name is still easy to hit,
/// and the widest, past which a long name is cut short.
pub const TAB_MIN: f32 = 100.;
pub const TAB_MAX: f32 = 200.;
/// How wide the Rail layout's list of tabs is, until it's dragged.
const RAIL: f32 = 180.;
mod transfers;
pub(crate) use transfers::left_words;
mod workspaces;

/// Shows sync pair `.0`'s preview (from the palette).
#[derive(Clone, PartialEq, gpui::Action)]
#[action(namespace = ferry, no_json)]
pub struct RunPair(pub usize);

/// Find in folder, over the project the folder `.0` of the computer is in: a folder's menu.
#[derive(Clone, PartialEq, gpui::Action)]
#[action(namespace = ferry, no_json)]
pub struct FindInDir(pub String);

/// Has Ferry Service index the code in the folder `.0` of the computer: a folder's menu.
#[cfg(feature = "fsd")]
#[derive(Clone, PartialEq, gpui::Action)]
#[action(namespace = ferry, no_json)]
pub struct IndexCode(pub String);

/// Stops that, for the code folder `.0`.
#[cfg(feature = "fsd")]
#[derive(Clone, PartialEq, gpui::Action)]
#[action(namespace = ferry, no_json)]
pub struct StopIndexingCode(pub String);

actions!(
    ferry,
    [
        NewTab,
        CloseTab,
        ReopenTab,
        ReopenDoc,
        NextTab,
        PrevTab,
        OtherPane,
        Split,
        ToggleSidebar,
        UndoLast,
        RedoLast,
        FindDupes,
        FindInFolder,
        FindSimilarPictures,
        ShowSpace,
        ShowChanges,
        ImportPhotos,
        CompareMarks,
        SyncOther,
        RunScript,
        OpenPalette,
        QuickOpen,
        OpenSettings,
        ShowShortcuts,
        OpenBackups,
        OpenHistory,
        OpenWifi,
        OpenNearby,
        LookAgain,
        SaveWorkspace,
        OpenDatabases,
        OpenDeveloper
    ]
);

/// Connects to kept database connection `.0` (from the palette).
#[derive(Clone, PartialEq, gpui::Action)]
#[action(namespace = ferry, no_json)]
pub struct ConnectDb(pub usize);

/// Opens named workspace `.0` (from the palette).
#[derive(Clone, PartialEq, gpui::Action)]
#[action(namespace = ferry, no_json)]
pub struct OpenWorkspace(pub usize);

const CONTEXT: &str = "Ferry";

/// The sidebar's right edge, being dragged.
struct SidebarEdge;

pub fn bind_keys(cx: &mut gpui::App) {
    let c = Some(CONTEXT);
    cx.bind_keys([
        crate::keys::key("secondary-t", NewTab, c, cx),
        crate::keys::key("secondary-w", CloseTab, c, cx),
        crate::keys::key("secondary-shift-t", ReopenTab, c, cx),
        crate::keys::key("alt-secondary-shift-t", ReopenDoc, c, cx),
        // A Mac reports Shift with a key that isn't a letter as the character it types (⇧⌘]
        // comes as ⌘}), so those keys are bound as that character too (`keys::mac_twin`).
        crate::keys::key("secondary-shift-]", NextTab, c, cx),
        crate::keys::key("secondary-}", NextTab, c, cx),
        crate::keys::key("ctrl-tab", NextTab, c, cx),
        crate::keys::key("secondary-shift-[", PrevTab, c, cx),
        crate::keys::key("secondary-{", PrevTab, c, cx),
        crate::keys::key("ctrl-shift-tab", PrevTab, c, cx),
        crate::keys::key("tab", OtherPane, c, cx),
        crate::keys::key("secondary-\\", Split, c, cx),
        crate::keys::key("secondary-1", ToggleSidebar, c, cx),
        crate::keys::key("secondary-2", OpenDeveloper, c, cx),
        crate::keys::key("secondary-z", UndoLast, c, cx),
        crate::keys::key("secondary-shift-z", RedoLast, c, cx),
        crate::keys::key("secondary-shift-p", OpenPalette, c, cx),
        crate::keys::key("secondary-o", QuickOpen, c, cx),
        crate::keys::key("secondary-,", OpenSettings, c, cx),
    ]);
    // ? types itself wherever there's typing: a field, the code editor, the terminal, the path
    // and a book's page being written.
    cx.bind_keys([crate::keys::key(
        "?",
        ShowShortcuts,
        Some(crate::keys::NOT_TYPING),
        cx,
    )]);
}

/// What an activity bar button does.
type ToolClick = Box<dyn Fn(&mut Ferry, &mut Window, &mut Context<Ferry>)>;

/// The computer's folders kept for the palette.
const RECENT_MAX: usize = 20;

/// How often devices are looked for where changes to them can't be followed (`keep_looking`).
const LOOK_EVERY: Duration = Duration::from_secs(5);

/// How often devices are looked for where changes are followed, in case one went unnoticed.
const SAFETY_NET: Duration = Duration::from_secs(60);

/// How long things stay quiet after a change before devices are looked for.
const SETTLE: Duration = Duration::from_millis(500);

/// The second look after a change.
const FOLLOW_UP: Duration = Duration::from_secs(3);

/// The wait before looking again, where changes can't be followed: longer while the window isn't
/// the one in use.
fn look_every(window_active: bool) -> Duration {
    if window_active {
        LOOK_EVERY
    } else {
        LOOK_EVERY * 6
    }
}

struct Job {
    id: u32,
    doing: String,
    /// The folder `doing` names, to go to from there.
    to: Option<Named>,
    /// What it says until its first progress.
    waits: &'static str,
    progress: Arc<Mutex<Option<Progress>>>,
    stop: Arc<AtomicBool>,
    /// What it copies or moves, to keep if Ferry quits before it's done (not an import).
    again: Option<crate::pane::Again>,
    /// The bytes done at each moment shown lately, for its speed.
    rate: std::cell::RefCell<transfers::Rate>,
}

/// How a server connection is doing, while it isn't connected.
enum Server {
    Connecting,
    Failed(String),
}

impl Ferry {
    /// A script's shortcut (Settings > Scripts) runs it on what's picked in the active pane,
    /// shown in Run script. Not while Settings is open: its Keyboard and Scripts tabs take keys.
    fn script_keys(cx: &mut Context<Self>) -> Subscription {
        let me = cx.entity().downgrade();
        cx.intercept_keystrokes(move |ev, window, cx| {
            let keys = &crate::settings::prefs_ref(cx).script_keys;
            if keys.is_empty() || crate::keys::only_modifiers(&ev.keystroke) {
                return;
            }
            let key = crate::keys::as_binding(&ev.keystroke);
            let Some(path) = keys
                .iter()
                .find(|(_, k)| **k == key)
                .map(|(p, _)| p.clone())
            else {
                return;
            };
            let _ = me.update(cx, |this, cx| {
                if window.window_handle() != this.window || this.settings.is_some() {
                    return;
                }
                cx.stop_propagation();
                this.open_scripts_running(Some((path, false)), cx);
            });
        })
    }
}

/// A panel shown in place of the panes: Backups, Settings and the rest.
struct Panel {
    view: gpui::AnyView,
    /// Which of the activity bar's buttons it is, if one: shown pressed.
    tool: &'static str,
    _sub: Subscription,
}

impl Panel {
    fn view(&self) -> gpui::AnyView {
        self.view.clone()
    }
}

/// What the files' menus say about the app's state: what Paste pastes, and whether a second
/// pane is shown. The app keeps it up to date.
#[derive(Default)]
pub struct MenuFacts {
    /// The app's own copied or cut files: the first one's name, how many, and whether a cut.
    pub clip: Option<(String, usize, bool)>,
    /// What the system clipboard held after the app's last Copy, told apart from what was copied
    /// since.
    pub wrote: Held,
    pub split: bool,
}

impl gpui::Global for MenuFacts {}

#[cfg(test)]
use arboard as _;

#[cfg(test)]
thread_local! {
    /// The files on the system clipboard as a test sees it, as app paths: tests run on several
    /// threads, on which macOS's clipboard crashes, and mustn't change the user's.
    static TEST_FILES: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(vec![]) };
}

#[cfg(test)]
pub(crate) fn system_files() -> Vec<String> {
    TEST_FILES.with_borrow(Clone::clone)
}

#[cfg(test)]
fn system_set(paths: &[String], _names: String) -> Result<(), String> {
    TEST_FILES.set(paths.to_vec());
    Ok(())
}

/// The files on the system clipboard (copied in Finder or File Explorer), as app paths. Only for
/// the UI's thread: macOS's clipboard can't be read on two at once.
#[cfg(not(test))]
pub(crate) fn system_files() -> Vec<String> {
    arboard::Clipboard::new()
        .and_then(|mut c| c.get().file_list())
        .map(|v| {
            v.iter()
                .map(|p| ferry_core::platform::app_path(p))
                .collect()
        })
        .unwrap_or_default()
}

/// The picture or text on the system clipboard, when it has no files.
pub(crate) fn system_item(cx: &App) -> Option<ClipboardEntry> {
    let entries = cx.read_from_clipboard()?.entries;
    let usable = |e: &ClipboardEntry| !matches!(e, ClipboardEntry::ExternalPaths(_));
    entries.into_iter().find(usable)
}

/// What the system clipboard holds.
pub(crate) fn system_held(cx: &App) -> Held {
    let files = system_files();
    if !files.is_empty() {
        return Held {
            files,
            ..Held::default()
        };
    }
    match system_item(cx) {
        Some(ClipboardEntry::Image(i)) => Held {
            picture: Some(i.id),
            ..Held::default()
        },
        Some(ClipboardEntry::String(s)) => Held {
            text: Some(s.text),
            ..Held::default()
        },
        _ => Held::default(),
    }
}

/// Puts files on the system clipboard, for Finder to paste: `paths` (app paths on the computer),
/// or when there are none (they're on a phone), `names`, so what Finder copied before isn't
/// pasted in their place.
#[cfg(not(test))]
fn system_set(paths: &[String], names: String) -> Result<(), String> {
    let mut c =
        arboard::Clipboard::new().map_err(|e| format!("Couldn't use the clipboard: {e}"))?;
    let r = if paths.is_empty() {
        c.set_text(names)
    } else {
        let native: Vec<_> = paths
            .iter()
            .map(|p| ferry_core::platform::native(p))
            .collect();
        c.set().file_list(&native)
    };
    r.map_err(|e| format!("Couldn't copy: {e}"))
}

/// A tab being dragged: its side and place, and its name, shown under the pointer.
#[derive(Clone)]
struct DraggedTab {
    side: usize,
    i: usize,
    name: SharedString,
}

impl Render for DraggedTab {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        div()
            .px_3()
            .py_1()
            .rounded(crate::theme::size::r8())
            .bg(t.overlay)
            .shadow(t.floating())
            .border_1()
            .border_color(t.accent)
            .text_color(t.text)
            .child(self.name.clone())
    }
}

/// The tab shown once tab `closed` is gone, of `left` tabs: the same one unless it was the one
/// closed, then its neighbour.
/// Where a tab closed from place `at` of side `side` opens again, with `sides` sides now:
/// that place of that side (or its end, when it has fewer tabs now), or a second side again
/// when closing it closed that side. With two sides already, the last one.
fn reopen_place(side: usize, at: usize, sides: &[usize]) -> (usize, usize) {
    match sides.get(side) {
        Some(&n) => (side, at.min(n)),
        None if sides.len() < 2 => (sides.len(), 0),
        None => (sides.len() - 1, sides[sides.len() - 1]),
    }
}

fn shown_after_close(shown: usize, closed: usize, left: usize) -> usize {
    match closed.cmp(&shown) {
        std::cmp::Ordering::Less => shown - 1,
        std::cmp::Ordering::Equal => shown.min(left - 1),
        std::cmp::Ordering::Greater => shown,
    }
}

/// A tab moved along its strip from `i` to before place `to` (counted before it left): its new
/// place, and where the tab shown (`shown`) is then, as it stays shown.
fn reorder(i: usize, to: usize, shown: usize, n: usize) -> (usize, usize) {
    let to = if to > i { to - 1 } else { to }.min(n.saturating_sub(1));
    let now = if shown == i {
        to
    } else if i < shown && to >= shown {
        shown - 1
    } else if i > shown && to <= shown {
        shown + 1
    } else {
        shown
    };
    (to, now)
}

/// Whether a tab dragged from place `i` of side `from` and dropped on tab `at` of side `side`
/// lands after it: moving along to the right takes the dropped-on tab's place.
fn drop_after(from: usize, i: usize, side: usize, at: usize) -> bool {
    from == side && i < at
}

/// What `move_between` did.
#[derive(Debug, PartialEq)]
enum Moved {
    /// Along its strip: the same tab stays shown.
    Along,
    /// To another side (made when `into` is past the last), now at `tab` of `side`; a side left
    /// empty is gone, so `side` counts without it.
    Across { side: usize, tab: usize },
}

/// Moves tab `i` of side `side` to before place `to` of side `into`, keeping each side's shown
/// tab (`on`) shown. `into` equal to the number of sides makes a new one, and a side whose last
/// tab leaves is removed; a lone tab can't make a new side (it would only swap places).
/// None when nothing changes.
fn move_between<T>(
    tabs: &mut Vec<Vec<T>>,
    on: &mut Vec<usize>,
    (side, i): (usize, usize),
    (into, to): (usize, usize),
) -> Option<Moved> {
    let n = tabs.get(side)?.len();
    if i >= n || into > tabs.len() {
        return None;
    }
    if side == into {
        let (to, now) = reorder(i, to, on[side], n);
        if to == i {
            return None;
        }
        let tab = tabs[side].remove(i);
        tabs[side].insert(to, tab);
        on[side] = now;
        return Some(Moved::Along);
    }
    if into == tabs.len() {
        if n < 2 {
            return None;
        }
        tabs.push(vec![]);
        on.push(0);
    }
    let tab = tabs[side].remove(i);
    let shown = on[side];
    on[side] = if i < shown {
        shown - 1
    } else {
        shown.min(n.saturating_sub(2))
    };
    let to = to.min(tabs[into].len());
    tabs[into].insert(to, tab);
    on[into] = to;
    let mut into = into;
    if tabs[side].is_empty() {
        tabs.remove(side);
        on.remove(side);
        if into > side {
            into -= 1;
        }
    }
    Some(Moved::Across {
        side: into,
        tab: to,
    })
}

/// What Copy or Cut put on the app's clipboard: paths on a device, to paste into a folder.
struct Clip {
    src: String,
    paths: Vec<String>,
    moving: bool,
}

pub struct Ferry {
    st: Arc<AppState>,
    /// The pane shown on each side: the chosen one of its tabs.
    panes: Vec<Entity<Pane>>,
    /// Each side's tabs, and which is shown.
    tabs: Vec<Vec<Entity<Pane>>>,
    tab_on: Vec<usize>,
    /// Tabs closed this run, the last closed at the end, for Reopen closed tab.
    closed: Vec<tabs::Closed>,
    window: gpui::AnyWindowHandle,
    active: usize,
    places: Vec<Place>,
    devices: Devices,
    conns: Vec<Info>,
    /// Devices being connected, by their place on USB.
    connecting: HashSet<String>,
    /// Devices to leave alone while they stay plugged in: connected once (a disconnected one
    /// stays so), or connected over Wi-Fi by hand.
    tried: HashSet<String>,
    /// Devices connecting on their own (Settings > Phones) that haven't yet: when each is tried
    /// again, by `devices::retry_key`.
    retries: HashMap<String, devices::Retry>,
    /// When phones were being opened or let go of, which can reset them on USB.
    handled: devices::Handled,
    /// A connection that failed, a device gone, handed to the notifications as the window is
    /// drawn (`told.rs`).
    note: Option<(String, bool)>,
    teller: crate::told::Teller,
    jobs: Vec<Job>,
    /// The notifications, and the work each pane had going on when last seen.
    notes: Entity<notes::Notes>,
    /// How many files quick open has been asked to open: only the last one is.
    picks: u64,
    doing_seen: std::collections::HashMap<gpui::EntityId, String>,
    next_job: u32,
    /// Replace in folder is writing files.
    replacing: bool,
    /// Copies and moves not finished when Ferry last quit, offered under the panes to resume.
    paused: Vec<crate::pane::Again>,
    /// Quitting: what was remembered for it stays, whatever finishes after.
    quitting: bool,
    clip: Option<Clip>,
    /// What the system clipboard held after the last Copy: when it holds something else, that was
    /// copied since, and Paste takes it instead.
    wrote: Held,
    /// The server connections kept (`conns::file()`), and how those not connected are doing.
    servers: Vec<Conn>,
    server_state: HashMap<String, Server>,
    /// The network shares mounted now.
    mounts: Vec<SmbMount>,
    /// Disks fsd indexed that aren't connected, shown under the computer to browse.
    offline: Vec<crate::offline::Offline>,
    /// The form adding or changing a connection (with the id it changes), when it's open.
    form: Option<(Entity<ServerForm>, Option<String>, Subscription)>,
    /// The database connection dialog, when it's open.
    db_form: Option<(Entity<crate::db::connect::ConnectView>, Subscription)>,
    /// Favourite folders on the computer, as app paths.
    favs: Vec<String>,
    /// The sidebar is shown (File browser, ⌘1, hides it).
    sidebar_on: bool,
    /// The window was opened with the tabs in its title bar (`title.rs`), a press on an empty
    /// part of it that hasn't moved yet, and how far down the window's buttons were put.
    title_tabs: bool,
    gripped: bool,
    buttons_y: Option<f32>,
    /// The panel shown in place of the panes, when one is open.
    panel: Option<Panel>,
    /// Settings, a dialog over the window while it's open.
    settings: Option<(Entity<SettingsView>, Subscription)>,
    /// The actions that can be undone, oldest first: what each was, and how.
    undos: Vec<history::Step<Undo>>,
    /// What was undone and can be done again; a new action ends that.
    redos: Vec<history::Step<undo::Redo>>,
    /// Counts the actions, for an undo that ends after a new one.
    acts: u64,
    /// Comparing the panes by the files' content too.
    cmp_content: bool,
    /// The sync between the two panes, while there's one, and whether its marks are being
    /// worked out.
    sync: Option<(Entity<SyncBar>, Subscription)>,
    sync_marking: bool,
    /// The Developer view (databases, scripts, the terminal) in the sidebar's place.
    dev_on: bool,
    /// The Developer view's menu for a kept database connection: where, and which.
    db_menu: Option<(gpui::Point<gpui::Pixels>, usize)>,
    /// The menu of a database open that isn't a kept connection: where, and which of `dbs`.
    open_db_menu: Option<(gpui::Point<gpui::Pixels>, usize)>,
    /// The Developer view's script menu: where, and the script's path.
    script_menu: Option<(gpui::Point<gpui::Pixels>, String)>,
    /// The databases open in the panes, as the Developer view lists them, and the kept
    /// connection picked there (as kept, so it stays picked when others come or go).
    dbs: Vec<developer::OpenDb>,
    db_pick: Option<crate::db::connect::Saved>,
    /// Syncs kept in the sidebar, to run again.
    pairs: Vec<Pair>,
    /// Phones connected over Wi-Fi before, as (name, address), newest first.
    wifi: Vec<(String, String)>,
    /// Devices connected over USB before, newest first (`store::KnownDevice`).
    known: Vec<crate::store::KnownDevice>,
    /// The Connect over Wi-Fi panel, while it's open.
    wifi_view: Option<gpui::WeakEntity<WifiView>>,
    /// Nearby computers: files sent to them and taken from them.
    near: nearby::Near,
    /// Connected computers' own downloads from web addresses, by the computer's id.
    web: HashMap<String, web_downloads::Theirs>,
    /// The command palette, over the window while it's open.
    palette: Option<(Entity<PaletteView>, Subscription)>,
    /// The computer's folders shown lately, newest first.
    recent: Vec<String>,
    /// The folder each side was last in on each phone and server (`store::Saved::last`).
    last: std::collections::BTreeMap<String, String>,
    /// Named workspaces: the panes' tabs, to open again.
    workspaces: Vec<Workspace>,
    /// Searches of the computer kept in the sidebar.
    searches: Vec<crate::store::SavedSearch>,
    /// The name being typed for a new workspace, in the sidebar.
    ws_name: Option<(Entity<crate::text_field::TextField>, Subscription)>,
    /// A workspace's new name being typed in its row: the name it has, and the field.
    ws_rename: Option<(String, Entity<crate::text_field::TextField>, Subscription)>,
    /// A workspace's menu: where it was opened, and the workspace's name.
    ws_menu: Option<(gpui::Point<gpui::Pixels>, String)>,
    /// The sidebar headings' menu, for choosing the sections, where it was opened.
    side_menu: Option<gpui::Point<gpui::Pixels>>,
    /// A sync pair's menu: where it was opened, and the pair.
    pair_menu: Option<(gpui::Point<gpui::Pixels>, Pair)>,
    /// A saved search's menu: where it was opened, and which.
    search_menu: Option<(gpui::Point<gpui::Pixels>, usize)>,
    /// The Tags section's menu: where it was opened, and the tag it's of, or None for the
    /// heading's, which adds one.
    tag_menu: Option<(
        gpui::Point<gpui::Pixels>,
        Option<ferry_core::files::tags::Tag>,
    )>,
    /// A tab's menu: where it was opened, and the tab (side, index).
    tab_menu: Option<(gpui::Point<gpui::Pixels>, usize, usize)>,
    /// The sidebar's folders opened, by (device, path), and the folders in each: None while
    /// they're being listed.
    side_open: SideOpen,
    /// How far down the sidebar and the Developer list are, and their headings staying at the top.
    side_held: crate::sticky::Held,
    dev_held: crate::sticky::Held,
    /// A sidebar folder's menu: where it was opened, and the folder (device, path).
    /// A sidebar folder's menu: where it opened, the row's id, its device and path.
    place_menu: Option<(gpui::Point<gpui::Pixels>, SharedString, String, String)>,
    /// How fsd has the disk the menu is for, by its path, once it answered.
    #[cfg(feature = "fsd")]
    place_disk: Option<(String, ferry_core::fsd::disks::DiskIndex)>,
    /// Git projects offered to Ferry Service's code index.
    #[cfg(feature = "fsd")]
    code: code_index::CodeOffers,
    /// A sidebar folder being renamed in its row: the row's id and the field for its name.
    /// Where a row or folder being dragged in the sidebar would go: a list, and the place in it
    /// (0 before its first row), where a bar shows. Found again at each move of the pointer.
    side_drop: Option<(SideList, usize)>,
    side_rename: Option<(
        SharedString,
        Entity<crate::text_field::TextField>,
        Subscription,
    )>,
    _subs: Vec<Subscription>,
    /// The panes' events, dropped with the panes when a workspace is opened.
    watches: Vec<Subscription>,
    /// What has the system tell of changes in the folders shown, and those folders.
    followed: Option<ferry_core::platform::Followed>,
    /// The computer's folders the panes list, as `follow_shown` last saw them.
    shown_dirs: Vec<String>,
    #[cfg(feature = "fsd")]
    checker: Option<ferry_core::fsd::Checker>,
    /// Whether the launch has settled (the session is in): not remembered before.
    started: bool,
    /// The newest workspace opening.
    apply_gen: workspaces::Latest,
}

/// The sidebar's sections, top to bottom: (key, title). The computer's title is its name.
pub const SECTIONS: &[(&str, &str)] = &[
    ("workspaces", "Workspaces"),
    ("favs", "Favourites"),
    ("searches", "Searches"),
    // Found with Spotlight.
    #[cfg(target_os = "macos")]
    ("tags", "Tags"),
    ("pc", ferry_core::platform::COMPUTER),
    ("pairs", "Sync pairs"),
    ("devices", "Devices"),
    ("servers", "Servers"),
];

/// The sections in the order chosen (`stored`, keys of `SECTIONS`), then any it doesn't name.
pub fn section_order(stored: &[String]) -> Vec<&'static str> {
    let mut order: Vec<&'static str> = vec![];
    for k in stored {
        if let Some(s) = SECTIONS.iter().find(|s| s.0 == k)
            && !order.contains(&s.0)
        {
            order.push(s.0);
        }
    }
    order.extend(
        SECTIONS
            .iter()
            .map(|s| s.0)
            .filter(|k| !order.contains(k))
            .collect::<Vec<_>>(),
    );
    order
}

/// `order` with section `from` dropped on section `to`: put where `to` was, so `to` moves aside
/// (down when `from` came from above it, else up).
pub fn moved_section<'a>(order: &[&'a str], from: &str, to: &str) -> Vec<&'a str> {
    let mut v = order.to_vec();
    let (Some(a), Some(b)) = (
        v.iter().position(|k| *k == from),
        v.iter().position(|k| *k == to),
    ) else {
        return v;
    };
    let key = v.remove(a);
    v.insert(b, key);
    v
}

/// The sidebar's open folders: (device, path) to the folders in it, once they're read.
type SideOpen = HashMap<(String, String), Option<SideFolders>>;

/// The (name, path) of each folder in one, by name, and whether it has files too.
#[derive(Default)]
struct SideFolders {
    dirs: Vec<(String, String)>,
    files: bool,
}

impl SideFolders {
    fn of(items: Vec<crate::folder::Entry>) -> Self {
        let files = items.iter().any(|e| !e.dir);
        let mut dirs: Vec<(String, String)> = items
            .into_iter()
            .filter(|e| e.dir)
            .map(|e| (e.name, e.path))
            .collect();
        dirs.sort_by(|a, b| ferry_core::device::name_order(&a.0, &b.0));
        SideFolders { dirs, files }
    }

    /// The folder it has and nothing else, which is then shown on its row.
    fn only(&self) -> Option<&(String, String)> {
        match &self.dirs[..] {
            [one] if !self.files => Some(one),
            _ => None,
        }
    }
}

/// Whether `cwd` is inside the folder `dir` (not the folder itself).
pub fn inside(dir: &str, cwd: &str) -> bool {
    let dir = dir.trim_end_matches('/');
    cwd.len() > dir.len() + 1 && cwd.starts_with(dir) && cwd.as_bytes()[dir.len()] == b'/'
}

/// A sidebar list whose rows are put in order by dragging.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SideList {
    Favs,
    Workspaces,
    Searches,
    Pairs,
    /// The computer's home folder and disks, kept in `Prefs::side_rows` by path.
    Computer,
    /// The phones connected, kept in `Prefs::side_rows` by `place_key`.
    Devices,
    Servers,
}

impl SideList {
    /// Its key in `Prefs::side_rows`, for a list kept there.
    pub fn rows_key(self) -> &'static str {
        match self {
            SideList::Computer => "pc",
            SideList::Devices => "devices",
            _ => "",
        }
    }
}

/// Row `1` of list `0` (its place there), named `2`, being dragged to another place in it.
#[derive(Clone)]
pub struct DraggedRow(SideList, usize, SharedString);

impl Render for DraggedRow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        dragged_label(self.2.clone(), cx)
    }
}

/// `v` with its item `from` put at `at`, a place between items (0 before the first, `len`
/// after the last), as the bar showing where it goes stands. False when it stays where it was.
pub fn moved_to<T>(v: &mut Vec<T>, from: usize, at: usize) -> bool {
    if from >= v.len() || at > v.len() || at == from || at == from + 1 {
        return false;
    }
    let x = v.remove(from);
    v.insert(if at > from { at - 1 } else { at }, x);
    true
}

/// The places of `keys` (rows in the order they come in) in the order `stored` puts them: those
/// it names first, as it has them, then the others as they come.
pub fn in_order(keys: &[String], stored: &[String]) -> Vec<usize> {
    let mut out: Vec<usize> = stored
        .iter()
        .filter_map(|s| keys.iter().position(|k| k == s))
        .collect();
    let mut seen = std::collections::HashSet::new();
    out.retain(|i| seen.insert(*i));
    out.extend((0..keys.len()).filter(|i| !seen.contains(i)));
    out
}

/// `stored` after the row `from` of `shown` (the keys in the order shown) is put at `at`: the
/// rows shown in their new order, then those it kept that aren't there now (a disk unplugged),
/// so they come back where they were.
pub fn rows_moved(
    shown: &[String],
    stored: &[String],
    from: usize,
    at: usize,
) -> Option<Vec<String>> {
    let mut v = shown.to_vec();
    if !moved_to(&mut v, from, at) {
        return None;
    }
    v.extend(stored.iter().filter(|s| !shown.contains(s)).cloned());
    Some(v)
}

/// What a sidebar row or heading being dragged looks like under the pointer: its name.
fn dragged_label(name: SharedString, cx: &gpui::App) -> gpui::Div {
    let t = theme(cx);
    div()
        .px_3()
        .py_1()
        .rounded(crate::theme::size::r8())
        .bg(t.overlay)
        .shadow(t.floating())
        .text_sm()
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(t.text)
        .child(name)
}

/// A section's heading being dragged to another place in the sidebar.
#[derive(Clone)]
pub struct DraggedSection(&'static str, SharedString);

impl Render for DraggedSection {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        dragged_label(self.1.clone(), cx)
    }
}

impl Ferry {
    pub fn new(
        st: Arc<AppState>,
        start: Option<String>,
        saved: Saved,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let appearance = cx.observe_window_appearance(window, |_, window, cx| {
            cx.set_global(look(crate::settings::prefs_ref(cx), window.appearance()));
            cx.refresh_windows();
        });
        // The panes are cached views, drawn again only when they change themselves: a change of
        // what they all read (the choices, the colours) draws every one again. The sidebar's
        // width, dragged, isn't one of them.
        let mut seen = crate::settings::prefs(cx);
        let prefs_sub = cx.observe_global::<Prefs>(move |_, cx| {
            let now = crate::settings::prefs_ref(cx);
            // The width alone (a drag) is kept in step, with no redraw of the panes.
            seen.sidebar_w = now.sidebar_w;
            if *now != seen {
                seen = now.clone();
                cx.refresh_windows();
            }
        });
        let theme_sub = cx.observe_global::<Theme>(|_, cx| cx.refresh_windows());
        // A tag given in Finder changes no date: the tags shown are read again on coming back.
        cx.observe_window_activation(window, |this, window, cx| {
            if window.is_window_active() {
                for p in this.panes.clone() {
                    p.update(cx, |p, cx| p.read_tags(cx));
                }
            }
        })
        .detach();
        cx.set_global(crate::told::Told::default());
        let notes = cx.new(notes::Notes::new);
        let retry_sub = cx.subscribe(&notes, |this, _, ev: &notes::RetryCopy, cx| {
            let a = ev.1.clone();
            // Its tab closed since: told about in the active one.
            let pane = ev.0.upgrade().unwrap_or_else(|| this.active_pane());
            this.run_again(a, pane, cx);
        });
        let go_sub = cx.subscribe_in(&notes, window, |this, _, ev: &notes::GoTo, window, cx| {
            this.go(ev.0.src.clone(), ev.0.dir.clone(), window, cx);
        });
        // The folders left last time, unless one was asked for. Whether they're still there is
        // looked at off the UI thread (`skip_gone`): a network path that's gone can take a
        // minute to answer.
        let mut left: Vec<SavedPane> = if saved.prefs.restore {
            saved.panes.clone()
        } else {
            vec![]
        };
        let start_none = start.is_none();
        if let Some(path) = start {
            match left.first_mut() {
                Some(p) => p.path = path,
                None => left.push(SavedPane {
                    path,
                    ..Default::default()
                }),
            }
        }
        if left.is_empty() {
            left.push(SavedPane {
                path: places::home(),
                ..Default::default()
            });
        }
        left.truncate(2);
        // A folder asked for (the command line) is opened as it is, a file included: only the
        // folders left last time are looked at.
        let check: Vec<Option<String>> = left
            .iter()
            .enumerate()
            .map(|(i, p)| (i > 0 || start_none).then(|| p.path.clone()))
            .collect();
        let opened: Vec<Entity<Pane>> = left
            .iter()
            .map(|sp| {
                let sp = sp.clone();
                let st = st.clone();
                cx.new(move |cx| {
                    let mut p = Pane::new(st, sp.path.clone(), cx);
                    p.view = sp.view();
                    p.preview_on = sp.preview;
                    (p.tree, p.group) = (sp.tree, sp.group);
                    p.reopen = sp.reopen();
                    p.list_w = sp.list_w.clone();
                    p.restore_columns(sp.col_root.clone(), cx);
                    p
                })
            })
            .collect();
        let release = cx.on_release(|this: &mut Ferry, cx| this.remember_now(cx));
        let quit = cx.on_app_quit(|this: &mut Ferry, cx| {
            this.remember_now(cx);
            this.quitting = true;
            async {}
        });
        // The window stays open while a tab has changes not saved.
        let me = cx.weak_entity();
        window.on_window_should_close(cx, move |window, cx| {
            me.update(cx, |this, cx| this.may_close(window, cx))
                .unwrap_or(true)
        });
        let (servers, note) = match conns::load(&conns::file()) {
            // A test's window has none of the user's, and connects to nothing (below).
            _ if cfg!(test) => (vec![], None),
            Ok(list) => (list, None),
            Err(e) => (vec![], Some((e, true))),
        };
        // A settings file that couldn't be read is said so, before a server list's problem.
        let note = saved.warning.clone().map(|w| (w, true)).or(note);
        crate::browse::know(&sidebar::pc_favs(&saved.favs), &saved.recent);
        let mut this = Ferry {
            st,
            panes: vec![],
            tabs: vec![],
            tab_on: vec![],
            closed: vec![],
            window: window.window_handle(),
            active: 0,
            places: places::usual(),
            devices: Devices::default(),
            conns: vec![],
            connecting: HashSet::new(),
            tried: HashSet::new(),
            retries: HashMap::new(),
            handled: Default::default(),
            note,
            teller: Default::default(),
            jobs: vec![],
            notes,
            picks: 0,
            doing_seen: Default::default(),
            next_job: 1,
            replacing: false,
            paused: saved.unfinished.clone(),
            quitting: false,
            clip: None,
            wrote: Held::default(),
            servers,
            server_state: HashMap::new(),
            mounts: vec![],
            offline: vec![],
            form: None,
            db_form: None,
            favs: saved.favs,
            sidebar_on: true,
            title_tabs: saved.prefs.tabs_in_title(),
            gripped: false,
            buttons_y: None,
            panel: None,
            settings: None,
            undos: vec![],
            redos: vec![],
            acts: 0,
            cmp_content: false,
            sync: None,
            sync_marking: false,
            pairs: saved.pairs.clone(),
            dev_on: false,
            db_menu: None,
            open_db_menu: None,
            script_menu: None,
            dbs: vec![],
            db_pick: None,
            wifi: saved.wifi.clone(),
            known: saved.known.clone(),
            wifi_view: None,
            near: Default::default(),
            web: Default::default(),
            palette: None,
            recent: saved.recent.clone(),
            last: saved.last.clone(),
            workspaces: saved.workspaces.clone(),
            searches: saved.searches.clone(),
            ws_name: None,
            ws_rename: None,
            ws_menu: None,
            side_menu: None,
            pair_menu: None,
            search_menu: None,
            tag_menu: None,
            tab_menu: None,
            side_open: HashMap::new(),
            side_held: Default::default(),
            dev_held: Default::default(),
            place_menu: None,
            #[cfg(feature = "fsd")]
            place_disk: None,
            #[cfg(feature = "fsd")]
            code: Default::default(),
            side_drop: None,
            side_rename: None,
            _subs: vec![
                appearance,
                prefs_sub,
                theme_sub,
                retry_sub,
                go_sub,
                release,
                quit,
                Self::script_keys(cx),
            ],
            watches: vec![],
            followed: None,
            shown_dirs: vec![],
            #[cfg(feature = "fsd")]
            checker: None,
            started: false,
            apply_gen: Default::default(),
        };
        for p in opened {
            this.add_pane(p, cx);
        }
        this.activate(0, window, cx);
        // Every tab, when they were kept and no folder was asked for. Folders left last time that
        // are gone since are looked at off the UI thread (a network path can take a minute to
        // answer), all at once; nothing is remembered before that's done, so the stand-in panes
        // never replace the session.
        let session = saved
            .session
            .clone()
            .filter(|w| saved.prefs.restore && start_none && w.sides.iter().any(|s| s.len() > 1));
        let mut paths: Vec<String> = check.iter().flatten().cloned().collect();
        if let Some(w) = &session {
            paths.extend(w.sides.iter().flatten().map(|p| p.path.clone()));
        }
        cx.spawn_in(window, async move |this, cx| {
            let gone = cx
                .background_executor()
                .spawn(async move { workspaces::gone_paths(paths) })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                for (i, path) in check.iter().enumerate() {
                    let Some(path) = path.as_ref().filter(|p| gone.contains(*p)) else {
                        continue;
                    };
                    let Some(p) = this.panes.get(i) else { continue };
                    p.update(cx, |p, cx| {
                        if p.src == "pc" && p.path == *path {
                            p.open_place("pc", places::home(), cx);
                        }
                    });
                }
                if let Some(w) = session {
                    this.apply_now(w, &gone, window, cx);
                }
                this.started = true;
                this.add_usual_favs(cx);
                this.remember(cx);
            });
        })
        .detach();
        if cfg!(test) {
            return this;
        }
        crate::rules::start(this.st.pc.clone(), cx);
        this.keep_looking(cx);
        this.reconnect_wifi(cx);
        this.nearby_again(cx);
        this.follow_changes(cx);
        // The servers are connected again at launch; shares stay as the system has them.
        for c in this.servers.clone() {
            if !c.kind.mounted() {
                this.connect_server(c, servers::Then::Stay, cx);
            }
        }
        this
    }

    /// A pane's device, folder and the device's name.
    fn place_of(p: &Entity<Pane>, cx: &gpui::App) -> (String, String, String) {
        let p = p.read(cx);
        (p.src.clone(), p.path.clone(), p.label.clone())
    }

    /// Panes showing `dir` on `src` list it again.
    fn reload(&self, src: &str, dir: &str, cx: &mut Context<Self>) {
        self.reload_any(&[(src.to_string(), dir.to_string())], cx);
    }

    /// Panes showing any of `dirs` (device, folder) list again, each once.
    fn reload_any(&self, dirs: &[(String, String)], cx: &mut Context<Self>) {
        for p in self.every() {
            let shown = self.panes.contains(&p);
            p.update(cx, |p, cx| {
                if dirs.iter().any(|(src, dir)| p.lists(src, dir)) {
                    p.reload(shown, cx);
                }
            });
        }
    }
}

/// Folder `dir` of device `src` (its name `label`), as a notification about files going there
/// names it.
fn place_of(src: &str, label: &str, dir: &str) -> Named {
    Named {
        words: place_words(src, label, dir),
        ..Named::new(src, dir)
    }
}

/// Where files go, whole: the computer's folder as it writes it, or a device's and its name.
fn place_words(src: &str, label: &str, dir: &str) -> String {
    if src == "pc" {
        ferry_core::platform::shown(dir)
    } else if dir == "/" {
        label.to_string()
    } else {
        format!("{dir} on {label}")
    }
}

/// What to say of a copy or move into `place`, and whether it's an error.
fn report_words(
    done: &Result<TransferReport, String>,
    moving: bool,
    place: &str,
) -> (String, bool) {
    match done {
        Err(e) => (e.clone(), true),
        Ok(r) => {
            let n = r.copied + r.moved;
            let verb = if moving { "Moved" } else { "Copied" };
            let mut words = if r.cancelled {
                let doing = if moving { "moving" } else { "copying" };
                format!("Stopped {doing} to {place} after {n} {}.", files(n))
            } else {
                format!("{verb} {n} {} to {place}.", files(n))
            };
            if r.already > 0 {
                words.push_str(&format!(" {} already there.", r.already));
            }
            if !r.skipped.is_empty() {
                let list: Vec<String> = r
                    .skipped
                    .iter()
                    .take(3)
                    .map(|(name, why)| format!("{name} ({why})"))
                    .collect();
                words.push_str(&format!(
                    " {} skipped: {}{}",
                    r.skipped.len(),
                    list.join(", "),
                    if r.skipped.len() > 3 { ", …" } else { "." }
                ));
            }
            (words, !r.skipped.is_empty())
        }
    }
}

fn files(n: u32) -> &'static str {
    if n == 1 { "item" } else { "items" }
}

/// The two sides' split: the first side's share, each side at least 280 px.
const PANES: crate::split::Part = crate::split::Part {
    key: "panes",
    from: crate::split::From::Share,
    min: 280.,
    rest: 0.,
};

/// Each side's list of tabs in the Rail layout. A key each: every listener hears every edge, and
/// both would measure from their own left.
const RAILS: [crate::split::Part; 2] = [rail("rail"), rail("rail-2")];

const fn rail(key: &'static str) -> crate::split::Part {
    crate::split::Part {
        key,
        from: crate::split::From::Left,
        min: 100.,
        rest: 180.,
    }
}

impl Render for Ferry {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let id = cx.entity_id();
        self.teller.hand_on(id, &mut self.note, "Devices", cx);
        let asked = crate::ask::layer(window, cx);
        let password = crate::ask::password::layer(window, cx);
        let naming = crate::ask::name::layer(window, cx);
        let from_web = crate::ask::web::layer(window, cx);
        let clashing = crate::ask::clash::layer(window, cx);
        let merging = crate::ask::merge::layer(window, cx);
        let choosing = crate::ask::options::layer(window, cx);
        if crate::reach::on() {
            let files = self.active_pane().read(cx).focus_handle(cx);
            window.on_next_frame(move |window, _| {
                window.on_next_frame(move |window, cx| crate::reach::mend(&files, window, cx))
            });
        }
        let t = theme(cx);
        let n = self.panes.len();
        // With two panes, the active one's sheet is edged with the accent.
        let lits: Vec<bool> = (0..n)
            .map(|i| n > 1 && i == self.active && !self.panes[i].read(cx).term_focused(window, cx))
            .collect();
        if cx
            .try_global::<MenuFacts>()
            .is_none_or(|f| f.split != (n > 1))
        {
            cx.default_global::<MenuFacts>().split = n > 1;
        }
        let layout = crate::settings::prefs_ref(cx).layout;
        // One surface: no gaps, and a line where the parts meet.
        let flush = layout == Layout::Studio;
        let inset = if flush {
            0.
        } else {
            crate::theme::size::inset()
        };
        self.place_buttons(window, cx);
        let top = self.top(window, cx);
        // A raised sheet of paper on the frame, for the panes and the panels.
        // What fills it leaves the background to it: `overflow_hidden` clips to a rectangle, so a
        // background of its own would cover the round corners.
        let paper = |lit: bool| {
            div()
                .flex_1()
                .min_h_0()
                .min_w_0()
                .bg(t.bg)
                .border_color(if lit { t.accent } else { t.line })
                .map(|d| match flush {
                    true => d.border_t_1(),
                    false => d
                        .rounded(crate::theme::size::r12())
                        .border_1()
                        .shadow(t.raised()),
                })
                .overflow_hidden()
        };
        // A pane is drawn again only when it (or something in it) changed, or the whole window
        // is refreshed: the choices, colours, focus and a drag in progress all do that.
        let cached = |p: &Entity<Pane>| {
            gpui::AnyView::from(p.clone()).cached(gpui::StyleRefinement::default().size_full())
        };
        let split_zone = n == 1 && self.tabs[0].len() > 1 && self.tab_dragging(cx);
        // The tabs are the window's top where they're over the panes; elsewhere it's a strip.
        let tabs_on_top = matches!(layout, Layout::Tiles | Layout::Studio) && self.panel.is_none();
        let strip = top.filter(|_| !tabs_on_top).map(|h| h - inset);
        let bars: Vec<Option<gpui::AnyElement>> = (0..n)
            .map(|i| {
                let clear = if i == 0 {
                    self.clear_of_buttons(inset)
                } else {
                    0.
                };
                self.tab_bar(i, top.filter(|_| tabs_on_top).map(|_| clear), cx)
            })
            .collect();
        // The font picked in Settings > General, for everything that doesn't name its own.
        let ui_font = crate::settings::prefs_ref(cx).ui_font.clone();
        // And its size: GPUI's text sizes are in rems.
        window.set_rem_size(crate::theme::size::rem(
            crate::settings::prefs_ref(cx).ui_size,
        ));
        div()
            .when(!ui_font.is_empty(), |d| d.font_family(ui_font))
            .key_context(CONTEXT)
            .on_action(cx.listener(Self::new_tab))
            .on_action(cx.listener(Self::close_tab))
            .on_action(cx.listener(Self::reopen_tab))
            .on_action(cx.listener(Self::quit))
            .on_action(cx.listener(Self::next_tab))
            .on_action(cx.listener(Self::prev_tab))
            .on_action(cx.listener(Self::other_pane))
            .on_action(cx.listener(|this, _: &crate::reach::NextControl, window, cx| {
                this.go_to_control(false, window, cx)
            }))
            .on_action(cx.listener(|this, _: &crate::reach::PrevControl, window, cx| {
                this.go_to_control(true, window, cx)
            }))
            .on_action(cx.listener(|this, _: &crate::reach::Leave, window, cx| {
                // Over a layer, Esc is the layer's: it closes it.
                if this.covered(cx).is_some() {
                    return cx.propagate();
                }
                let files = this.active_pane().read(cx).focus_handle(cx);
                crate::reach::end(&files, window, cx)
            }))
            .capture_any_mouse_down(cx.listener(|this, _, window, cx| {
                this.gripped = false;
                let files = this.active_pane().read(cx).focus_handle(cx);
                crate::reach::end_by_mouse(files, window)
            }))
            .on_action(cx.listener(Self::split))
            .on_action(cx.listener(Self::toggle_sidebar))
            .on_action(cx.listener(Self::undo_last))
            .on_action(cx.listener(Self::redo_last))
            .on_action(cx.listener(|this, _: &crate::split::Remember, _, cx| this.remember(cx)))
            .on_action(cx.listener(|this, _: &FindDupes, window, cx| {
                this.open_dupes(crate::dupes::Look::Same, window, cx)
            }))
            .on_action(cx.listener(|this, _: &FindInFolder, window, cx| {
                this.open_find_in(None, window, cx)
            }))
            .on_action(cx.listener(|this, a: &FindInDir, window, cx| {
                this.open_find_in(Some(a.0.clone()), window, cx)
            }))
            .map(|d| {
                #[cfg(feature = "fsd")]
                let d = d
                    .on_action(cx.listener(|this, a: &IndexCode, _, cx| {
                        this.index_code(a.0.clone(), cx)
                    }))
                    .on_action(cx.listener(|this, a: &StopIndexingCode, _, cx| {
                        this.stop_indexing_code(a.0.clone(), cx)
                    }));
                d
            })
            .on_action(cx.listener(|this, _: &FindSimilarPictures, window, cx| {
                this.open_dupes(crate::dupes::Look::Pictures, window, cx)
            }))
            .on_action(cx.listener(|this, _: &ShowSpace, _, cx| this.open_space(cx)))
            .on_action(cx.listener(|this, _: &ShowChanges, _, cx| this.open_changes(cx)))
            .on_action(cx.listener(|this, _: &ImportPhotos, _, cx| this.open_import(cx)))
            .on_action(cx.listener(|this, _: &CompareMarks, _, cx| {
                this.stop_sync(cx);
                this.compare(cx)
            }))
            .on_action(cx.listener(|this, _: &SyncOther, window, cx| {
                this.sync_to_other(window, cx)
            }))
            .on_action(cx.listener(|this, _: &RunScript, _, cx| this.open_scripts(cx)))
            .on_action(
                cx.listener(|this, _: &OpenPalette, window, cx| this.open_palette(window, cx)),
            )
            .on_action(cx.listener(|this, _: &QuickOpen, window, cx| this.quick_open(window, cx)))
            .on_action(
                cx.listener(|this, _: &OpenSettings, window, cx| this.open_settings(window, cx)),
            )
            .on_action(cx.listener(|this, _: &ShowShortcuts, window, cx| {
                this.open_settings_at(Some(crate::settings::SettingsAt::Keys), window, cx)
            }))
            .on_action(cx.listener(|this, _: &OpenBackups, window, cx| {
                this.open_settings_at(Some(crate::settings::SettingsAt::Backups), window, cx)
            }))
            .on_action(cx.listener(|this, _: &OpenHistory, window, cx| {
                this.open_settings_at(Some(crate::settings::SettingsAt::History), window, cx)
            }))
            .on_action(cx.listener(|this, _: &OpenWifi, _, cx| this.open_wifi(cx)))
            .on_action(cx.listener(|this, _: &OpenNearby, _, cx| this.open_nearby(None, cx)))
            .on_action(cx.listener(|this, _: &LookAgain, _, cx| this.look_again(cx)))
            .on_action(cx.listener(|this, _: &OpenDatabases, _, cx| this.open_databases(None, cx)))
            .on_action(cx.listener(|this, _: &OpenDeveloper, _, cx| this.open_developer(cx)))
            .on_action(cx.listener(|this, a: &ConnectDb, _, cx| {
                if a.0 < prefs(cx).db_conns.len() {
                    this.open_databases(Some((a.0, true)), cx)
                }
            }))
            .on_action(cx.listener(|this, _: &SaveWorkspace, window, cx| {
                this.ask_workspace_name(window, cx)
            }))
            .on_action(cx.listener(|this, a: &OpenWorkspace, window, cx| {
                if let Some(w) = this.workspaces.get(a.0).cloned() {
                    this.apply(w, window, cx);
                }
            }))
            .on_action(cx.listener(|this, a: &RunPair, window, cx| {
                if let Some(pair) = this.pairs.get(a.0).cloned() {
                    this.open_pair(pair, window, cx)
                }
            }))
            .on_drag_move(
                cx.listener(|_, e: &gpui::DragMoveEvent<SidebarEdge>, _, cx| {
                    // Changed in place: a drag sends a move for every pixel, and the choices
                    // are too big to copy for each.
                    let w = crate::settings::sidebar_width(
                        f32::from(e.event.position.x) - crate::theme::size::ACTIVITY,
                    );
                    if cx.has_global::<Prefs>() {
                        cx.global_mut::<Prefs>().sidebar_w = w;
                    } else {
                        let mut p = prefs(cx);
                        p.sidebar_w = w;
                        cx.set_global(p);
                    }
                    cx.notify();
                }),
            )
            .on_drop(cx.listener(|this, _: &SidebarEdge, _, cx| this.remember(cx)))
            // Esc ends a drag, dropping nothing, wherever the focus is.
            .capture_key_down(|e, window, cx| {
                crate::pane::cancel_drag(e, window, cx);
            })
            // A drag let go anywhere, over its edge or not, keeps the sizes it left.
            .capture_any_mouse_up(|_, window, cx| {
                cx.set_global(crate::pane::FolderDrag(false));
                crate::drag_out::ended(cx);
                if cx.has_active_drag() {
                    window.dispatch_action(Box::new(crate::split::Remember), cx);
                }
            })
            .on_mouse_up_out(gpui::MouseButton::Left, |_, window, cx| {
                if cx.has_active_drag() {
                    window.dispatch_action(Box::new(crate::split::Remember), cx);
                }
            })
            .relative()
            .size_full()
            .flex()
            .flex_row()
            .bg(t.side)
            .text_color(t.text)
            .text_sm()
            // A pane's items dragged past the window's edge go on to other apps.
            .child(crate::drag_out::follow())
            .child(
                div()
                    .flex_none()
                    .h_full()
                    .flex()
                    .flex_col()
                    .when_some(top, |d, h| {
                        let strip = self.top_strip("top-activity", h, cx);
                        // With no sidebar the buttons are over the panes' part too: one colour.
                        let one = flush && !self.sidebar_on;
                        d.child(strip.when(one, |d| d.bg(t.bg)))
                    })
                    .child(div().flex_1().min_h_0().child(self.activity_bar(cx))),
            )
            .when(self.sidebar_on, |d| {
                d.child(
                    div()
                        .relative()
                        .flex()
                        .flex_none()
                        .flex_col()
                        .w(px(crate::settings::prefs_ref(cx).sidebar_w))
                        .h_full()
                        .when_some(top, |d, h| d.child(self.top_strip("top-sidebar", h, cx)))
                        .child(if self.dev_on {
                            div()
                                .flex_1()
                                .min_h_0()
                                .child(self.developer(cx))
                                .into_any_element()
                        } else {
                            div()
                                .flex_1()
                                .min_h_0()
                                .child(self.sidebar(cx))
                                .into_any_element()
                        })
                        // Its right edge, dragged to make it wider or narrower.
                        .child(
                            crate::split::with_tip(div().id("sidebar-edge"))
                                .absolute()
                                .top_0()
                                .bottom_0()
                                .right_0()
                                .w(px(6.))
                                .cursor_col_resize()
                                .on_drag(SidebarEdge, |_, _, _, cx| cx.new(|_| gpui::Empty))
                                .on_click(cx.listener(|this, ev: &gpui::ClickEvent, _, cx| {
                                    if ev.click_count() >= 2 {
                                        let mut p = prefs(cx);
                                        p.sidebar_w = Prefs::default().sidebar_w;
                                        cx.set_global(p);
                                        this.remember(cx);
                                        cx.notify();
                                    }
                                })),
                        ),
                )
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .flex_col()
                    .gap(px(inset))
                    .when(strip.is_none(), |d| d.pt(px(inset)))
                    .pr(px(inset))
                    .pb(px(inset))
                    .when(!self.sidebar_on, |d| d.pl(px(inset)))
                    .when(flush, |d| d.bg(t.bg))
                    // The activity bar has a line of its own.
                    .when(flush && self.sidebar_on, |d| {
                        d.border_l_1().border_color(t.line)
                    })
                    .when_some(strip, |d, h| d.child(self.top_strip("top-panes", h, cx)))
                    .when_some(self.panel.as_ref(), |d, p| d.child(paper(false).child(p.view())))
                    .when(self.panel.is_none(), |d| {
                        // The first side's share of the width, as its edge was dragged.
                        let share = crate::split::size(PANES.key, 0.5, cx);
                        let sides = self
                            .panes
                            .iter()
                            .zip(bars)
                            .enumerate()
                            .map(|(i, (p, bar))| {
                                // The active one's sheet is edged with the accent,
                                // unless the keyboard is in its terminal, which is edged
                                // instead.
                                let lit = lits[i];
                                let grow = match (n, i) {
                                    (1, _) => 1.,
                                    (_, 0) => share,
                                    _ => 1. - share,
                                };
                                div()
                                    .id(("side", i))
                                    .flex_1()
                                    .map(|mut d| {
                                        d.style().flex_grow = Some(grow);
                                        d
                                    })
                                    .min_w_0()
                                    .h_full()
                                    .flex()
                                    .map(|d| match layout {
                                        Layout::Rail => {
                                            d.flex_row().on_drag_move(crate::split::follow(
                                                RAILS[i.min(1)],
                                            ))
                                        }
                                        Layout::Dock => d.flex_col_reverse(),
                                        Layout::Tiles | Layout::Studio => d.flex_col(),
                                    })
                                    // A tab dropped on another side's body goes last there,
                                    // shown; the side's own tabs stay as they are.
                                    .drag_over::<DraggedTab>(move |s, d, _, cx| {
                                        if d.side == i {
                                            s
                                        } else {
                                            s.bg(gpui::Hsla::from(theme(cx).accent).opacity(0.08))
                                        }
                                    })
                                    .on_drop(cx.listener(
                                        move |this, d: &DraggedTab, window, cx| {
                                            if d.side != i {
                                                let end = this.tabs[i].len();
                                                this.move_tab((d.side, d.i), (i, end), window, cx)
                                            }
                                        },
                                    ))
                                    .children(bar)
                                    .child(
                                        paper(lit)
                                            .debug_selector(move || format!("paper-{i}"))
                                            .child(cached(p)),
                                    )
                                    .into_any_element()
                            });
                        // The gap between the sides is their edge, dragged to share the
                        // width another way.
                        let mut row: Vec<gpui::AnyElement> = vec![];
                        for (i, side) in sides.enumerate() {
                            if i > 0 {
                                let edge = crate::split::edge(&PANES);
                                row.push(match flush {
                                    // A line alone is too thin to hit: it's also over the end
                                    // of the side before it.
                                    true => edge
                                        .w(px(4.))
                                        .ml(px(-3.))
                                        .border_r_1()
                                        .border_color(t.line)
                                        .into_any_element(),
                                    false => edge.into_any_element(),
                                });
                            }
                            row.push(side);
                        }
                        d.child(
                            div()
                                .flex_1()
                                .min_h_0()
                                .flex()
                                .flex_row()
                                .relative()
                                .on_drag_move(crate::split::follow(PANES))
                                .on_drop(crate::split::done)
                                .children(row)
                                // With one pane, a tab dragged to the right edge splits.
                                .when(split_zone, |d| {
                                    d.child(
                                        div()
                                            .id("split-zone")
                                            .absolute()
                                            .top_0()
                                            .bottom_0()
                                            .right_0()
                                            .w(px(96.))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .rounded(crate::theme::size::r12())
                                            .border_2()
                                            .border_color(t.accent)
                                            .bg(gpui::Hsla::from(t.accent).opacity(0.12))
                                            .text_color(t.text)
                                            .child("Split here")
                                            .drag_over::<DraggedTab>(|s, _, _, cx| {
                                                s.bg(gpui::Hsla::from(theme(cx).accent).opacity(0.3))
                                            })
                                            .on_drop(cx.listener(
                                                |this, d: &DraggedTab, window, cx| {
                                                    this.move_tab((d.side, d.i), (1, 0), window, cx)
                                                },
                                            )),
                                    )
                                }),
                        )
                    })
            )
            // Notifications float at the bottom right, under the settings when they're open.
            .child(self.notifications(cx))
            .when_some(
                self.settings.as_ref().map(|s| s.0.clone()),
                |d, settings| {
                    // Settings over a dimmed window; a click on the dimmed part closes it.
                    d.child(
                        div()
                            .id("settings-layer").key_context("OverSettings")
                            .absolute()
                            .inset_0()
                            .occlude()
                            .flex()
                            .items_center()
                            .justify_center()
                            .p_4()
                            .bg(t.veil)
                            .on_mouse_down(
                                gpui::MouseButton::Left,
                                cx.listener(|this, _, window, cx| this.close_settings(window, cx)),
                            )
                            .child(
                                div()
                                    .max_w_full()
                                    .max_h_full()
                                    .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation()
                                    })
                                    .child(settings),
                            ),
                    )
                },
            )
            .when_some(self.palette.as_ref().map(|p| p.0.clone()), |d, pal| {
                d.child(
                    div()
                        .id("palette-layer").key_context("OverPalette")
                        .absolute()
                        .inset_0()
                        .occlude()
                        .flex()
                        .flex_col()
                        .items_center()
                        .pt(px(60.))
                        .px_4()
                        .bg(t.scrim)
                        .on_mouse_down(
                            gpui::MouseButton::Left,
                            cx.listener(|this, _, window, cx| {
                                this.palette = None;
                                this.active_pane().update(cx, |x, cx| x.focus(window, cx));
                                cx.notify();
                            }),
                        )
                        .child(
                            div()
                                .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| {
                                    cx.stop_propagation()
                                })
                                .child(pal),
                        ),
                )
            })
            .when_some(crate::browse::showing(cx), |d, b| {
                // The browse dialog over everything, as the form is.
                d.child(
                    div()
                        .id("browse-layer").key_context("OverBrowse")
                        .absolute()
                        .inset_0()
                        .occlude()
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(t.veil)
                        .child(b),
                )
            })
            .when_some(self.form.as_ref().map(|f| f.0.clone()), |d, form| {
                // The form over a dimmed window; nothing behind it takes clicks meanwhile.
                d.child(
                    div()
                        .id("form-layer").key_context("OverForm")
                        .absolute()
                        .inset_0()
                        .occlude()
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(t.veil)
                        .child(form),
                )
            })
            .when_some(self.db_form.as_ref().map(|f| f.0.clone()), |d, form| {
                d.child(
                    div()
                        .id("db-form-layer").key_context("OverDbForm")
                        .absolute()
                        .inset_0()
                        .occlude()
                        .flex()
                        .items_center()
                        .justify_center()
                        .p_4()
                        .bg(t.veil)
                        .child(form),
                )
            })
            // A question over everything, the form included.
            .children(password)
            .children(naming)
            .children(from_web)
            .children(clashing)
            .children(merging)
            .children(choosing)
            .children(asked)
    }
}

/// The colours for the look chosen in Settings, or the system's.
/// Also sets the sizes for Compact and code, which go with the colours.
pub fn look(p: &Prefs, a: gpui::WindowAppearance) -> Theme {
    crate::theme::size::set_compact(p.compact);
    crate::theme::size::set_code_text(p.code_size);
    match p.look {
        Look::System => Theme::new(a, p.accent),
        Look::Light => Theme::new(gpui::WindowAppearance::Light, p.accent),
        Look::Dark => Theme::new(gpui::WindowAppearance::Dark, p.accent),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_copy_says_where_it_went() {
        use super::{TransferReport, place_words, report_words};
        assert_eq!(
            place_words("pc", "Mac", "/srv/a"),
            ferry_core::platform::shown("/srv/a")
        );
        assert_eq!(place_words("p1", "Pixel", "/"), "Pixel");
        let there = place_words("p1", "Pixel", "/DCIM/Trip");
        let mut done = TransferReport {
            moved: 1,
            ..Default::default()
        };
        let say = |r: TransferReport, moving| report_words(&Ok(r), moving, &there).0;
        assert_eq!(say(done, true), "Moved 1 item to /DCIM/Trip on Pixel.");
        done = TransferReport {
            copied: 3,
            cancelled: true,
            ..Default::default()
        };
        assert_eq!(
            say(done, false),
            "Stopped copying to /DCIM/Trip on Pixel after 3 items."
        );
    }

    /// The folder is the one after "to", not a file's letters before it.
    #[test]
    fn a_notifications_folder_is_found_in_its_words() {
        let to = |words: &str| super::Named {
            words: words.into(),
            ..super::Named::new("pc", "/srv/a")
        };
        let in_words = |w: &str, p: &str| to(p).within(w).map(|r| w[r].to_string());
        let words = "Copying a~b to ~/Trip wasn't finished when Ferry quit.";
        assert_eq!(in_words(words, "~/Trip").as_deref(), Some("~/Trip"));
        assert_eq!(to("~").within("Copying a~b to ~"), Some(15..16));
        assert_eq!(
            in_words("Made x in /srv/a.", "/srv/a").as_deref(),
            Some("/srv/a")
        );
        assert_eq!(
            in_words("Synced x into /DCIM on Pixel: done", "/DCIM on Pixel").as_deref(),
            Some("/DCIM on Pixel")
        );
        assert_eq!(in_words("The disk is full.", "/srv/a"), None);
    }

    /// A row goes where the bar is, between rows: dropped next to itself it stays.
    #[test]
    fn a_row_goes_where_the_bar_is() {
        use super::moved_to;
        let put = |from, at| {
            let mut v = vec!["a", "b", "c", "d"];
            let done = moved_to(&mut v, from, at);
            (done, v.concat())
        };
        assert_eq!(put(0, 2), (true, "bacd".into()));
        assert_eq!(put(0, 4), (true, "bcda".into()));
        assert_eq!(put(3, 0), (true, "dabc".into()));
        assert_eq!(put(2, 1), (true, "acbd".into()));
        assert_eq!(put(1, 1), (false, "abcd".into()));
        assert_eq!(put(1, 2), (false, "abcd".into()));
        assert_eq!(put(1, 5), (false, "abcd".into()));
    }

    /// Disks and phones come in the order dragged to; new ones after, and one away keeps its
    /// place for when it's back.
    #[test]
    fn rows_kept_in_order_come_in_it() {
        use super::{in_order, rows_moved};
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        let keys = s(&["/home", "/Volumes/A", "/Volumes/B"]);
        assert_eq!(in_order(&keys, &[]), [0, 1, 2]);
        assert_eq!(
            in_order(&keys, &s(&["/Volumes/B", "/gone", "/home"])),
            [2, 0, 1]
        );
        let stored = s(&["/Volumes/B", "/gone", "/home"]);
        let shown = s(&["/Volumes/B", "/home", "/Volumes/A"]);
        assert_eq!(
            rows_moved(&shown, &stored, 2, 0).unwrap(),
            s(&["/Volumes/A", "/Volumes/B", "/home", "/gone"])
        );
        assert_eq!(rows_moved(&shown, &stored, 0, 1), None);
    }

    #[test]
    fn a_closed_tab_opens_again_where_it_was() {
        use super::reopen_place;
        // Its place, or the end of a side that has fewer tabs now.
        assert_eq!(reopen_place(0, 2, &[4]), (0, 2));
        assert_eq!(reopen_place(1, 5, &[3, 2]), (1, 2));
        // The second side's last tab: the side comes back.
        assert_eq!(reopen_place(1, 0, &[3]), (1, 0));
        assert_eq!(reopen_place(1, 0, &[]), (0, 0));
    }

    #[test]
    fn inside_is_below_not_at() {
        assert!(super::inside("/Users/a", "/Users/a/b"));
        assert!(super::inside("/", "/Users"));
        assert!(!super::inside("/Users/a", "/Users/a"));
        assert!(!super::inside("/Users/a", "/Users/ab"));
    }

    #[test]
    fn closing_a_tab_behind_keeps_the_shown_one() {
        // Three tabs, the second shown.
        assert_eq!(super::shown_after_close(1, 0, 2), 0);
        assert_eq!(super::shown_after_close(1, 2, 2), 1);
        assert_eq!(super::shown_after_close(1, 1, 2), 1);
        assert_eq!(super::shown_after_close(2, 2, 2), 1);
    }

    #[test]
    fn sections_keep_the_order_chosen() {
        let stored = vec![
            "servers".to_string(),
            "nope".into(),
            "favs".into(),
            "servers".into(),
        ];
        let mut o = super::section_order(&stored);
        // Only on macOS.
        assert_eq!(o.contains(&"tags"), cfg!(target_os = "macos"));
        o.retain(|k| *k != "tags");
        assert_eq!(
            o,
            [
                "servers",
                "favs",
                "workspaces",
                "searches",
                "pc",
                "pairs",
                "devices"
            ]
        );
        // Dropped on a heading below, it goes there and that one moves up; above, it moves down.
        assert_eq!(
            super::moved_section(&o, "servers", "pc"),
            [
                "favs",
                "workspaces",
                "searches",
                "pc",
                "servers",
                "pairs",
                "devices"
            ]
        );
        assert_eq!(
            super::moved_section(&o, "devices", "favs"),
            [
                "servers",
                "devices",
                "favs",
                "workspaces",
                "searches",
                "pc",
                "pairs"
            ]
        );
        assert_eq!(super::moved_section(&o, "gone", "favs"), o);
    }

    use super::{Moved, drop_after, move_between, reorder};

    /// Sides of tab names, and the one shown on each.
    fn sides(t: &[&[&'static str]], on: &[usize]) -> (Vec<Vec<&'static str>>, Vec<usize>) {
        (t.iter().map(|s| s.to_vec()).collect(), on.to_vec())
    }

    #[test]
    fn a_tab_dropped_on_one_to_its_right_takes_its_place() {
        assert!(drop_after(0, 0, 0, 2));
        assert!(!drop_after(0, 2, 0, 0));
        assert!(!drop_after(1, 0, 0, 2));
    }

    #[test]
    fn a_tab_moved_across_is_shown_and_the_side_keeps_its_own() {
        let (mut t, mut on) = sides(&[&["a", "b", "c"], &["x"]], &[1, 0]);
        let m = move_between(&mut t, &mut on, (0, 0), (1, 0));
        assert_eq!(m, Some(Moved::Across { side: 1, tab: 0 }));
        assert_eq!(t, [vec!["b", "c"], vec!["a", "x"]]);
        assert_eq!(on, [0, 0]);
        // Dropped past the end, it goes last.
        let m = move_between(&mut t, &mut on, (0, 1), (1, 9));
        assert_eq!(m, Some(Moved::Across { side: 1, tab: 2 }));
        assert_eq!(t, [vec!["b"], vec!["a", "x", "c"]]);
        assert_eq!((on[0], on[1]), (0, 2));
    }

    #[test]
    fn the_last_tab_moved_out_closes_its_side() {
        let (mut t, mut on) = sides(&[&["a", "b"], &["x"]], &[0, 0]);
        let m = move_between(&mut t, &mut on, (1, 0), (0, 2));
        assert_eq!(m, Some(Moved::Across { side: 0, tab: 2 }));
        assert_eq!(t, [vec!["a", "b", "x"]]);
        assert_eq!(on, [2]);
        // The first side emptied: the other one is the only, and moves up.
        let (mut t, mut on) = sides(&[&["a"], &["x", "y"]], &[0, 1]);
        let m = move_between(&mut t, &mut on, (0, 0), (1, 0));
        assert_eq!(m, Some(Moved::Across { side: 0, tab: 0 }));
        assert_eq!(t, [vec!["a", "x", "y"]]);
        assert_eq!(on, [0]);
    }

    #[test]
    fn a_tab_dragged_to_the_edge_splits_unless_it_is_alone() {
        let (mut t, mut on) = sides(&[&["a", "b", "c"]], &[2]);
        let m = move_between(&mut t, &mut on, (0, 1), (1, 0));
        assert_eq!(m, Some(Moved::Across { side: 1, tab: 0 }));
        assert_eq!(t, [vec!["a", "c"], vec!["b"]]);
        assert_eq!(on, [1, 0]);
        let (mut t, mut on) = sides(&[&["a"]], &[0]);
        assert_eq!(move_between(&mut t, &mut on, (0, 0), (1, 0)), None);
        assert_eq!(t, [vec!["a"]]);
    }

    #[test]
    fn a_tab_moved_along_is_a_reorder_or_nothing() {
        let (mut t, mut on) = sides(&[&["a", "b", "c"]], &[0]);
        assert_eq!(
            move_between(&mut t, &mut on, (0, 0), (0, 3)),
            Some(Moved::Along)
        );
        assert_eq!(t, [vec!["b", "c", "a"]]);
        assert_eq!(on, [2]);
        assert_eq!(move_between(&mut t, &mut on, (0, 2), (0, 3)), None);
        assert_eq!(move_between(&mut t, &mut on, (0, 7), (0, 0)), None);
    }

    #[test]
    fn a_tab_moved_along_keeps_the_shown_one_shown() {
        // Tabs a b c d, b shown: a dropped before d goes to 2, and b is then at 0.
        assert_eq!(reorder(0, 3, 1, 4), (2, 0));
        // The shown tab moved: it's shown where it went.
        assert_eq!(reorder(1, 4, 1, 4), (3, 3));
        // d dropped before a: b moves right.
        assert_eq!(reorder(3, 0, 1, 4), (0, 2));
        // Dropped on itself: nothing moves.
        assert_eq!(reorder(2, 2, 1, 4), (2, 1));
    }
}
