//! The window: the sidebar (the computer's places and disks, phones found and connected), one or
//! two panes, and the transfers running between them. Devices are looked for again every few
//! seconds (`devices::connect::look`, as the Tauri app does when it can't watch USB).

use crate::backups::{BackupsEvent, BackupsView};
use crate::batch::{BatchEvent, BatchView};
use crate::dupes::{DupesEvent, DupesView};
use crate::icons::Icon;
use crate::import::{ImportEvent, ImportView};
use crate::palette::{Choice, Cmd, PaletteEvent, PaletteView};
use crate::pane::{Pane, PaneEvent};
use crate::places::{self, Place};
use crate::scripts::{ScriptsEvent, ScriptsView};
use crate::servers::{FormEvent, ServerForm};
use crate::settings::{prefs, Look, Prefs, SettingsEvent, SettingsView};
use crate::store::{self, Saved, SavedPane, Workspace};
use crate::sync::{Pair, SyncEvent, SyncView};
use crate::theme::{theme, Theme};
use crate::widgets::{icon, icon_button, word_button};
use crate::wifi::{WifiEvent, WifiView};
use ferry_core::device::{basename, dirname};
use ferry_core::devices::connect::{self, Devices, Info};
use ferry_core::servers::conns::{self, Conn, Connected};
use ferry_core::servers::secrets;
use ferry_core::servers::smb::{self, SmbMount};
use ferry_core::state::AppState;
use ferry_core::transfer::{self, Opts, Progress, TransferReport};
use ferry_core::undo::{self, Undo};
use gpui::{
    actions, div, prelude::*, px, Context, Entity, KeyBinding, SharedString, Subscription, Window,
};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Shows sync pair `.0`'s preview (from the palette).
#[derive(Clone, PartialEq, gpui::Action)]
#[action(namespace = ferry, no_json)]
pub struct RunPair(pub usize);

actions!(
    ferry,
    [
        NewTab,
        CloseTab,
        NextTab,
        PrevTab,
        OtherPane,
        Split,
        ToggleSidebar,
        UndoLast,
        FindDupes,
        ImportPhotos,
        CompareMarks,
        SyncOther,
        RunScript,
        OpenPalette,
        OpenSettings,
        OpenBackups,
        OpenHistory,
        OpenWifi,
        LookAgain,
        SaveWorkspace,
        OpenLibrary,
        OpenDatabases,
        OpenSearch
    ]
);

/// Opens named workspace `.0` (from the palette).
#[derive(Clone, PartialEq, gpui::Action)]
#[action(namespace = ferry, no_json)]
pub struct OpenWorkspace(pub usize);

const CONTEXT: &str = "Ferry";

pub fn bind_keys(cx: &mut gpui::App) {
    let c = Some(CONTEXT);
    cx.bind_keys([
        KeyBinding::new("secondary-t", NewTab, c),
        KeyBinding::new("secondary-w", CloseTab, c),
        KeyBinding::new("secondary-shift-]", NextTab, c),
        KeyBinding::new("ctrl-tab", NextTab, c),
        KeyBinding::new("secondary-shift-[", PrevTab, c),
        KeyBinding::new("ctrl-shift-tab", PrevTab, c),
        KeyBinding::new("tab", OtherPane, c),
        KeyBinding::new("secondary-\\", Split, c),
        KeyBinding::new("alt-secondary-s", ToggleSidebar, c),
        KeyBinding::new("secondary-z", UndoLast, c),
        KeyBinding::new("secondary-k", OpenPalette, c),
        KeyBinding::new("secondary-shift-f", OpenSearch, c),
        KeyBinding::new("secondary-shift-p", OpenPalette, c),
        KeyBinding::new("secondary-,", OpenSettings, c),
    ]);
}

/// What an activity bar button does.
type ToolClick = Box<dyn Fn(&mut Ferry, &mut Window, &mut Context<Ferry>)>;

/// The computer's folders kept for the palette.
const RECENT_MAX: usize = 20;

/// How often devices are looked for.
const LOOK_EVERY: Duration = Duration::from_secs(3);

struct Job {
    id: u32,
    doing: String,
    progress: Arc<Mutex<Option<Progress>>>,
    stop: Arc<AtomicBool>,
}

/// How a server connection is doing, while it isn't connected.
enum Server {
    Connecting,
    Failed(String),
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
    window: gpui::AnyWindowHandle,
    active: usize,
    places: Vec<Place>,
    devices: Devices,
    conns: Vec<Info>,
    /// Devices being connected, by their place on USB.
    connecting: HashSet<String>,
    /// Devices connected on their own (Settings > Phones), so each is tried once.
    tried: HashSet<String>,
    /// Said under the sidebar's devices: a connection that failed, a device gone.
    note: Option<(String, bool)>,
    jobs: Vec<Job>,
    next_job: u32,
    clip: Option<Clip>,
    /// The server connections kept (`conns::file()`), and how those not connected are doing.
    servers: Vec<Conn>,
    server_state: HashMap<String, Server>,
    /// The network shares mounted now.
    mounts: Vec<SmbMount>,
    /// The form adding or changing a connection (with the id it changes), when it's open.
    form: Option<(Entity<ServerForm>, Option<String>, Subscription)>,
    /// Favourite folders on the computer, as app paths.
    favs: Vec<String>,
    /// The sidebar is shown (⌥⌘S hides it).
    sidebar_on: bool,
    /// The panel shown in place of the panes, when one is open.
    panel: Option<Panel>,
    /// The actions that can be undone, oldest first: what each was, and how.
    undos: Vec<(String, Undo)>,
    /// The History panel is shown in place of the panes.
    history_on: bool,
    /// Comparing the panes by the files' content too.
    cmp_content: bool,
    /// Search, shown in the sidebar's place while `search_on`; kept, with its results, when
    /// the folders are shown again.
    search: Option<(Entity<crate::search::SearchView>, Subscription)>,
    search_on: bool,
    /// Syncs kept in the sidebar, to run again.
    pairs: Vec<Pair>,
    /// Phones connected over Wi-Fi before, as (name, address), newest first.
    wifi: Vec<(String, String)>,
    /// The Connect over Wi-Fi panel, while it's open.
    wifi_view: Option<gpui::WeakEntity<WifiView>>,
    /// The command palette, over the window while it's open.
    palette: Option<(Entity<PaletteView>, Subscription)>,
    /// The computer's folders shown lately, newest first.
    recent: Vec<String>,
    /// Named workspaces: the panes' tabs, to open again.
    workspaces: Vec<Workspace>,
    /// The name being typed for a new workspace, in the sidebar.
    ws_name: Option<(Entity<crate::text_field::TextField>, Subscription)>,
    _subs: Vec<Subscription>,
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
            cx.set_global(look(&prefs(cx), window.appearance()));
            cx.refresh_windows();
        });
        // The folders left last time, unless one was asked for; those gone since are skipped.
        let there = |p: &SavedPane| ferry_core::platform::native(&p.path).is_dir();
        let mut left: Vec<SavedPane> = if saved.prefs.restore {
            saved.panes.iter().filter(|p| there(p)).cloned().collect()
        } else {
            vec![]
        };
        let start_none = start.is_none();
        if let Some(path) = start {
            match left.first_mut() {
                Some(p) => p.path = path,
                None => left.push(SavedPane {
                    path,
                    thumbs: false,
                    columns: false,
                    preview: false,
                }),
            }
        }
        if left.is_empty() {
            left.push(SavedPane {
                path: places::home(),
                thumbs: false,
                columns: false,
                preview: false,
            });
        }
        left.truncate(2);
        let opened: Vec<Entity<Pane>> = left
            .iter()
            .map(|sp| {
                let sp = sp.clone();
                let st = st.clone();
                cx.new(move |cx| {
                    let mut p = Pane::new(st, sp.path.clone(), cx);
                    p.view = sp.view();
                    p.preview_on = sp.preview;
                    p
                })
            })
            .collect();
        let release = cx.on_release(|this: &mut Ferry, cx| this.remember(cx));
        let (servers, note) = match conns::load(&conns::file()) {
            Ok(list) => (list, None),
            Err(e) => (vec![], Some((e, true))),
        };
        let mut this = Ferry {
            st,
            panes: vec![],
            tabs: vec![],
            tab_on: vec![],
            window: window.window_handle(),
            active: 0,
            places: places::usual(),
            devices: Devices::default(),
            conns: vec![],
            connecting: HashSet::new(),
            tried: HashSet::new(),
            note,
            jobs: vec![],
            next_job: 1,
            clip: None,
            servers,
            server_state: HashMap::new(),
            mounts: vec![],
            form: None,
            favs: saved.favs,
            sidebar_on: true,
            panel: None,
            undos: vec![],
            history_on: false,
            cmp_content: false,
            pairs: saved.pairs.clone(),
            search: None,
            search_on: false,
            wifi: saved.wifi.clone(),
            wifi_view: None,
            palette: None,
            recent: saved.recent.clone(),
            workspaces: saved.workspaces.clone(),
            ws_name: None,
            _subs: vec![appearance, release],
        };
        for p in opened {
            this.add_pane(p, cx);
        }
        // Every tab, when they were kept and no folder was asked for.
        if let Some(w) = saved
            .session
            .clone()
            .filter(|w| saved.prefs.restore && start_none && w.sides.iter().any(|s| s.len() > 1))
        {
            this.apply(w, window, cx);
        }
        this.activate(0, window, cx);
        this.keep_looking(cx);
        this.reconnect_wifi(cx);
        #[cfg(feature = "fsd")]
        this.follow_fsd(cx);
        // The servers are connected again at launch, as the Tauri app does; shares stay as the
        // system has them.
        for c in this.servers.clone() {
            if !c.kind.mounted() {
                this.connect_server(c, false, cx);
            }
        }
        this
    }

    fn watch(&mut self, pane: &Entity<Pane>, cx: &mut Context<Self>) {
        let sub = cx.subscribe(pane, |this, pane, ev: &PaneEvent, cx| {
            this.pane_event(pane, ev, cx)
        });
        self._subs.push(sub);
    }

    /// A new side, showing `pane`.
    fn add_pane(&mut self, pane: Entity<Pane>, cx: &mut Context<Self>) {
        self.watch(&pane, cx);
        self.tabs.push(vec![pane.clone()]);
        self.tab_on.push(0);
        self.panes.push(pane);
    }

    /// Every pane, shown or in a tab behind.
    fn every(&self) -> Vec<Entity<Pane>> {
        self.tabs.iter().flatten().cloned().collect()
    }

    /// Which side `pane` is on.
    fn side_of(&self, pane: &Entity<Pane>) -> Option<usize> {
        self.tabs.iter().position(|t| t.contains(pane))
    }

    /// Shows tab `tab` of side `side`.
    fn show_tab(&mut self, side: usize, tab: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = self.tabs.get(side).and_then(|t| t.get(tab)).cloned() else {
            return;
        };
        self.tab_on[side] = tab;
        self.panes[side] = p;
        self.activate(side, window, cx);
        self.remember(cx);
    }

    /// A new tab beside the shown one, on `path` of `src` (the shown folder, when not given).
    fn open_tab(
        &mut self,
        at: Option<(String, String)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let side = self.active.min(self.panes.len() - 1);
        let (src, path) = at.unwrap_or_else(|| {
            let p = self.panes[side].read(cx);
            (p.src.clone(), p.path.clone())
        });
        let st = self.st.clone();
        let view = self.panes[side].read(cx).view;
        let tab = cx.new(|cx| {
            let mac = src == "mac";
            let start = if mac {
                path.clone()
            } else {
                crate::places::home()
            };
            let mut p = Pane::new(st, start, cx);
            p.view = view;
            if !mac {
                p.go(&src, path, cx);
            }
            p
        });
        self.watch(&tab, cx);
        let at = self.tab_on[side] + 1;
        self.tabs[side].insert(at, tab);
        self.show_tab(side, at, window, cx);
    }

    fn new_tab(&mut self, _: &NewTab, window: &mut Window, cx: &mut Context<Self>) {
        self.open_tab(None, window, cx);
    }

    /// Closes the shown tab; the last tab of the second side closes that side.
    fn close_tab(&mut self, _: &CloseTab, window: &mut Window, cx: &mut Context<Self>) {
        let side = self.active.min(self.panes.len() - 1);
        if self.tabs[side].len() > 1 {
            let on = self.tab_on[side];
            self.tabs[side].remove(on);
            let next = on.min(self.tabs[side].len() - 1);
            self.show_tab(side, next, window, cx);
        } else if self.panes.len() > 1 {
            self.tabs.remove(side);
            self.tab_on.remove(side);
            self.panes.remove(side);
            self.activate(0, window, cx);
            self.remember(cx);
        }
    }

    fn step_tab(&mut self, by: isize, window: &mut Window, cx: &mut Context<Self>) {
        let side = self.active.min(self.panes.len() - 1);
        let n = self.tabs[side].len() as isize;
        if n > 1 {
            let next = (self.tab_on[side] as isize + by).rem_euclid(n) as usize;
            self.show_tab(side, next, window, cx);
        }
    }

    fn next_tab(&mut self, _: &NextTab, window: &mut Window, cx: &mut Context<Self>) {
        self.step_tab(1, window, cx);
    }

    fn prev_tab(&mut self, _: &PrevTab, window: &mut Window, cx: &mut Context<Self>) {
        self.step_tab(-1, window, cx);
    }

    fn other_pane(&mut self, _: &OtherPane, window: &mut Window, cx: &mut Context<Self>) {
        if self.panes.len() > 1 {
            let next = (self.active + 1) % self.panes.len();
            self.activate(next, window, cx);
        }
    }

    /// ⌘Z: takes back the newest action that can be, saying how it went in the active pane.
    fn undo_last(&mut self, _: &UndoLast, _: &mut Window, cx: &mut Context<Self>) {
        match self.undos.len() {
            0 => {
                let pane = self.active_pane();
                pane.update(cx, |p, cx| p.tell("Nothing to undo.".into(), false, cx));
            }
            n => self.undo_at(n - 1, cx),
        }
    }

    /// Takes back action `i` of those that can be.
    fn undo_at(&mut self, i: usize, cx: &mut Context<Self>) {
        let pane = self.active_pane();
        if i >= self.undos.len() {
            return;
        }
        let (what, u) = self.undos.remove(i);
        cx.notify();
        let st = self.st.clone();
        cx.spawn(async move |this, cx| {
            let u2 = u.clone();
            let done = cx
                .background_executor()
                .spawn(async move { undo::run(&st, &u2) })
                .await;
            let _ = this.update(cx, |this, cx| {
                let (words, bad) = match done {
                    Ok(m) => (m, false),
                    Err(e) => (format!("Couldn't undo “{what}”: {e}"), true),
                };
                pane.update(cx, |p, cx| p.tell(words, bad, cx));
                for (src, dir) in u.folders() {
                    for p in this.every() {
                        let (src, dir) = (src.clone(), dir.clone());
                        p.update(cx, |p, cx| {
                            if p.src == src && p.path == dir {
                                p.load(cx);
                            }
                        });
                    }
                }
            });
        })
        .detach();
    }

    fn toggle_sidebar(&mut self, _: &ToggleSidebar, _: &mut Window, cx: &mut Context<Self>) {
        self.sidebar_on = !self.sidebar_on;
        cx.notify();
    }

    fn split(&mut self, _: &Split, window: &mut Window, cx: &mut Context<Self>) {
        self.toggle_split(window, cx);
    }

    /// A side's tabs, when it has more than one: each the folder's name, with Close.
    fn tab_bar(&self, side: usize, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let tabs = self.tabs.get(side)?;
        if tabs.len() < 2 {
            return None;
        }
        let t = theme(cx);
        let on = self.tab_on[side];
        Some(
            div()
                .id(("tabs", side))
                .flex()
                .flex_row()
                .h(px(30.))
                .bg(t.side)
                .border_b_1()
                .border_color(t.line)
                .overflow_x_scroll()
                .children(tabs.iter().enumerate().map(|(i, p)| {
                    let p = p.read(cx);
                    let name: SharedString = match &p.global {
                        Some(q) => format!("Search: {q}").into(),
                        None => crate::pane::folder_name(&p.label, &p.path),
                    };
                    let shown = i == on;
                    div()
                        .id(("tab", side * 1000 + i))
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_1()
                        .pl_3()
                        .pr_1()
                        .max_w(px(200.))
                        .border_r_1()
                        .border_color(t.line)
                        .when(shown, |d| d.bg(t.bg).text_color(t.text))
                        .when(!shown, |d| d.text_color(t.muted).hover(|s| s.bg(t.hover)))
                        .child(div().truncate().child(name))
                        .child(icon_button(
                            SharedString::from(format!("close-tab-{side}-{i}")),
                            Icon::Close,
                            "Close tab",
                            true,
                            t,
                            cx.listener(move |this, _, window, cx| {
                                this.tab_on[side] = i;
                                this.panes[side] = this.tabs[side][i].clone();
                                this.active = side;
                                this.close_tab(&CloseTab, window, cx);
                            }),
                        ))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.show_tab(side, i, window, cx)
                        }))
                }))
                .child(icon_button(
                    SharedString::from(format!("new-tab-{side}")),
                    Icon::Plus,
                    "New tab",
                    true,
                    t,
                    cx.listener(move |this, _, window, cx| {
                        this.active = side;
                        this.open_tab(None, window, cx)
                    }),
                )),
        )
    }

    fn activate(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.active = i;
        for (j, p) in self.panes.iter().enumerate() {
            p.update(cx, |p, cx| {
                p.active = i == j;
                cx.notify();
            });
        }
        if let Some(p) = self.panes.get(i) {
            p.read(cx).focus(window);
        }
        cx.notify();
    }

    fn active_pane(&self) -> Entity<Pane> {
        self.panes[self.active.min(self.panes.len() - 1)].clone()
    }

    /// One pane or two side by side.
    fn toggle_split(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.panes.len() > 1 {
            self.panes.truncate(1);
            self.tabs.truncate(1);
            self.tab_on.truncate(1);
            self.activate(0, window, cx);
        } else {
            let (src, path) = {
                let p = self.active_pane();
                let p = p.read(cx);
                (p.src.clone(), p.path.clone())
            };
            let st = self.st.clone();
            let second = cx.new(|cx| {
                let mut p = Pane::new(st, path.clone(), cx);
                p.go(&src, path, cx);
                p
            });
            self.add_pane(second, cx);
            self.activate(1, window, cx);
        }
    }

    fn pane_event(&mut self, pane: Entity<Pane>, ev: &PaneEvent, cx: &mut Context<Self>) {
        let Some(i) = self.side_of(&pane) else {
            return;
        };
        match ev {
            PaneEvent::Activated => {
                if self.active != i {
                    self.active = i;
                    for (j, p) in self.panes.iter().enumerate() {
                        p.update(cx, |p, cx| {
                            p.active = i == j;
                            cx.notify();
                        });
                    }
                }
            }
            PaneEvent::AddFav(path) => {
                if !self.favs.contains(path) {
                    self.favs.push(path.clone());
                    self.remember(cx);
                    cx.notify();
                }
            }
            PaneEvent::Moved => {
                let (src, path) = {
                    let p = pane.read(cx);
                    (p.src.clone(), p.path.clone())
                };
                if src == "mac" && self.recent.first() != Some(&path) {
                    self.recent.retain(|r| *r != path);
                    self.recent.insert(0, path);
                    self.recent.truncate(RECENT_MAX);
                }
                self.remember(cx)
            }
            PaneEvent::Did(what, u) => self.undos.push((what.clone(), u.clone())),
            PaneEvent::Compare(content) => {
                if let Some(c) = content {
                    self.cmp_content = *c;
                }
                self.compare(cx);
            }
            PaneEvent::CompareStop => self.stop_compare(cx),
            PaneEvent::Drop {
                src,
                paths,
                to_dir,
                moving,
            } => {
                self.transfer_with(
                    src.clone(),
                    paths.clone(),
                    pane.clone(),
                    Some(to_dir.clone()),
                    *moving,
                    false,
                    cx,
                );
            }
            PaneEvent::RenameMany(items, names) => {
                let src = pane.read(cx).src.clone();
                self.open_batch(src, items.clone(), names.clone(), cx);
            }
            PaneEvent::ReplaceOlder(paths) => {
                if let Some(other) = self
                    .panes
                    .iter()
                    .enumerate()
                    .find(|(j, _)| *j != i)
                    .map(|(_, p)| p.clone())
                {
                    let src = pane.read(cx).src.clone();
                    self.transfer_with(src, paths.clone(), other, None, false, true, cx);
                }
            }
            PaneEvent::OpenTab(path) => {
                let src = pane.read(cx).src.clone();
                let to = Some((src, path.clone()));
                // Opening focuses the new tab, which needs the window.
                let (handle, me) = (self.window, cx.entity());
                cx.defer(move |cx| {
                    let _ = handle.update(cx, |_, window, cx| {
                        me.update(cx, |this, cx| this.open_tab(to, window, cx))
                    });
                });
            }
            PaneEvent::Changed { src, dir } => {
                for p in self.every() {
                    if p != pane {
                        let (src, dir) = (src.clone(), dir.clone());
                        p.update(cx, |p, cx| {
                            if p.src == src && p.path == dir {
                                p.load(cx);
                            }
                        });
                    }
                }
            }
            PaneEvent::Clip { paths, moving } => {
                let n = paths.len();
                let src = pane.read(cx).src.clone();
                self.clip = Some(Clip {
                    src,
                    paths: paths.clone(),
                    moving: *moving,
                });
                let words = format!(
                    "{} {n} {}: paste them into a folder.",
                    if *moving { "Cut" } else { "Copied" },
                    if n == 1 { "item" } else { "items" }
                );
                pane.update(cx, |p, cx| p.tell(words, false, cx));
            }
            PaneEvent::Paste => {
                let Some(clip) = self.clip.as_ref() else {
                    pane.update(cx, |p, cx| {
                        p.tell(
                            "Nothing is copied: select files and press Ctrl+C first.".into(),
                            true,
                            cx,
                        )
                    });
                    return;
                };
                let (src, paths, moving) = (clip.src.clone(), clip.paths.clone(), clip.moving);
                if moving {
                    self.clip = None;
                }
                self.transfer(src, paths, pane, moving, cx);
            }
            PaneEvent::ToOther { paths, moving } => {
                let Some(other) = self
                    .panes
                    .iter()
                    .enumerate()
                    .find(|(j, _)| *j != i)
                    .map(|(_, p)| p.clone())
                else {
                    pane.update(cx, |p, cx| {
                        p.tell(
                            "Open a second pane first (the split button, top left), to copy into it.".into(),
                            true,
                            cx,
                        )
                    });
                    return;
                };
                let src = pane.read(cx).src.clone();
                self.transfer(src, paths.clone(), other, *moving, cx);
            }
        }
    }

    /// Copies (or moves) `paths` on `src` into the folder `to` shows, in the background, with
    /// progress under the panes and a Stop button (`ferry_core::transfer::run_transfer`).
    fn transfer(
        &mut self,
        src: String,
        paths: Vec<String>,
        to: Entity<Pane>,
        moving: bool,
        cx: &mut Context<Self>,
    ) {
        self.transfer_with(src, paths, to, None, moving, false, cx)
    }

    /// A copy or move; with `replace`, files already there are written over (backed up first).
    #[allow(clippy::too_many_arguments)]
    fn transfer_with(
        &mut self,
        src: String,
        paths: Vec<String>,
        to: Entity<Pane>,
        into: Option<String>,
        moving: bool,
        replace: bool,
        cx: &mut Context<Self>,
    ) {
        let (to_src, to_dir, to_label) = {
            let t = to.read(cx);
            (
                t.src.clone(),
                into.unwrap_or(t.path.clone()),
                t.label.clone(),
            )
        };
        let devs = (self.st.source(Some(&src)), self.st.source(Some(&to_src)));
        let (a, b) = match devs {
            (Ok(a), Ok(b)) => (a, b),
            (Err(e), _) | (_, Err(e)) => {
                to.update(cx, |p, cx| p.tell(e, true, cx));
                return;
            }
        };
        let same = src == to_src;
        if same && paths.iter().all(|p| dirname(p) == to_dir) {
            to.update(cx, |p, cx| {
                p.tell("They're already in this folder.".into(), true, cx)
            });
            return;
        }
        let id = self.next_job;
        self.next_job += 1;
        let progress = Arc::new(Mutex::new(None));
        let stop = Arc::new(AtomicBool::new(false));
        self.jobs.push(Job {
            id,
            doing: format!(
                "{} to {}",
                if moving { "Moving" } else { "Copying" },
                crate::pane::folder_name(&to_label, &to_dir)
            ),
            progress: progress.clone(),
            stop: stop.clone(),
        });
        let from_dirs: Vec<String> = paths.iter().map(|p| dirname(p)).collect();
        let opts = Opts {
            moving,
            replace,
            verify: prefs(cx).verify,
            ..Opts::default()
        };
        cx.notify();
        let ticking = self.jobs.len() == 1;
        cx.spawn(async move |this, cx| {
            let to_dir2 = to_dir.clone();
            let done = cx
                .background_executor()
                .spawn(async move {
                    transfer::run_transfer(&a, &b, same, id, &paths, &to_dir2, opts, &stop, |p| {
                        if let Ok(mut slot) = progress.lock() {
                            *slot = Some(p);
                        }
                    })
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.jobs.retain(|j| j.id != id);
                if let Ok(r) = &done {
                    let what = report_words(&done, moving).0;
                    if !moving && !r.made.is_empty() {
                        this.undos.push((
                            what,
                            Undo::Copy {
                                to: to_src.clone(),
                                made: r.made.clone(),
                            },
                        ));
                    } else if moving
                        && !r.cancelled
                        && r.skipped.is_empty()
                        && r.already == 0
                        && r.made.len() == from_dirs.len()
                    {
                        // Back only when it went whole into new places: otherwise moving back
                        // would take files that were there before too.
                        let back = r.made.iter().cloned().zip(from_dirs.clone()).collect();
                        this.undos.push((
                            what,
                            Undo::Move {
                                from: src.clone(),
                                to: to_src.clone(),
                                back,
                            },
                        ));
                    }
                }
                let (words, error) = report_words(&done, moving);
                to.update(cx, |p, cx| p.tell(words, error, cx));
                // Both ends changed: the panes that show them list them again.
                for p in &this.every() {
                    p.update(cx, |p, cx| {
                        if (p.src == to_src && p.path == to_dir)
                            || (moving && p.src == src && from_dirs.contains(&p.path))
                        {
                            p.load(cx);
                        }
                    });
                }
                this.recompare(cx);
                cx.notify();
            });
        })
        .detach();
        if ticking {
            Self::tick(cx);
        }
    }

    /// Shows the progress while any transfer runs.
    fn tick(cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| loop {
            cx.background_executor()
                .timer(Duration::from_millis(250))
                .await;
            let more = this
                .update(cx, |this, cx| {
                    cx.notify();
                    !this.jobs.is_empty()
                })
                .unwrap_or(false);
            if !more {
                break;
            }
        })
        .detach();
    }

    /// A pane's device, folder and the device's name.
    fn place_of(p: &Entity<Pane>, cx: &gpui::App) -> (String, String, String) {
        let p = p.read(cx);
        (p.src.clone(), p.path.clone(), p.label.clone())
    }

    /// Panes showing `dir` on `src` list it again.
    fn reload(&self, src: &str, dir: &str, cx: &mut Context<Self>) {
        for p in self.every() {
            p.update(cx, |p, cx| {
                if p.src == src && p.path == dir {
                    p.load(cx);
                }
            });
        }
    }

    fn show_panel(&mut self, view: gpui::AnyView, sub: Subscription, cx: &mut Context<Self>) {
        self.history_on = false;
        self.panel = Some(Panel {
            view,
            tool: "",
            _sub: sub,
        });
        cx.notify();
    }

    /// While the app runs: the computer's folders fsd sees change are listed again in the panes
    /// showing them (all the computer's, when fsd may have left some out).
    #[cfg(feature = "fsd")]
    fn follow_fsd(&mut self, cx: &mut Context<Self>) {
        let (tx, mut rx) = futures::channel::mpsc::unbounded::<Vec<String>>();
        ferry_core::fsd::follow(move |dirs| {
            let _ = tx.unbounded_send(dirs);
        });
        cx.spawn(async move |this, cx| {
            use futures::StreamExt;
            while let Some(dirs) = rx.next().await {
                let alive = this.update(cx, |this, cx| {
                    for p in this.every() {
                        p.update(cx, |p, cx| {
                            if p.src == "mac" && (dirs.is_empty() || dirs.contains(&p.path)) {
                                p.load(cx);
                            }
                        });
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    /// The panes' tabs now, as a workspace called `name`. Only the computer's folders are kept
    /// (a phone or server gets a new id each time): others become the home folder.
    fn snapshot(&self, name: String, cx: &gpui::App) -> Workspace {
        let saved = |p: &Entity<Pane>| {
            let p = p.read(cx);
            SavedPane {
                path: if p.src == "mac" {
                    p.path.clone()
                } else {
                    places::home()
                },
                thumbs: p.view == crate::pane::View::Thumbs,
                columns: p.view == crate::pane::View::Columns,
                preview: p.preview_on,
            }
        };
        Workspace {
            name,
            sides: self
                .tabs
                .iter()
                .map(|t| t.iter().map(saved).collect())
                .collect(),
            on: self.tab_on.clone(),
        }
    }

    /// Opens workspace `w`: its tabs in place of these. Folders gone since are left out.
    fn apply(&mut self, w: Workspace, window: &mut Window, cx: &mut Context<Self>) {
        let there = |p: &SavedPane| ferry_core::platform::native(&p.path).is_dir();
        let mut sides = vec![];
        let mut on = vec![];
        for (i, side) in w.sides.iter().take(2).enumerate() {
            let tabs: Vec<Entity<Pane>> = side
                .iter()
                .filter(|p| there(p))
                .map(|sp| {
                    let (sp, st) = (sp.clone(), self.st.clone());
                    cx.new(move |cx| {
                        let mut p = Pane::new(st, sp.path.clone(), cx);
                        p.view = sp.view();
                        p.preview_on = sp.preview;
                        p
                    })
                })
                .collect();
            if !tabs.is_empty() {
                let at = w.on.get(i).copied().unwrap_or(0).min(tabs.len() - 1);
                on.push(at);
                sides.push(tabs);
            }
        }
        if sides.is_empty() {
            self.active_pane().update(cx, |p, cx| {
                p.tell(
                    "None of that workspace's folders are there any more.".into(),
                    true,
                    cx,
                )
            });
            return;
        }
        for t in sides.iter().flatten() {
            self.watch(t, cx);
        }
        self.panes = sides.iter().zip(&on).map(|(t, &i)| t[i].clone()).collect();
        self.tabs = sides;
        self.tab_on = on;
        self.panel = None;
        self.history_on = false;
        self.activate(0, window, cx);
        self.remember(cx);
        cx.notify();
    }

    /// The field in the sidebar for the new workspace's name.
    fn ask_workspace_name(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let f = cx.new(|cx| {
            let mut f = crate::text_field::TextField::new("", 0..0, cx);
            f.set_hint("The workspace's name");
            f
        });
        let sub = cx.subscribe_in(
            &f,
            window,
            |this, _, ev: &crate::text_field::FieldEvent, window, cx| match ev {
                crate::text_field::FieldEvent::Submit(name) => {
                    let name = name.trim().to_string();
                    this.ws_name = None;
                    if !name.is_empty() {
                        let w = this.snapshot(name.clone(), cx);
                        this.workspaces.retain(|x| x.name != name);
                        this.workspaces.push(w);
                        this.remember(cx);
                    }
                    this.active_pane().read(cx).focus(window);
                    cx.notify();
                }
                crate::text_field::FieldEvent::Cancel => {
                    this.ws_name = None;
                    this.active_pane().read(cx).focus(window);
                    cx.notify();
                }
                crate::text_field::FieldEvent::Changed(_) => {}
            },
        );
        window.focus(&gpui::Focusable::focus_handle(f.read(cx), cx));
        self.sidebar_on = true;
        self.ws_name = Some((f, sub));
        cx.notify();
    }

    /// Looks for devices and disks again now.
    fn look_again(&mut self, cx: &mut Context<Self>) {
        let st = self.st.clone();
        cx.spawn(async move |this, cx| {
            let found = cx
                .background_executor()
                .spawn(async move { (connect::look(&st), connect::connections(&st)) })
                .await;
            let _ = this.update(cx, |this, cx| this.found(found.0, found.1, cx));
        })
        .detach();
    }

    /// What the palette offers: the actions, then the places to go.
    fn choices(&self, cx: &mut Context<Self>) -> Vec<Choice> {
        use crate::pane as p;
        let k = crate::pane::keys;
        let act = |group: &'static str,
                   label: &str,
                   keys: &'static str,
                   a: Box<dyn gpui::Action>| Choice {
            group,
            label: label.to_string(),
            keys,
            cmd: Cmd::Act(a),
        };
        let mut out = vec![
            act("Here", "Open", k("↩", "Enter"), Box::new(p::Open)),
            act("Here", "Rename…", "F2", Box::new(p::Rename)),
            act(
                "Here",
                "New folder…",
                k("⇧⌘N", "Ctrl+Shift+N"),
                Box::new(p::NewFolder),
            ),
            act("Here", "Delete…", k("⌘⌫", "Delete"), Box::new(p::Delete)),
            act(
                "Here",
                "Delete permanently…",
                k("⇧⌫", "Shift+Delete"),
                Box::new(p::DeleteForever),
            ),
            act("Here", "Copy", k("⌘C", "Ctrl+C"), Box::new(p::Copy)),
            act("Here", "Cut", k("⌘X", "Ctrl+X"), Box::new(p::Cut)),
            act("Here", "Paste", k("⌘V", "Ctrl+V"), Box::new(p::Paste)),
            act(
                "Here",
                "Copy to the other pane",
                "F5",
                Box::new(p::CopyToOther),
            ),
            act(
                "Here",
                "Move to the other pane",
                "F6",
                Box::new(p::MoveToOther),
            ),
            act(
                "Here",
                "Select all",
                k("⌘A", "Ctrl+A"),
                Box::new(p::SelectAll),
            ),
            act("Here", "Edit as text", "", Box::new(p::EditText)),
            act("Here", "Open in a new tab", "", Box::new(p::OpenInTab)),
            act("Here", "Add to Favourites", "", Box::new(p::AddFav)),
            act("Here", "List again", "", Box::new(p::Refresh)),
            act(
                "Here",
                "Filter or search",
                k("⌘F", "Ctrl+F"),
                Box::new(p::Find),
            ),
            act(
                "Here",
                "Type a path",
                k("⌘L", "Ctrl+L"),
                Box::new(p::TypePath),
            ),
            act(
                "Here",
                "Show or hide hidden files",
                k("⌘.", "Ctrl+."),
                Box::new(p::ToggleHidden),
            ),
            act(
                "Here",
                "Show or hide the preview",
                "Space",
                Box::new(p::TogglePreview),
            ),
            act(
                "Here",
                "Next view (list, thumbnails, columns)",
                k("⌘2", "Ctrl+2"),
                Box::new(p::ToggleView),
            ),
            act("Here", "Terminal", "Ctrl+`", Box::new(p::ToggleTerminal)),
            act("Here", "Go up a folder", k("⌘↑", "Alt+Up"), Box::new(p::Up)),
            act("Here", "Back", k("⌘[", "Alt+Left"), Box::new(p::Back)),
            act(
                "Here",
                "Forward",
                k("⌘]", "Alt+Right"),
                Box::new(p::Forward),
            ),
            act("Here", "Find duplicates…", "", Box::new(FindDupes)),
            act(
                "Here",
                "Compare with the other pane",
                "",
                Box::new(CompareMarks),
            ),
            act("Here", "Sync to the other pane…", "", Box::new(SyncOther)),
            act("Here", "Run script…", "", Box::new(RunScript)),
            act(
                "Here",
                "Import photos from here…",
                "",
                Box::new(ImportPhotos),
            ),
            act("App", "Undo", k("⌘Z", "Ctrl+Z"), Box::new(UndoLast)),
            act("App", "History", "", Box::new(OpenHistory)),
            act("App", "Backups", "", Box::new(OpenBackups)),
            act("App", "Settings", k("⌘,", "Ctrl+,"), Box::new(OpenSettings)),
            act("App", "Connect over Wi-Fi…", "", Box::new(OpenWifi)),
            act("App", "Look for devices again", "", Box::new(LookAgain)),
            act("App", "Connect to a database…", "", Box::new(OpenDatabases)),
            act(
                "App",
                "Search this computer (fsd)",
                k("⇧⌘F", "Ctrl+Shift+F"),
                Box::new(OpenSearch),
            ),
            act("App", "New tab", k("⌘T", "Ctrl+T"), Box::new(NewTab)),
            act("App", "Close tab", k("⌘W", "Ctrl+W"), Box::new(CloseTab)),
            act(
                "App",
                "One pane or two",
                k("⌘\\", "Ctrl+\\"),
                Box::new(Split),
            ),
            act("App", "The other pane", "Tab", Box::new(OtherPane)),
            act(
                "App",
                "Show or hide the sidebar",
                k("⌥⌘S", "Ctrl+Alt+S"),
                Box::new(ToggleSidebar),
            ),
        ];
        let here = {
            let p = self.active_pane();
            let p = p.read(cx);
            (p.src.clone(), p.path.clone())
        };
        let mut seen: HashSet<(String, String)> = HashSet::from([here]);
        let mut go =
            |out: &mut Vec<Choice>, group: &'static str, src: &str, path: &str, label: String| {
                if seen.insert((src.to_string(), path.to_string())) {
                    out.push(Choice {
                        group,
                        label,
                        keys: "",
                        cmd: Cmd::Go(src.to_string(), path.to_string()),
                    });
                }
            };
        let name = |path: &str| match basename(path) {
            "" => path.to_string(),
            n => n.to_string(),
        };
        let pc = ferry_core::platform::COMPUTER;
        for f in &self.favs {
            go(
                &mut out,
                "Favourite",
                "mac",
                f,
                format!("{} on {pc}", name(f)),
            );
        }
        for pl in &self.places {
            go(
                &mut out,
                "Place",
                "mac",
                &pl.path,
                format!("{} on {pc}", pl.name),
            );
        }
        for (n, path) in &self.devices.drives {
            go(&mut out, "Disk", "mac", path, n.clone());
        }
        for c in &self.conns {
            go(
                &mut out,
                "Device",
                &c.id,
                "/",
                format!("All of {}", c.label),
            );
            for (q, path) in &c.quick_dirs {
                go(
                    &mut out,
                    "Device",
                    &c.id,
                    path,
                    format!("{q} on {}", c.label),
                );
            }
        }
        for r in &self.recent {
            go(&mut out, "Recent", "mac", r, format!("{} ({r})", name(r)));
        }
        for (i, w) in self.workspaces.iter().enumerate() {
            out.push(Choice {
                group: "Workspace",
                label: w.name.clone(),
                keys: "",
                cmd: Cmd::Act(Box::new(OpenWorkspace(i))),
            });
        }
        out.push(Choice {
            group: "App",
            label: "Save these tabs as a workspace…".into(),
            keys: "",
            cmd: Cmd::Act(Box::new(SaveWorkspace)),
        });
        for (i, pair) in self.pairs.iter().enumerate() {
            out.push(Choice {
                group: "Sync pair",
                label: format!("{} → {}", name(&pair.from_dir), name(&pair.to_dir)),
                keys: "",
                cmd: Cmd::Act(Box::new(RunPair(i))),
            });
        }
        out
    }

    /// ⌘K: the command palette, over the window.
    fn open_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let all = self.choices(cx);
        let v = cx.new(|cx| PaletteView::new(all, window, cx));
        let sub = cx.subscribe_in(&v, window, |this, _, ev: &PaletteEvent, window, cx| {
            this.palette = None;
            let pane = this.active_pane();
            pane.read(cx).focus(window);
            match ev {
                PaletteEvent::Close => {}
                PaletteEvent::Run(Cmd::Act(a)) => {
                    let a = a.boxed_clone();
                    // Once the pane has the keyboard, so the action goes to it.
                    window.defer(cx, move |window, cx| window.dispatch_action(a, cx));
                }
                PaletteEvent::Run(Cmd::Go(src, path)) => {
                    pane.update(cx, |p, cx| p.go(src, path.clone(), cx))
                }
                PaletteEvent::Run(Cmd::Show(path)) => {
                    pane.update(cx, |p, cx| p.show_file("mac", path.clone(), cx))
                }
            }
            cx.notify();
        });
        self.palette = Some((v, sub));
        cx.notify();
    }

    /// Renaming several items at once.
    fn open_batch(
        &mut self,
        src: String,
        items: Vec<ferry_core::device::Entry>,
        names: Vec<String>,
        cx: &mut Context<Self>,
    ) {
        let dev = match self.st.source(Some(&src)) {
            Ok(d) => d,
            Err(e) => {
                self.active_pane().update(cx, |p, cx| p.tell(e, true, cx));
                return;
            }
        };
        let v = cx.new(|cx| BatchView::new(src, dev, items, names, cx));
        let sub = cx.subscribe(&v, |this, _, ev: &BatchEvent, cx| match ev {
            BatchEvent::Close => {
                this.panel = None;
                cx.notify();
            }
            BatchEvent::Done {
                src,
                dir,
                what,
                undo,
                error,
            } => {
                this.panel = None;
                if let Some(u) = undo {
                    this.undos.push((what.clone(), u.clone()));
                }
                this.reload(src, dir, cx);
                let (words, bad) = match error {
                    None => (format!("{what}."), false),
                    Some(e) => (format!("{what}, then: {e}"), true),
                };
                this.active_pane()
                    .update(cx, |p, cx| p.tell(words, bad, cx));
                cx.notify();
            }
        });
        self.show_panel(v.into(), sub, cx);
    }

    /// Marks the panel just opened as the activity bar's `tool`.
    fn tool(&mut self, tool: &'static str) {
        if let Some(p) = &mut self.panel {
            p.tool = tool;
        }
    }

    /// The activity bar's tool shown now: a panel's, History, or the files.
    fn tool_on(&self) -> &'static str {
        match (&self.panel, self.history_on) {
            (Some(p), _) if !p.tool.is_empty() => p.tool,
            (_, true) => "history",
            _ if self.search_on && self.sidebar_on => "search",
            _ => "files",
        }
    }

    /// Search: anywhere on the computer, with fsd, in the sidebar's place. Again: the folders.
    fn open_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.search_on && self.sidebar_on {
            self.search_on = false;
            cx.notify();
            return;
        }
        if self.search.is_none() {
            let v = cx.new(crate::search::SearchView::new);
            let sub = cx.subscribe_in(
                &v,
                window,
                |this, _, ev: &crate::search::SearchEvent, window, cx| {
                    use crate::search::SearchEvent as E;
                    match ev {
                        E::Close => {
                            this.search_on = false;
                            this.active_pane().read(cx).focus(window);
                        }
                        E::Show { path, dir } => {
                            this.panel = None;
                            this.history_on = false;
                            let pane = this.active_pane();
                            let (path, dir) = (path.clone(), *dir);
                            pane.update(cx, |p, cx| {
                                if dir {
                                    p.go("mac", path, cx)
                                } else {
                                    p.show_file("mac", path, cx)
                                }
                            });
                        }
                        E::OpenTab {
                            query,
                            found,
                            complete,
                        } => {
                            this.panel = None;
                            this.history_on = false;
                            this.open_tab(Some(("mac".into(), places::home())), window, cx);
                            let pane = this.active_pane();
                            let (q, f, c) = (query.clone(), found.clone(), *complete);
                            pane.update(cx, |p, cx| p.show_found(q, f, c, cx));
                        }
                    }
                    cx.notify();
                },
            );
            self.search = Some((v, sub));
        }
        if let Some((v, _)) = &self.search {
            v.update(cx, |v, cx| v.focus_field(cx));
        }
        self.search_on = true;
        self.sidebar_on = true;
        cx.notify();
    }

    /// The bar down the window's left edge, as in the Tauri app (and VS Code): the files (again
    /// to show or hide the sidebar), Search, Databases and the commands at the top; backups,
    /// history and settings at the bottom.
    fn activity_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let on = self.tool_on();
        let button = |id: &'static str,
                      i: Icon,
                      tip: String,
                      pressed: bool,
                      f: ToolClick,
                      cx: &mut Context<Self>| {
            let tip: SharedString = tip.into();
            div()
                .id(id)
                .size(px(36.))
                .flex()
                .items_center()
                .justify_center()
                .rounded_md()
                .when(pressed, |d| d.bg(t.selected))
                .hover(|s| s.bg(t.hover))
                .border_l_2()
                .border_color(if pressed { t.accent } else { t.side })
                .child(
                    gpui::svg()
                        .path(i.path())
                        .size(px(18.))
                        .text_color(if pressed { t.text } else { t.muted }),
                )
                .tooltip(move |_, cx| crate::widgets::Tip::view(tip.clone(), cx))
                .on_click(cx.listener(move |this, _, window, cx| f(this, window, cx)))
        };
        let k = crate::pane::keys;
        div()
            .w(px(44.))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .items_center()
            .gap_1()
            .py_2()
            .bg(t.side)
            .border_r_1()
            .border_color(t.line)
            .child(button(
                "act-files",
                Icon::Folder,
                if on == "files" {
                    format!(
                        "{} the sidebar ({})",
                        if self.sidebar_on { "Hide" } else { "Show" },
                        k("⌥⌘S", "Ctrl+Alt+S")
                    )
                } else {
                    "Files".into()
                },
                on == "files",
                Box::new(|this, _, cx| {
                    if this.tool_on() == "files" {
                        this.sidebar_on = !this.sidebar_on;
                    } else {
                        this.sidebar_on = true;
                    }
                    this.search_on = false;
                    this.panel = None;
                    this.history_on = false;
                    cx.notify();
                }),
                cx,
            ))
            .child(button(
                "act-search",
                Icon::Search,
                format!(
                    "Search this computer with fsd ({})",
                    k("⇧⌘F", "Ctrl+Shift+F")
                ),
                on == "search",
                Box::new(|this, window, cx| this.open_search(window, cx)),
                cx,
            ))
            .child(button(
                "act-db",
                Icon::Database,
                "Databases: connect to a database".into(),
                on == "databases",
                Box::new(|this, _, cx| this.open_databases(cx)),
                cx,
            ))
            .child(button(
                "act-palette",
                Icon::Terminal,
                format!("Commands and places ({})", k("⌘K", "Ctrl+K")),
                false,
                Box::new(|this, window, cx| this.open_palette(window, cx)),
                cx,
            ))
            .child(div().flex_1())
            .child(button(
                "act-backups",
                Icon::Restore,
                "Backups: files kept before they were replaced or deleted".into(),
                on == "backups",
                Box::new(|this, _, cx| this.open_backups(cx)),
                cx,
            ))
            .child(button(
                "act-history",
                Icon::History,
                "History: undo a rename, new folder, delete, copy or move".into(),
                on == "history",
                Box::new(|this, _, cx| {
                    this.panel = None;
                    this.history_on = !this.history_on;
                    cx.notify();
                }),
                cx,
            ))
            .child(button(
                "act-settings",
                Icon::Settings,
                format!("Settings ({})", k("⌘,", "Ctrl+,")),
                on == "settings",
                Box::new(|this, _, cx| this.open_settings(cx)),
                cx,
            ))
    }

    /// Connect to a database server; what's opened shows in the active pane.
    fn open_databases(&mut self, cx: &mut Context<Self>) {
        let saved = prefs(cx).db_conns;
        let mac = self.st.mac.clone();
        let v = cx.new(|cx| crate::db::connect::ConnectView::new(mac, saved, cx));
        let sub = cx.subscribe(&v, |this, _, ev: &crate::db::connect::ConnectEvent, cx| {
            use crate::db::connect::ConnectEvent as E;
            match ev {
                E::Close => {
                    this.panel = None;
                    cx.notify();
                }
                E::Kept(list) => {
                    let mut p = prefs(cx);
                    p.db_conns = list.clone();
                    cx.set_global(p);
                    this.remember(cx);
                }
                E::Opened {
                    session,
                    allow,
                    title,
                } => {
                    this.panel = None;
                    let pane = this.active_pane();
                    let (s, a, t) = (session.clone(), *allow, title.clone());
                    pane.update(cx, |p, cx| p.open_db_session(s, a, t, cx));
                    cx.notify();
                }
            }
        });
        self.show_panel(v.into(), sub, cx);
        self.tool("databases");
    }

    /// The Library: the books under the active pane's folder.
    fn open_library(&mut self, cx: &mut Context<Self>) {
        let act = self.active_pane();
        let (src, dir, hidden) = {
            let p = act.read(cx);
            (p.src.clone(), p.path.clone(), p.hidden())
        };
        let dev = match self.st.source(Some(&src)) {
            Ok(d) => d,
            Err(e) => {
                act.update(cx, |p, cx| p.tell(e, true, cx));
                return;
            }
        };
        let s2 = src.clone();
        let v = cx.new(|cx| crate::books::LibraryView::new(src, dev, dir, hidden, cx));
        let sub = cx.subscribe(
            &v,
            move |this, _, ev: &crate::books::LibraryEvent, cx| match ev {
                crate::books::LibraryEvent::Close => {
                    this.panel = None;
                    cx.notify();
                }
                crate::books::LibraryEvent::Open(e) => {
                    this.panel = None;
                    let pane = this.active_pane();
                    let (src, path) = (s2.clone(), e.path.clone());
                    pane.update(cx, |p, cx| {
                        p.go(&src, ferry_core::device::dirname(&path), cx);
                        p.open_book(path, cx);
                    });
                    cx.notify();
                }
                crate::books::LibraryEvent::Changed(dir) => this.reload(&s2, dir, cx),
            },
        );
        self.show_panel(v.into(), sub, cx);
    }

    /// Run script, on what's picked in the active pane.
    fn open_scripts(&mut self, cx: &mut Context<Self>) {
        let act = self.active_pane();
        let (src, dir, items) = {
            let p = act.read(cx);
            (p.src.clone(), p.path.clone(), p.chosen_paths())
        };
        let dev = match self.st.source(Some(&src)) {
            Ok(d) => d,
            Err(e) => {
                act.update(cx, |p, cx| p.tell(e, true, cx));
                return;
            }
        };
        let places = prefs(cx).script_places;
        let v = cx.new(|cx| ScriptsView::new(src, dev, dir, items, places, cx));
        let sub = cx.subscribe(&v, |this, _, ev: &ScriptsEvent, cx| match ev {
            ScriptsEvent::Close => {
                this.panel = None;
                cx.notify();
            }
            ScriptsEvent::Edit(path) => {
                this.panel = None;
                let pane = this.active_pane();
                pane.update(cx, |p, cx| p.edit_file(path.clone(), cx));
                cx.notify();
            }
            ScriptsEvent::Changed { src, dir } => {
                for p in this.every() {
                    p.update(cx, |p, cx| {
                        let root = dir.trim_end_matches('/');
                        if p.src == *src
                            && (p.path == *dir || p.path.starts_with(&format!("{root}/")))
                        {
                            p.load(cx);
                        }
                    });
                }
            }
            ScriptsEvent::Places(places) => {
                let mut p = prefs(cx);
                p.script_places = places.clone();
                cx.set_global(p);
                this.remember(cx);
            }
        });
        self.show_panel(v.into(), sub, cx);
    }

    /// Find duplicates, in the active pane's folder and the other pane's.
    fn open_dupes(&mut self, cx: &mut Context<Self>) {
        let act = self.active_pane();
        let mut folders = vec![Self::place_of(&act, cx)];
        for p in &self.panes {
            let pl = Self::place_of(p, cx);
            if !folders.iter().any(|f| f.0 == pl.0 && f.1 == pl.1) {
                folders.push(pl);
            }
        }
        let hidden = act.read(cx).hidden();
        let st = self.st.clone();
        let v = cx.new(|_| DupesView::new(st, folders, hidden));
        let sub = cx.subscribe(&v, |this, _, ev: &DupesEvent, cx| match ev {
            DupesEvent::Close => {
                this.panel = None;
                cx.notify();
            }
            DupesEvent::Show { src, path } => {
                this.panel = None;
                let pane = this.active_pane();
                pane.update(cx, |p, cx| p.show_file(src, path.clone(), cx));
                cx.notify();
            }
            DupesEvent::Changed { src, dir } => this.reload(src, dir, cx),
            DupesEvent::Did(what, u) => this.undos.push((what.clone(), u.clone())),
        });
        self.show_panel(v.into(), sub, cx);
    }

    /// Import photos from the active pane's folder into the other pane's, or Pictures.
    fn open_import(&mut self, cx: &mut Context<Self>) {
        let act = self.active_pane();
        let from = Self::place_of(&act, cx);
        let mut targets = vec![];
        for p in &self.panes {
            let pl = Self::place_of(p, cx);
            if !(pl.0 == from.0 && pl.1 == from.1) && !targets.contains(&pl) {
                targets.push(pl);
            }
        }
        let pics = (
            "mac".to_string(),
            ferry_core::device::join(&places::home(), "Pictures"),
            self.st.mac.label(),
        );
        if !targets
            .iter()
            .any(|t: &(String, String, String)| t.0 == pics.0 && t.1 == pics.1)
            && !(pics.0 == from.0 && pics.1 == from.1)
        {
            targets.push(pics);
        }
        let pattern = prefs(cx).import_pattern;
        let v = cx.new(|_| ImportView::new(from, targets, &pattern));
        let sub = cx.subscribe(&v, |this, _, ev: &ImportEvent, cx| match ev {
            ImportEvent::Close => {
                this.panel = None;
                cx.notify();
            }
            ImportEvent::Start {
                from,
                to,
                pattern,
                moving,
            } => {
                this.panel = None;
                let mut p = prefs(cx);
                p.import_pattern = pattern.to_string();
                cx.set_global(p);
                this.remember(cx);
                this.import(from.clone(), to.clone(), pattern, *moving, cx);
            }
        });
        self.show_panel(v.into(), sub, cx);
    }

    /// Runs an import as a transfer, telling the active pane how it went.
    fn import(
        &mut self,
        from: (String, String, String),
        to: (String, String, String),
        pattern: &'static str,
        moving: bool,
        cx: &mut Context<Self>,
    ) {
        let tell = self.active_pane();
        let devs = (self.st.source(Some(&from.0)), self.st.source(Some(&to.0)));
        let (a, b) = match devs {
            (Ok(a), Ok(b)) => (a, b),
            (Err(e), _) | (_, Err(e)) => {
                tell.update(cx, |p, cx| p.tell(e, true, cx));
                return;
            }
        };
        if let Err(e) = transfer::refuse_nested(from.0 == to.0, &from.1, &to.1) {
            tell.update(cx, |p, cx| p.tell(e, true, cx));
            return;
        }
        let id = self.next_job;
        self.next_job += 1;
        let progress = Arc::new(Mutex::new(None));
        let stop = Arc::new(AtomicBool::new(false));
        self.jobs.push(Job {
            id,
            doing: format!(
                "Importing photos into {}",
                crate::pane::folder_name(&to.2, &to.1)
            ),
            progress: progress.clone(),
            stop: stop.clone(),
        });
        let opts = Opts {
            moving,
            verify: prefs(cx).verify,
            ..Opts::default()
        };
        let hidden = tell.read(cx).hidden();
        cx.notify();
        let ticking = self.jobs.len() == 1;
        cx.spawn(async move |this, cx| {
            let (f, t) = (from.1.clone(), to.1.clone());
            let done = cx
                .background_executor()
                .spawn(async move {
                    ferry_core::import::run_import(
                        &a,
                        &b,
                        &f,
                        &t,
                        pattern,
                        hidden,
                        id,
                        opts,
                        &stop,
                        |p| {
                            if let Ok(mut slot) = progress.lock() {
                                *slot = Some(p);
                            }
                        },
                    )
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.jobs.retain(|j| j.id != id);
                let (words, error) = match &done {
                    Err(e) => (e.clone(), true),
                    Ok(r) => {
                        let n = r.copied + r.moved;
                        let mut w = format!(
                            "{} {n} {} into {}.",
                            if moving {
                                "Imported and removed"
                            } else {
                                "Imported"
                            },
                            files(n),
                            to.1
                        );
                        if r.cancelled {
                            w = format!("Stopped. {w}");
                        }
                        if r.already > 0 {
                            w += &format!(
                                " {} already there from before{}.",
                                r.already,
                                if moving {
                                    "; their originals were kept"
                                } else {
                                    ""
                                }
                            );
                        }
                        if !r.skipped.is_empty() {
                            w += &format!(" {} skipped.", r.skipped.len());
                        }
                        (w, !r.skipped.is_empty())
                    }
                };
                tell.update(cx, |p, cx| p.tell(words, error, cx));
                // New dated folders under the target, and the originals gone when moving.
                for p in &this.every() {
                    p.update(cx, |p, cx| {
                        let under = |root: &str| {
                            let root = root.trim_end_matches('/');
                            p.path == root || p.path.starts_with(&format!("{root}/"))
                        };
                        if (p.src == to.0 && under(&to.1))
                            || (moving && p.src == from.0 && under(&from.1))
                        {
                            p.load(cx);
                        }
                    });
                }
                cx.notify();
            });
        })
        .detach();
        if ticking {
            Self::tick(cx);
        }
    }

    /// The first two panes, when there are two.
    fn pair_of_panes(&self) -> Option<(Entity<Pane>, Entity<Pane>)> {
        match self.panes.as_slice() {
            [a, b, ..] => Some((a.clone(), b.clone())),
            _ => None,
        }
    }

    /// Marks both panes' items against each other (again, if they were already).
    fn compare(&mut self, cx: &mut Context<Self>) {
        let Some((pa, pb)) = self.pair_of_panes() else {
            let pane = self.active_pane();
            pane.update(cx, |p, cx| {
                p.tell(
                    "Open a second pane first (the split button, top left), to compare with it."
                        .into(),
                    true,
                    cx,
                )
            });
            return;
        };
        let (a, b) = (Self::place_of(&pa, cx), Self::place_of(&pb, cx));
        let devs = (self.st.source(Some(&a.0)), self.st.source(Some(&b.0)));
        let (da, db) = match devs {
            (Ok(x), Ok(y)) => (x, y),
            (Err(e), _) | (_, Err(e)) => {
                pa.update(cx, |p, cx| p.tell(e, true, cx));
                return;
            }
        };
        if let Err(e) = transfer::refuse_nested(a.0 == b.0, &a.1, &b.1) {
            self.active_pane().update(cx, |p, cx| p.tell(e, true, cx));
            return;
        }
        let hidden = pa.read(cx).hidden();
        let content = self.cmp_content;
        cx.spawn(async move |_, cx| {
            let (ad, bd) = (a.1.clone(), b.1.clone());
            let done = cx
                .background_executor()
                .spawn(async move { transfer::mark_dirs(&da, &ad, &db, &bd, hidden, content) })
                .await;
            // Not if either pane went elsewhere meanwhile.
            let here = |p: &Entity<Pane>, at: &(String, String, String), cx: &gpui::AsyncApp| {
                p.read_with(cx, |p, _| p.src == at.0 && p.path == at.1)
                    .unwrap_or(false)
            };
            if !here(&pa, &a, cx) || !here(&pb, &b, cx) {
                return;
            }
            match done {
                Ok(m) => {
                    let _ = pa.update(cx, |p, cx| p.set_marks(Some(m.a), content, cx));
                    let _ = pb.update(cx, |p, cx| p.set_marks(Some(m.b), content, cx));
                }
                Err(e) => {
                    let _ = pa.update(cx, |p, cx| p.tell(e, true, cx));
                }
            }
        })
        .detach();
    }

    fn stop_compare(&mut self, cx: &mut Context<Self>) {
        for p in self.every() {
            p.update(cx, |p, cx| {
                if p.comparing() {
                    p.set_marks(None, false, cx)
                }
            });
        }
    }

    /// Compares again when the panes are being compared: after files went across.
    fn recompare(&mut self, cx: &mut Context<Self>) {
        if self.panes.iter().any(|p| p.read(cx).comparing()) {
            self.compare(cx);
        }
    }

    /// A device as a sync pair keeps it: "mac", or its kind and name.
    fn place_key(&self, src: &str) -> String {
        if src == "mac" {
            return "mac".into();
        }
        self.st
            .source(Some(src))
            .map(|d| format!("{}:{}", d.kind(), d.label()))
            .unwrap_or_default()
    }

    /// The connected device a sync pair names, by its id.
    fn src_for(&self, key: &str) -> Option<(String, String)> {
        if key == "mac" {
            return Some(("mac".into(), self.st.mac.label()));
        }
        self.st
            .devs()
            .iter()
            .find(|(_, c)| format!("{}:{}", c.dev.kind(), c.dev.label()) == key)
            .map(|(id, c)| (id.clone(), c.dev.label()))
    }

    /// Sync the active pane's folder into the other pane's.
    fn sync_to_other(&mut self, cx: &mut Context<Self>) {
        let Some(other) = self
            .panes
            .iter()
            .enumerate()
            .find(|(j, _)| *j != self.active)
            .map(|(_, p)| p.clone())
        else {
            let pane = self.active_pane();
            pane.update(cx, |p, cx| {
                p.tell(
                    "Open a second pane first (the split button, top left), to sync into it."
                        .into(),
                    true,
                    cx,
                )
            });
            return;
        };
        let from = Self::place_of(&self.active_pane(), cx);
        let to = Self::place_of(&other, cx);
        self.preview_sync(from, to, "copy", cx);
    }

    /// Runs a saved pair's preview.
    fn open_pair(&mut self, pair: Pair, cx: &mut Context<Self>) {
        match (self.src_for(&pair.from), self.src_for(&pair.to)) {
            (Some((a, al)), Some((b, bl))) => {
                self.preview_sync((a, pair.from_dir, al), (b, pair.to_dir, bl), &pair.mode, cx)
            }
            _ => {
                let pane = self.active_pane();
                pane.update(cx, |p, cx| {
                    p.tell(
                        "Connect both devices of this sync pair first.".into(),
                        true,
                        cx,
                    )
                });
            }
        }
    }

    /// Compares `from` with `to` and shows what syncing would do, to confirm.
    fn preview_sync(
        &mut self,
        from: (String, String, String),
        to: (String, String, String),
        mode: &str,
        cx: &mut Context<Self>,
    ) {
        let tell = self.active_pane();
        let devs = (self.st.source(Some(&from.0)), self.st.source(Some(&to.0)));
        let (a, b) = match devs {
            (Ok(a), Ok(b)) => (a, b),
            (Err(e), _) | (_, Err(e)) => {
                tell.update(cx, |p, cx| p.tell(e, true, cx));
                return;
            }
        };
        if to.0 != "mac" && b.kind() == "everything" {
            tell.update(cx, |p, cx| {
                p.tell(
                    "Files on an Everything server can only be read: sync the other way round."
                        .into(),
                    true,
                    cx,
                )
            });
            return;
        }
        if let Err(e) = transfer::refuse_nested(from.0 == to.0, &from.1, &to.1) {
            tell.update(cx, |p, cx| p.tell(e, true, cx));
            return;
        }
        tell.update(cx, |p, cx| {
            p.tell("Comparing the two folders…".into(), false, cx)
        });
        let hidden = tell.read(cx).hidden();
        let mode = mode.to_string();
        cx.spawn(async move |this, cx| {
            let (fd, td) = (from.1.clone(), to.1.clone());
            let done = cx
                .background_executor()
                .spawn(async move { transfer::compare_report(&a, &fd, &b, &td, hidden) })
                .await;
            let _ = this.update(cx, |this, cx| match done {
                Err(e) => tell.update(cx, |p, cx| p.tell(e, true, cx)),
                Ok(report) => {
                    tell.update(cx, |p, cx| p.tell(String::new(), false, cx));
                    let v = cx.new(|cx| SyncView::new(from, to, report, &mode, cx));
                    let sub = cx.subscribe(&v, |this, _, ev: &SyncEvent, cx| match ev {
                        SyncEvent::Close => {
                            this.panel = None;
                            cx.notify();
                        }
                        SyncEvent::Save { from, to, mode } => {
                            let pair = Pair {
                                from: this.place_key(&from.0),
                                from_dir: from.1.clone(),
                                to: this.place_key(&to.0),
                                to_dir: to.1.clone(),
                                mode: mode.to_string(),
                            };
                            this.pairs.retain(|x| {
                                !(x.from == pair.from
                                    && x.from_dir == pair.from_dir
                                    && x.to == pair.to
                                    && x.to_dir == pair.to_dir)
                            });
                            this.pairs.push(pair);
                            this.remember(cx);
                            let pane = this.active_pane();
                            pane.update(cx, |p, cx| {
                                p.tell("Saved under Sync pairs in the sidebar.".into(), false, cx)
                            });
                            cx.notify();
                        }
                        SyncEvent::Run {
                            from,
                            to,
                            mode,
                            remove,
                        } => {
                            this.panel = None;
                            this.sync(from.clone(), to.clone(), mode, remove.clone(), cx);
                        }
                    });
                    this.show_panel(v.into(), sub, cx);
                }
            });
        })
        .detach();
    }

    /// Runs a sync as a transfer, telling the active pane how it went.
    fn sync(
        &mut self,
        from: (String, String, String),
        to: (String, String, String),
        mode: &'static str,
        remove: Vec<String>,
        cx: &mut Context<Self>,
    ) {
        let tell = self.active_pane();
        let devs = (self.st.source(Some(&from.0)), self.st.source(Some(&to.0)));
        let (a, b) = match devs {
            (Ok(a), Ok(b)) => (a, b),
            (Err(e), _) | (_, Err(e)) => {
                tell.update(cx, |p, cx| p.tell(e, true, cx));
                return;
            }
        };
        let id = self.next_job;
        self.next_job += 1;
        let progress = Arc::new(Mutex::new(None));
        let stop = Arc::new(AtomicBool::new(false));
        self.jobs.push(Job {
            id,
            doing: format!("Syncing into {}", crate::pane::folder_name(&to.2, &to.1)),
            progress: progress.clone(),
            stop: stop.clone(),
        });
        let opts = Opts {
            verify: prefs(cx).verify,
            ..Opts::default()
        };
        let hidden = tell.read(cx).hidden();
        cx.notify();
        let ticking = self.jobs.len() == 1;
        cx.spawn(async move |this, cx| {
            let (f, t) = (from.1.clone(), to.1.clone());
            let done = cx
                .background_executor()
                .spawn(async move {
                    transfer::run_sync(
                        &a,
                        &b,
                        &f,
                        &t,
                        hidden,
                        crate::sync::mode_of(mode),
                        &remove,
                        id,
                        opts,
                        &stop,
                        |p| {
                            if let Ok(mut slot) = progress.lock() {
                                *slot = Some(p);
                            }
                        },
                    )
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.jobs.retain(|j| j.id != id);
                let (words, error) = match &done {
                    Err(e) => (e.clone(), true),
                    Ok(r) => {
                        let mut w = format!(
                            "{}Synced {} into {}: copied {}",
                            if r.cancelled { "Stopped. " } else { "" },
                            basename(&from.1),
                            to.1,
                            r.copied
                        );
                        if r.removed > 0 {
                            w += &format!(", removed {}", r.removed);
                        }
                        w += ".";
                        if !r.backups.is_empty() || r.removed > 0 {
                            w += &format!(
                                " What was replaced or removed is in Backups on {}.",
                                ferry_core::platform::COMPUTER
                            );
                        }
                        if !r.skipped.is_empty() {
                            w += &format!(" {} skipped.", r.skipped.len());
                        }
                        (w, !r.skipped.is_empty())
                    }
                };
                tell.update(cx, |p, cx| p.tell(words, error, cx));
                for p in &this.every() {
                    p.update(cx, |p, cx| {
                        let root = to.1.trim_end_matches('/');
                        if p.src == to.0
                            && (p.path == to.1 || p.path.starts_with(&format!("{root}/")))
                        {
                            p.load(cx);
                        }
                    });
                }
                this.recompare(cx);
                cx.notify();
            });
        })
        .detach();
        if ticking {
            Self::tick(cx);
        }
    }

    /// Looks for devices now and every few seconds while the window is open.
    fn keep_looking(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| loop {
            let Ok(st) = this.update(cx, |this, _| this.st.clone()) else {
                break;
            };
            let found = cx
                .background_executor()
                .spawn(async move {
                    let d = connect::look(&st);
                    (d, connect::connections(&st))
                })
                .await;
            let Ok(shares) = this.update(cx, |this, _| this.share_addrs()) else {
                break;
            };
            let mounts = cx
                .background_executor()
                .spawn(async move { smb::mounts(&shares) })
                .await;
            if this
                .update(cx, |this, cx| {
                    this.mounts = mounts;
                    this.found(found.0, found.1, cx)
                })
                .is_err()
            {
                break;
            }
            cx.background_executor().timer(LOOK_EVERY).await;
        })
        .detach();
    }

    fn found(&mut self, devices: Devices, conns: Vec<Info>, cx: &mut Context<Self>) {
        for (id, name) in &devices.gone {
            self.note = Some((
                format!("{name} was disconnected: it's no longer on USB."),
                true,
            ));
            let home = places::home();
            for p in &self.every() {
                let (id, home) = (id.clone(), home.clone());
                p.update(cx, |p, cx| p.device_gone(&id, home, cx));
            }
        }
        // Plugged in: connected at once when Settings says so, each tried once.
        if prefs(cx).auto_connect {
            for f in devices.found.clone() {
                if self.tried.insert(f.usb.clone()) {
                    self.connect(
                        f.transport.to_string(),
                        f.which.clone(),
                        f.serial.clone(),
                        cx,
                    );
                }
            }
        }
        self.devices = devices;
        self.conns = conns;
        cx.notify();
    }

    fn connect(
        &mut self,
        transport: String,
        which: String,
        serial: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let usb = format!("{transport}:{which}");
        if !self.connecting.insert(usb.clone()) {
            return;
        }
        self.note = None;
        cx.notify();
        let st = self.st.clone();
        cx.spawn(async move |this, cx| {
            let st2 = st.clone();
            let got = cx
                .background_executor()
                .spawn(async move { connect::connect(&st2, &transport, Some(which), serial) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.connecting.remove(&usb);
                match got {
                    Ok(info) => {
                        this.conns = connect::connections(&st);
                        this.devices.found.retain(|f| f.usb != usb);
                        // Over Wi-Fi (adb's serial is the address): remembered, to connect again.
                        if let Some(a) = usb.strip_prefix("adb:").filter(|a| a.contains(':')) {
                            this.wifi.retain(|(_, x)| x != a);
                            this.wifi.insert(0, (info.label.clone(), a.to_string()));
                            this.wifi.truncate(8);
                            this.remember(cx);
                            if this.wifi_view.take().is_some() {
                                this.panel = None;
                            }
                        }
                        let pane = this.active_pane();
                        pane.update(cx, |p, cx| p.go(&info.id, info.default_dir.clone(), cx));
                    }
                    Err(e) => {
                        if let Some(v) = this.wifi_view.as_ref().and_then(|v| v.upgrade()) {
                            let e = e.clone();
                            v.update(cx, |v, cx| v.failed(e, cx));
                        }
                        this.note = Some((e, true))
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The Connect over Wi-Fi panel.
    fn open_wifi(&mut self, cx: &mut Context<Self>) {
        let saved = self.wifi.clone();
        let v = cx.new(|cx| WifiView::new(saved, cx));
        let sub = cx.subscribe(&v, |this, v, ev: &WifiEvent, cx| match ev {
            WifiEvent::Close => {
                this.panel = None;
                this.wifi_view = None;
                cx.notify();
            }
            WifiEvent::Connected(serial) => {
                // Not again by the automatic connect, which would find it on its next look.
                this.tried.insert(format!("adb:{serial}"));
                this.connect("adb".into(), serial.clone(), Some(serial.clone()), cx);
            }
            WifiEvent::Forget(a) => {
                this.wifi.retain(|(_, x)| x != a);
                this.remember(cx);
                let saved = this.wifi.clone();
                v.update(cx, |v, cx| v.set_saved(saved, cx));
            }
        });
        self.wifi_view = Some(v.downgrade());
        self.show_panel(v.into(), sub, cx);
    }

    /// At launch, with automatic connecting on: tries each address connected over Wi-Fi before
    /// once, quietly. (Android gives Wireless debugging a new port each time it's turned on, so
    /// an old address often won't answer; the Wi-Fi panel finds the new one.)
    fn reconnect_wifi(&mut self, cx: &mut Context<Self>) {
        if !prefs(cx).auto_connect || self.wifi.is_empty() {
            return;
        }
        let list: Vec<String> = self.wifi.iter().map(|w| w.1.clone()).collect();
        cx.spawn(async move |this, cx| {
            for a in list {
                let got = cx
                    .background_executor()
                    .spawn(async move { ferry_core::devices::wifi::connect(&a) })
                    .await;
                if let Ok(serial) = got {
                    let _ = this.update(cx, |this, cx| {
                        this.tried.insert(format!("adb:{serial}"));
                        this.connect("adb".into(), serial.clone(), Some(serial), cx);
                    });
                }
            }
        })
        .detach();
    }

    fn disconnect(&mut self, id: String, cx: &mut Context<Self>) {
        let st = self.st.clone();
        let home = places::home();
        for p in &self.every() {
            let (id, home) = (id.clone(), home.clone());
            p.update(cx, |p, cx| p.device_gone(&id, home, cx));
        }
        self.conns.retain(|c| c.id != id);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let st2 = st.clone();
            cx.background_executor()
                .spawn(async move { st2.close(&[id]) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.conns = connect::connections(&st);
                cx.notify();
            });
        })
        .detach();
    }

    /// Keeps what's remembered between runs: the favourites and the panes' folders (those on
    /// the computer).
    fn remember(&self, cx: &gpui::App) {
        let panes = self
            .panes
            .iter()
            .map(|p| p.read(cx))
            .map(|p| SavedPane {
                // A phone's or server's folder can't be found again: the home folder instead.
                path: if p.src == "mac" {
                    p.path.clone()
                } else {
                    places::home()
                },
                thumbs: p.view == crate::pane::View::Thumbs,
                columns: p.view == crate::pane::View::Columns,
                preview: p.preview_on,
            })
            .collect();
        let saved = Saved {
            favs: self.favs.clone(),
            panes,
            prefs: prefs(cx),
            pairs: self.pairs.clone(),
            wifi: self.wifi.clone(),
            recent: self.recent.clone(),
            session: Some(self.snapshot(String::new(), cx)),
            workspaces: self.workspaces.clone(),
        };
        if let Err(e) = store::save(&store::file(), &saved) {
            eprintln!("{e}");
        }
    }

    /// The addresses of the shares in the list, as `smb::mounts` takes them.
    fn share_addrs(&self) -> Vec<String> {
        self.servers
            .iter()
            .filter(|c| c.kind.mounted())
            .map(Conn::addr)
            .collect()
    }

    /// The device connection `c` is connected as, when it is.
    fn server_info(&self, c: &Conn) -> Option<&Info> {
        self.conns.iter().find(|i| c.is(i))
    }

    /// Where share `c` is mounted, when it is.
    fn mount_of(&self, c: &Conn) -> Option<&SmbMount> {
        let addr = c.addr();
        self.mounts.iter().find(|m| m.share == addr)
    }

    /// Connects `c` (mounts a share) in the background; with `show`, opens it in the active pane.
    fn connect_server(&mut self, c: Conn, show: bool, cx: &mut Context<Self>) {
        self.server_state.insert(c.id.clone(), Server::Connecting);
        cx.notify();
        let st = self.st.clone();
        cx.spawn(async move |this, cx| {
            let st2 = st.clone();
            let c2 = c.clone();
            let got = cx
                .background_executor()
                .spawn(async move { conns::connect(&st2, &c2) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.server_state.remove(&c.id);
                // Taken out of the list while connecting.
                let kept = this.servers.iter().any(|x| x.id == c.id);
                match got {
                    Ok(Connected::Device(info)) => {
                        if !kept {
                            st.close(&[info.id]);
                            return;
                        }
                        this.conns = connect::connections(&st);
                        if show {
                            let pane = this.active_pane();
                            pane.update(cx, |p, cx| p.go(&info.id, info.default_dir.clone(), cx));
                        }
                    }
                    Ok(Connected::Mounted(m)) => {
                        this.mounts.retain(|x| x.path != m.path);
                        this.mounts.push(m.clone());
                        if show {
                            let pane = this.active_pane();
                            pane.update(cx, |p, cx| p.go("mac", m.path.clone(), cx));
                        }
                    }
                    // Connected meanwhile.
                    Err(e) if e.contains("already added") => {}
                    Err(e) => {
                        this.server_state.insert(c.id.clone(), Server::Failed(e));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Opens the form for a new connection, or for changing connection `id`.
    fn open_form(&mut self, id: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let conn = id
            .as_ref()
            .and_then(|id| self.servers.iter().find(|c| c.id == *id).cloned());
        let is_new = conn.is_none();
        let conn = conn.unwrap_or_else(|| Conn::new(conns::ConnKind::Sftp));
        let form = cx.new(|cx| ServerForm::new(conn, is_new, window, cx));
        let sub = cx.subscribe(&form, |this, form, ev: &FormEvent, cx| match ev {
            FormEvent::Cancel => {
                this.form = None;
                cx.notify();
            }
            FormEvent::Save { conn, password } => {
                this.save_server(form, (**conn).clone(), password.clone(), cx)
            }
        });
        self.form = Some((form, id, sub));
        cx.notify();
    }

    /// Keeps `c` (new or changed), with `password` saved in the keychain when one was typed, and
    /// connects it, as the Tauri app's `save_conn` does.
    fn save_server(
        &mut self,
        form: Entity<ServerForm>,
        mut c: Conn,
        password: String,
        cx: &mut Context<Self>,
    ) {
        if self
            .servers
            .iter()
            .any(|x| x.id != c.id && x.kind == c.kind && x.addr() == c.addr())
        {
            form.update(cx, |f, cx| {
                f.fail("That connection is already in the list.".into(), cx)
            });
            return;
        }
        let old = self.servers.iter().find(|x| x.id == c.id).cloned();
        let (id, auth, saved) = (c.id.clone(), c.auth, c.saved);
        cx.spawn(async move |this, cx| {
            let pw = password;
            // The password: a new one saved, or the saved one forgotten when it's no longer used.
            let kept = cx
                .background_executor()
                .spawn(async move {
                    if !pw.is_empty() && auth != conns::Auth::System {
                        secrets::set(&id, &pw).map(|_| Some(true))
                    } else if auth == conns::Auth::System && saved {
                        secrets::clear(&id).map(|_| Some(false))
                    } else {
                        Ok(None)
                    }
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                match kept {
                    Ok(Some(s)) => c.saved = s,
                    Ok(None) => {}
                    Err(e) => {
                        form.update(cx, |f, cx| f.fail(e, cx));
                        return;
                    }
                }
                // A server connected with the old settings is disconnected first.
                if let Some(old) = &old {
                    if let Some(info) = this.server_info(old) {
                        let id = info.id.clone();
                        this.disconnect(id, cx);
                    }
                }
                match this.servers.iter_mut().find(|x| x.id == c.id) {
                    Some(x) => *x = c.clone(),
                    None => this.servers.push(c.clone()),
                }
                if let Err(e) = conns::save(&conns::file(), &this.servers) {
                    this.note = Some((e, true));
                }
                this.form = None;
                this.connect_server(c, true, cx);
            });
        })
        .detach();
    }

    /// Takes connection `id` out of the list: disconnects it and forgets its password. A mounted
    /// share stays mounted until it's unmounted.
    fn remove_server(&mut self, id: String, cx: &mut Context<Self>) {
        let Some(c) = self.servers.iter().find(|x| x.id == id).cloned() else {
            return;
        };
        self.servers.retain(|x| x.id != id);
        self.server_state.remove(&id);
        if let Err(e) = conns::save(&conns::file(), &self.servers) {
            self.note = Some((e, true));
        }
        if let Some(info) = self.server_info(&c) {
            let dev = info.id.clone();
            self.disconnect(dev, cx);
        }
        if c.saved {
            cx.background_executor()
                .spawn(async move {
                    let _ = secrets::clear(&id);
                })
                .detach();
        }
        cx.notify();
    }

    fn open_backups(&mut self, cx: &mut Context<Self>) {
        let v = cx.new(|cx| BackupsView::new(self.st.clone(), cx));
        let sub = cx.subscribe(&v, |this, _, ev: &BackupsEvent, cx| match ev {
            BackupsEvent::Close => {
                this.panel = None;
                cx.notify();
            }
            BackupsEvent::Show(dir) => {
                this.panel = None;
                let pane = this.active_pane();
                pane.update(cx, |p, cx| p.go("mac", dir.clone(), cx));
                cx.notify();
            }
            BackupsEvent::Restored { src, dir } => {
                for p in this.every() {
                    let (src, dir) = (src.clone(), dir.clone());
                    p.update(cx, |p, cx| {
                        if p.src == src && p.path == dir {
                            p.load(cx);
                        }
                    });
                }
            }
        });
        self.panel = Some(Panel {
            view: v.into(),
            tool: "",
            _sub: sub,
        });
        cx.notify();
        self.tool("backups");
    }

    fn open_settings(&mut self, cx: &mut Context<Self>) {
        let v = cx.new(SettingsView::new);
        let sub = cx.subscribe(&v, |this, _, ev: &SettingsEvent, cx| match ev {
            SettingsEvent::Close => {
                this.panel = None;
                cx.notify();
            }
            SettingsEvent::Changed(p) => {
                let handle = this.window;
                let p = p.clone();
                cx.defer(move |cx| {
                    let _ = handle.update(cx, |_, window, cx| {
                        cx.set_global(look(&p, window.appearance()));
                        cx.refresh_windows();
                    });
                });
                this.remember(cx);
            }
        });
        self.panel = Some(Panel {
            view: v.into(),
            tool: "",
            _sub: sub,
        });
        cx.notify();
        self.tool("settings");
    }

    /// The actions that can be undone, newest first, each with Undo: the History panel.
    fn history(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let n = self.undos.len();
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(t.bg)
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .h(px(40.))
                    .bg(t.side)
                    .border_b_1()
                    .border_color(t.line)
                    .child(icon(Icon::History, t.muted))
                    .child(div().text_base().child("History"))
                    .child(div().text_xs().text_color(t.muted).child(format!(
                        "What can be undone, newest first. {} undoes the newest.",
                        crate::pane::keys("⌘Z", "Ctrl+Z")
                    )))
                    .child(div().flex_1())
                    .child(icon_button(
                        "history-close",
                        Icon::Close,
                        "Close",
                        true,
                        t,
                        cx.listener(|this, _, _, cx| {
                            this.history_on = false;
                            cx.notify();
                        }),
                    )),
            )
            .when(n == 0, |d| {
                d.child(
                    div()
                        .p_4()
                        .text_color(t.muted)
                        .child("Nothing to undo yet."),
                )
            })
            .children(self.undos.iter().enumerate().rev().map(|(i, (what, _))| {
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .h(px(36.))
                    .border_b_1()
                    .border_color(t.line)
                    .child(div().flex_1().truncate().child(what.clone()))
                    .child(word_button(
                        ("undo", i),
                        Some(Icon::Restore),
                        "Undo",
                        false,
                        t,
                        cx.listener(move |this, _, _, cx| this.undo_at(i, cx)),
                    ))
            }))
    }

    /// Ejects the disk at `path`, once no copy is running; panes on it go home first.
    fn eject(&mut self, path: String, cx: &mut Context<Self>) {
        if !self.jobs.is_empty() {
            self.note = Some(("Wait for the copy to finish before ejecting.".into(), true));
            cx.notify();
            return;
        }
        let home = places::home();
        for p in &self.every() {
            let (path, home) = (path.clone(), home.clone());
            p.update(cx, |p, cx| {
                if p.src == "mac" && (p.path == path || p.path.starts_with(&format!("{path}/"))) {
                    p.go("mac", home, cx);
                }
            });
        }
        cx.spawn(async move |this, cx| {
            let p2 = path.clone();
            let done = cx
                .background_executor()
                .spawn(async move { ferry_core::platform::eject(&p2) })
                .await;
            let _ = this.update(cx, |this, cx| {
                match done {
                    Ok(()) => {
                        this.devices.drives.retain(|(_, p)| *p != path);
                        this.note = Some(("Ejected: it can be unplugged now.".into(), false));
                    }
                    Err(e) => this.note = Some((e, true)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Unmounts the share mounted at `path`; panes inside it go home first.
    fn unmount(&mut self, path: String, cx: &mut Context<Self>) {
        if !self.jobs.is_empty() {
            self.note = Some((
                "Wait for the copy to finish before disconnecting.".into(),
                true,
            ));
            cx.notify();
            return;
        }
        let home = places::home();
        for p in &self.every() {
            let (path, home) = (path.clone(), home.clone());
            p.update(cx, |p, cx| {
                if p.src == "mac" && (p.path == path || p.path.starts_with(&format!("{path}/"))) {
                    p.go("mac", home, cx);
                }
            });
        }
        cx.spawn(async move |this, cx| {
            let p2 = path.clone();
            let done = cx
                .background_executor()
                .spawn(async move { smb::unmount(&p2) })
                .await;
            let _ = this.update(cx, |this, cx| {
                match done {
                    Ok(()) => this.mounts.retain(|m| m.path != path),
                    Err(e) => this.note = Some((e, true)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn go(&mut self, src: String, path: String, window: &mut Window, cx: &mut Context<Self>) {
        let pane = self.active_pane();
        pane.update(cx, |p, cx| p.go(&src, path, cx));
        pane.read(cx).focus(window);
    }

    fn sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let (here_src, here_path) = {
            let p = self.active_pane();
            let p = p.read(cx);
            (p.src.clone(), p.path.clone())
        };
        let heading = |words: &'static str| {
            div()
                .px_3()
                .pt_3()
                .pb_1()
                .text_xs()
                .text_color(t.muted)
                .child(words)
        };
        let item = |id: SharedString,
                    i: Icon,
                    name: String,
                    src: String,
                    path: String,
                    depth: usize,
                    cx: &mut Context<Self>| {
            let here = here_src == src && here_path == path;
            div()
                .id(id)
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .mx_1()
                .pl(px(8. + depth as f32 * 14.))
                .pr_2()
                .h(px(26.))
                .rounded_md()
                .when(here, |d| d.bg(t.selected))
                .when(!here, |d| d.hover(|s| s.bg(t.hover)))
                .child(icon(i, t.muted))
                .child(div().flex_1().truncate().child(name))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.go(src.clone(), path.clone(), window, cx)
                }))
        };
        let mut side = div()
            .id("sidebar")
            .flex()
            .flex_col()
            .w(px(220.))
            .flex_none()
            .h_full()
            .bg(t.side)
            .border_r_1()
            .border_color(t.line)
            .overflow_y_scroll()
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .px_2()
                    .h(px(36.))
                    .child(icon_button(
                        "split",
                        Icon::Split,
                        if self.panes.len() > 1 {
                            "One pane"
                        } else {
                            "Two panes side by side"
                        },
                        true,
                        t,
                        cx.listener(|this, _, window, cx| this.toggle_split(window, cx)),
                    ))
                    .child(div().flex_1())
                    .child(icon_button(
                        "palette",
                        Icon::Search,
                        format!(
                            "Commands and places ({})",
                            crate::pane::keys("⌘K", "Ctrl+K")
                        ),
                        true,
                        t,
                        cx.listener(|this, _, window, cx| this.open_palette(window, cx)),
                    ))
                    .child(icon_button(
                        "look",
                        Icon::Refresh,
                        "Look for devices and disks again",
                        true,
                        t,
                        cx.listener(|this, _, _, cx| {
                            let st = this.st.clone();
                            cx.spawn(async move |this, cx| {
                                let found = cx
                                    .background_executor()
                                    .spawn(async move {
                                        (connect::look(&st), connect::connections(&st))
                                    })
                                    .await;
                                let _ =
                                    this.update(cx, |this, cx| this.found(found.0, found.1, cx));
                            })
                            .detach();
                        }),
                    )),
            );
        if !self.favs.is_empty() {
            side = side.child(heading("Favourites"));
        }
        for (i, path) in self.favs.iter().enumerate() {
            let gone = path.clone();
            let name = match ferry_core::device::basename(path) {
                "" => path.clone(),
                n => n.to_string(),
            };
            side = side.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .child(div().flex_1().min_w_0().child(item(
                        format!("fav-{i}").into(),
                        Icon::Star,
                        name,
                        "mac".into(),
                        path.clone(),
                        0,
                        cx,
                    )))
                    .child(icon_button(
                        SharedString::from(format!("unfav-{i}")),
                        Icon::Close,
                        "Remove from Favourites",
                        true,
                        t,
                        cx.listener(move |this, _, _, cx| {
                            this.favs.retain(|f| *f != gone);
                            this.remember(cx);
                            cx.notify();
                        }),
                    )),
            );
        }
        side = side.child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .pr_1()
                .child(div().flex_1().child(heading("Workspaces")))
                .child(icon_button(
                    "ws-save",
                    Icon::Plus,
                    "Save these tabs as a workspace",
                    true,
                    t,
                    cx.listener(|this, _, window, cx| this.ask_workspace_name(window, cx)),
                )),
        );
        if let Some((f, _)) = &self.ws_name {
            side = side.child(div().px_2().py_1().flex().flex_col().child(f.clone()));
        }
        for (i, w) in self.workspaces.iter().enumerate() {
            let tip: SharedString = format!(
                "Open: {}",
                w.sides
                    .iter()
                    .flatten()
                    .map(|p| ferry_core::device::basename(&p.path).to_string())
                    .collect::<Vec<_>>()
                    .join(", ")
            )
            .into();
            let gone = w.name.clone();
            side = side.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .child(
                        div()
                            .id(("ws", i))
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .mx_1()
                            .px_2()
                            .h(px(26.))
                            .rounded_md()
                            .hover(|s| s.bg(t.hover))
                            .child(icon(Icon::Columns, t.muted))
                            .child(div().flex_1().truncate().child(w.name.clone()))
                            .tooltip(move |_, cx| crate::widgets::Tip::view(tip.clone(), cx))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                if let Some(w) = this.workspaces.get(i).cloned() {
                                    this.apply(w, window, cx);
                                }
                            })),
                    )
                    .child(icon_button(
                        ("ws-remove", i),
                        Icon::Close,
                        "Remove this workspace",
                        true,
                        t,
                        cx.listener(move |this, _, _, cx| {
                            this.workspaces.retain(|x| x.name != gone);
                            this.remember(cx);
                            cx.notify();
                        }),
                    )),
            );
        }
        if !self.pairs.is_empty() {
            side = side.child(heading("Sync pairs"));
        }
        for (i, pair) in self.pairs.iter().enumerate() {
            let (p1, p2) = (pair.clone(), pair.clone());
            let how = crate::sync::MODES
                .iter()
                .find(|m| m.0 == pair.mode)
                .map_or("Copy missing", |m| m.1);
            let tip: SharedString = format!(
                "{how}: {} into {}. Click to see what it would do.",
                pair.from_dir, pair.to_dir
            )
            .into();
            side = side.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .child(
                        div()
                            .id(("pair", i))
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .mx_1()
                            .px_2()
                            .h(px(26.))
                            .rounded_md()
                            .hover(|s| s.bg(t.hover))
                            .child(icon(Icon::Copy, t.muted))
                            .child(div().flex_1().truncate().child(format!(
                                "{} → {}",
                                ferry_core::device::basename(&pair.from_dir),
                                ferry_core::device::basename(&pair.to_dir)
                            )))
                            .tooltip(move |_, cx| crate::widgets::Tip::view(tip.clone(), cx))
                            .on_click(
                                cx.listener(move |this, _, _, cx| this.open_pair(p1.clone(), cx)),
                            ),
                    )
                    .child(icon_button(
                        ("unpair", i),
                        Icon::Close,
                        "Remove this sync pair",
                        true,
                        t,
                        cx.listener(move |this, _, _, cx| {
                            this.pairs.retain(|x| *x != p2);
                            this.remember(cx);
                            cx.notify();
                        }),
                    )),
            );
        }
        side = side.child(heading(ferry_core::platform::COMPUTER));
        for (i, p) in self.places.iter().enumerate() {
            side = side.child(item(
                format!("place-{i}").into(),
                Icon::Folder,
                p.name.clone(),
                "mac".into(),
                p.path.clone(),
                0,
                cx,
            ));
        }
        for (i, (name, path)) in self.devices.drives.iter().enumerate() {
            let ejectable = self.devices.ejectable.contains(path);
            let gone = path.clone();
            side = side.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .child(div().flex_1().min_w_0().child(item(
                        format!("drive-{i}").into(),
                        Icon::Drive,
                        name.clone(),
                        "mac".into(),
                        path.clone(),
                        0,
                        cx,
                    )))
                    .when(ejectable, |d| {
                        d.child(icon_button(
                            SharedString::from(format!("eject-{i}")),
                            Icon::Eject,
                            format!("Eject {name}"),
                            true,
                            t,
                            cx.listener(move |this, _, _, cx| this.eject(gone.clone(), cx)),
                        ))
                    }),
            );
        }
        side = side.child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .pr_1()
                .child(div().flex_1().child(heading("Devices")))
                .child(icon_button(
                    "wifi",
                    Icon::Plus,
                    "Connect a phone over Wi-Fi",
                    true,
                    t,
                    cx.listener(|this, _, _, cx| this.open_wifi(cx)),
                )),
        );
        let phones = |i: &&Info| matches!(i.transport, "adb" | "mtp" | "iphone");
        for c in self.conns.iter().filter(phones) {
            let id = c.id.clone();
            side = side.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .child(div().flex_1().min_w_0().child(item(
                        format!("dev-{}", c.id).into(),
                        Icon::Phone,
                        format!("{} ({})", c.label, c.transport),
                        c.id.clone(),
                        c.default_dir.clone(),
                        0,
                        cx,
                    )))
                    .child(icon_button(
                        SharedString::from(format!("disconnect-{}", c.id)),
                        Icon::Eject,
                        format!("Disconnect {}", c.label),
                        true,
                        t,
                        cx.listener(move |this, _, _, cx| this.disconnect(id.clone(), cx)),
                    )),
            );
            for (j, (name, path)) in c.quick_dirs.iter().enumerate() {
                side = side.child(item(
                    format!("dev-{}-{j}", c.id).into(),
                    Icon::Folder,
                    name.clone(),
                    c.id.clone(),
                    path.clone(),
                    1,
                    cx,
                ));
            }
        }
        for f in &self.devices.found {
            let busy = self.connecting.contains(&f.usb);
            let (transport, which, serial) =
                (f.transport.to_string(), f.which.clone(), f.serial.clone());
            side = side.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .mx_1()
                    .px_2()
                    .h(px(30.))
                    .child(icon(Icon::Phone, t.line))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(t.muted)
                            .child(format!("{} ({})", f.name, f.transport)),
                    )
                    .child(word_button(
                        SharedString::from(format!("connect-{}", f.usb)),
                        Some(Icon::Plug),
                        if busy { "Connecting…" } else { "Connect" },
                        !busy,
                        t,
                        cx.listener(move |this, _, _, cx| {
                            this.connect(transport.clone(), which.clone(), serial.clone(), cx)
                        }),
                    )),
            );
        }
        if !self.conns.iter().any(|i| phones(&i)) && self.devices.found.is_empty() {
            side = side.child(
                div()
                    .px_3()
                    .py_1()
                    .text_xs()
                    .text_color(t.muted)
                    .child("Plug in a phone with a USB cable to see it here."),
            );
        }
        if self.devices.adb_waiting {
            side =
                side.child(div().px_3().py_1().text_xs().text_color(t.text).child(
                    "A phone is asking whether to allow this computer: allow it on the phone.",
                ));
        }
        if let Some((words, bad)) = &self.note {
            side = side.child(
                div()
                    .px_3()
                    .py_1()
                    .text_xs()
                    .text_color(if *bad { t.danger } else { t.text })
                    .child(words.clone()),
            );
        }
        side = side.child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .pr_1()
                .child(div().flex_1().child(heading("Servers")))
                .child(icon_button(
                    "add-server",
                    Icon::Plus,
                    "Add a server: SFTP, SMB share, WebDAV, FTP, S3, Everything or fsd",
                    true,
                    t,
                    cx.listener(|this, _, window, cx| this.open_form(None, window, cx)),
                )),
        );
        for c in &self.servers {
            let id = c.id.clone();
            let (edit_id, remove_id) = (id.clone(), id.clone());
            let buttons = div()
                .flex()
                .flex_row()
                .flex_none()
                .child(icon_button(
                    SharedString::from(format!("edit-{id}")),
                    Icon::Edit,
                    "Change",
                    true,
                    t,
                    cx.listener(move |this, _, window, cx| {
                        this.open_form(Some(edit_id.clone()), window, cx)
                    }),
                ))
                .child(icon_button(
                    SharedString::from(format!("remove-{id}")),
                    Icon::Close,
                    "Remove from the connections",
                    true,
                    t,
                    cx.listener(move |this, _, _, cx| this.remove_server(remove_id.clone(), cx)),
                ));
            let name = format!("{} ({})", c.name(), c.kind.label());
            if let Some(info) = self.server_info(c) {
                side = side.child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .child(div().flex_1().min_w_0().child(item(
                            format!("srv-{id}").into(),
                            Icon::Server,
                            name,
                            info.id.clone(),
                            info.default_dir.clone(),
                            0,
                            cx,
                        )))
                        .child(buttons),
                );
                for (j, (qname, path)) in info.quick_dirs.iter().enumerate() {
                    side = side.child(item(
                        format!("srv-{id}-{j}").into(),
                        Icon::Folder,
                        qname.clone(),
                        info.id.clone(),
                        path.clone(),
                        1,
                        cx,
                    ));
                }
                continue;
            }
            if let Some(m) = self.mount_of(c) {
                let path = m.path.clone();
                side = side.child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .child(div().flex_1().min_w_0().child(item(
                            format!("srv-{id}").into(),
                            Icon::Server,
                            name,
                            "mac".into(),
                            m.path.clone(),
                            0,
                            cx,
                        )))
                        .child(icon_button(
                            SharedString::from(format!("unmount-{id}")),
                            Icon::Eject,
                            "Disconnect (unmount)",
                            true,
                            t,
                            cx.listener(move |this, _, _, cx| this.unmount(path.clone(), cx)),
                        ))
                        .child(buttons),
                );
                continue;
            }
            let (status, bad) = match self.server_state.get(&id) {
                Some(Server::Connecting) => ("Connecting…".to_string(), false),
                Some(Server::Failed(e)) => (e.clone(), true),
                None => ("Not connected. Click it to connect.".to_string(), false),
            };
            let conn = c.clone();
            side = side.child(
                div()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .child(
                                div()
                                    .id(SharedString::from(format!("srv-{id}")))
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap_2()
                                    .mx_1()
                                    .px_2()
                                    .h(px(26.))
                                    .rounded_md()
                                    .text_color(t.muted)
                                    .hover(|s| s.bg(t.hover))
                                    .child(icon(Icon::Server, t.line))
                                    .child(div().flex_1().truncate().child(name))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.connect_server(conn.clone(), true, cx)
                                    })),
                            )
                            .child(buttons),
                    )
                    .child(
                        div()
                            .pl(px(36.))
                            .pr_2()
                            .pb_1()
                            .text_xs()
                            .text_color(if bad { t.danger } else { t.muted })
                            .child(status),
                    ),
            );
        }
        if self.servers.is_empty() {
            side = side.child(
                div()
                    .px_3()
                    .py_1()
                    .text_xs()
                    .text_color(t.muted)
                    .child("No servers yet: add one with +."),
            );
        }
        side
    }

    fn progress(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let t = theme(cx);
        let job = self.jobs.first()?;
        let p = job.progress.lock().ok()?.clone();
        let words = match &p {
            Some(p) if p.files_total > 0 => {
                let pct = if p.bytes_total > 0 {
                    p.bytes_done as f64 * 100.0 / p.bytes_total as f64
                } else {
                    p.files_done as f64 * 100.0 / p.files_total as f64
                };
                format!(
                    "{}: {} of {} files, {:.0}%  {}",
                    job.doing, p.files_done, p.files_total, pct, p.current
                )
            }
            _ => format!("{}: looking at what to copy…", job.doing),
        };
        let more = self.jobs.len() - 1;
        let stop = job.stop.clone();
        Some(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .px_3()
                .h(px(30.))
                .border_t_1()
                .border_color(t.line)
                .bg(t.side)
                .child(div().flex_1().truncate().child(words))
                .when(more > 0, |d| {
                    d.child(div().text_color(t.muted).child(format!("and {more} more")))
                })
                .child(icon_button(
                    "stop",
                    Icon::Stop,
                    "Stop after the file it's on now",
                    true,
                    t,
                    move |_, _, _| stop.store(true, Ordering::Relaxed),
                )),
        )
    }
}

/// What a transfer did, in words, and whether it went wrong.
fn report_words(done: &Result<TransferReport, String>, moving: bool) -> (String, bool) {
    match done {
        Err(e) => (e.clone(), true),
        Ok(r) => {
            let n = r.copied + r.moved;
            let verb = if moving { "Moved" } else { "Copied" };
            let mut words = if r.cancelled {
                format!("Stopped after {n} {}.", files(n))
            } else {
                format!("{verb} {n} {}.", files(n))
            };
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
    if n == 1 {
        "item"
    } else {
        "items"
    }
}

impl Render for Ferry {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let n = self.panes.len();
        let bars: Vec<Option<gpui::AnyElement>> = (0..n)
            .map(|i| self.tab_bar(i, cx).map(|b| b.into_any_element()))
            .collect();
        div()
            .key_context(CONTEXT)
            .on_action(cx.listener(Self::new_tab))
            .on_action(cx.listener(Self::close_tab))
            .on_action(cx.listener(Self::next_tab))
            .on_action(cx.listener(Self::prev_tab))
            .on_action(cx.listener(Self::other_pane))
            .on_action(cx.listener(Self::split))
            .on_action(cx.listener(Self::toggle_sidebar))
            .on_action(cx.listener(Self::undo_last))
            .on_action(cx.listener(|this, _: &FindDupes, _, cx| this.open_dupes(cx)))
            .on_action(cx.listener(|this, _: &ImportPhotos, _, cx| this.open_import(cx)))
            .on_action(cx.listener(|this, _: &CompareMarks, _, cx| this.compare(cx)))
            .on_action(cx.listener(|this, _: &SyncOther, _, cx| this.sync_to_other(cx)))
            .on_action(cx.listener(|this, _: &RunScript, _, cx| this.open_scripts(cx)))
            .on_action(
                cx.listener(|this, _: &OpenPalette, window, cx| this.open_palette(window, cx)),
            )
            .on_action(cx.listener(|this, _: &OpenSettings, _, cx| this.open_settings(cx)))
            .on_action(cx.listener(|this, _: &OpenBackups, _, cx| this.open_backups(cx)))
            .on_action(cx.listener(|this, _: &OpenHistory, _, cx| {
                this.panel = None;
                this.history_on = true;
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &OpenWifi, _, cx| this.open_wifi(cx)))
            .on_action(cx.listener(|this, _: &LookAgain, _, cx| this.look_again(cx)))
            .on_action(cx.listener(|this, _: &OpenLibrary, _, cx| this.open_library(cx)))
            .on_action(cx.listener(|this, _: &OpenDatabases, _, cx| this.open_databases(cx)))
            .on_action(cx.listener(|this, _: &OpenSearch, window, cx| this.open_search(window, cx)))
            .on_action(cx.listener(|this, _: &SaveWorkspace, window, cx| {
                this.ask_workspace_name(window, cx)
            }))
            .on_action(cx.listener(|this, a: &OpenWorkspace, window, cx| {
                if let Some(w) = this.workspaces.get(a.0).cloned() {
                    this.apply(w, window, cx);
                }
            }))
            .on_action(cx.listener(|this, a: &RunPair, _, cx| {
                if let Some(pair) = this.pairs.get(a.0).cloned() {
                    this.open_pair(pair, cx)
                }
            }))
            .relative()
            .size_full()
            .flex()
            .flex_row()
            .bg(t.bg)
            .text_color(t.text)
            .text_sm()
            .child(self.activity_bar(cx))
            .when(self.sidebar_on, |d| {
                d.child(
                    div().flex().flex_col().h_full().child(
                        match self.search.as_ref().filter(|_| self.search_on) {
                            Some((v, _)) => div()
                                .flex_1()
                                .min_h_0()
                                .w(px(320.))
                                .border_r_1()
                                .border_color(t.line)
                                .child(v.clone())
                                .into_any_element(),
                            None => div()
                                .flex_1()
                                .min_h_0()
                                .child(self.sidebar(cx))
                                .into_any_element(),
                        },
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
                    .when_some(self.panel.as_ref().map(Panel::view), |d, v| {
                        d.child(div().flex_1().min_h_0().child(v))
                    })
                    .when(self.panel.is_none() && self.history_on, |d| {
                        d.child(div().flex_1().min_h_0().child(self.history(cx)))
                    })
                    .when(self.panel.is_none() && !self.history_on, |d| {
                        d.child(
                            div().flex_1().min_h_0().flex().flex_row().children(
                                self.panes
                                    .iter()
                                    .zip(bars)
                                    .enumerate()
                                    .map(|(i, (p, bar))| {
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .h_full()
                                            .flex()
                                            .flex_col()
                                            .when(i + 1 < n, |d| {
                                                d.border_r_1().border_color(t.line)
                                            })
                                            .children(bar)
                                            .child(div().flex_1().min_h_0().child(p.clone()))
                                    }),
                            ),
                        )
                    })
                    .children(self.progress(cx)),
            )
            .when_some(self.palette.as_ref().map(|p| p.0.clone()), |d, pal| {
                d.child(
                    div()
                        .id("palette-layer")
                        .absolute()
                        .inset_0()
                        .occlude()
                        .flex()
                        .flex_col()
                        .items_center()
                        .pt(px(60.))
                        .px_4()
                        .bg(gpui::rgba(0x00000033))
                        .on_mouse_down(
                            gpui::MouseButton::Left,
                            cx.listener(|this, _, window, cx| {
                                this.palette = None;
                                this.active_pane().read(cx).focus(window);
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
            .when_some(self.form.as_ref().map(|f| f.0.clone()), |d, form| {
                // The form over a dimmed window; nothing behind it takes clicks meanwhile.
                d.child(
                    div()
                        .id("form-layer")
                        .absolute()
                        .inset_0()
                        .occlude()
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(gpui::rgba(0x00000066))
                        .child(form),
                )
            })
    }
}

/// The colours for the look chosen in Settings, or the system's.
pub fn look(p: &Prefs, a: gpui::WindowAppearance) -> Theme {
    match p.look {
        Look::System => Theme::for_appearance(a),
        Look::Light => Theme::for_appearance(gpui::WindowAppearance::Light),
        Look::Dark => Theme::for_appearance(gpui::WindowAppearance::Dark),
    }
}
