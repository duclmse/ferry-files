//! A pane: one folder on one device (the computer, a phone or a server), as a list, with its own
//! history, selection, file commands and preview. Everything it does to files goes through the
//! folder's `Device`, on a background thread; the window (`app::Ferry`) is told what needs it
//! (`PaneEvent`): which pane is in use, copies, and changes other panes may show.

use crate::editor::{Editor, EditorEvent};
use crate::folder::{self, Entry, Sort, SortKey};
use crate::icons::Icon;
use crate::preview::Preview;
use crate::terminal::{TermEvent, TermView};
use crate::text_field::{FieldEvent, TextField};
use crate::theme::{theme, Theme};
use crate::widgets::{icon, icon_button, menu_box, menu_item, separator, word_button};
use ferry_core::device::{basename, dirname, join, Device};
use ferry_core::platform;
use ferry_core::state::AppState;
use ferry_core::undo::Undo;
use gpui::{
    actions, anchored, deferred, div, prelude::*, px, uniform_list, App, ClickEvent, Context,
    Entity, EventEmitter, FocusHandle, Focusable, KeyBinding, MouseButton, MouseDownEvent, Pixels,
    Point, ScrollStrategy, SharedString, Subscription, UniformListScrollHandle, Window,
};
use std::cell::Cell;
use std::collections::{BTreeSet, HashMap};
use std::rc::Rc;
use std::sync::Arc;

actions!(
    pane,
    [
        ToggleView,
        Back,
        Forward,
        Up,
        Refresh,
        Open,
        SelectNext,
        SelectPrev,
        ExtendNext,
        ExtendPrev,
        SelectAll,
        Rename,
        NewFolder,
        Delete,
        Copy,
        Cut,
        Paste,
        CopyToOther,
        MoveToOther,
        TogglePreview,
        Find,
        AddFav,
        OpenInTab,
        EditText,
        ToggleHidden,
        DeleteForever,
        TypePath,
        ToggleTerminal,
    ]
);

pub const CONTEXT: &str = "Pane";
/// Most a search of the subfolders finds, and how long it looks.
const SEARCH_MAX: usize = 1000;
const SEARCH_TIME: std::time::Duration = std::time::Duration::from_secs(20);
/// A tile in the thumbnail view, and the picture in it.
const TILE_W: f32 = 132.0;
/// Folders shown to the left in the column view, and how wide each column is.
const COLUMNS: usize = 3;
const COLUMN_W: f32 = 220.0;
const TILE_H: f32 = 150.0;
const PICTURE: f32 = 112.0;
/// Kinds of file that open in the editor, as in the Tauri app (`src/app/util.rs`), with code.
const TEXT_EXTS: &[&str] = &[
    "txt",
    "md",
    "markdown",
    "json",
    "xml",
    "html",
    "htm",
    "xhtml",
    "css",
    "js",
    "ts",
    "csv",
    "tsv",
    "log",
    "ini",
    "conf",
    "cfg",
    "yaml",
    "yml",
    "toml",
    "properties",
    "opf",
    "ncx",
    "svg",
    "srt",
    "vtt",
    "sh",
    "rs",
    "py",
    "c",
    "h",
    "cpp",
    "hpp",
    "java",
    "kt",
    "go",
    "rb",
    "php",
    "lua",
    "sql",
    "swift",
    "cs",
    "jsx",
    "tsx",
    "vue",
    "scss",
    "less",
    "bat",
    "ps1",
    "gradle",
];
/// Files bigger than this get no thumbnail (unless the system makes it), as in the Tauri app.
const THUMB_EXTS: &[&str] = &["jpg", "jpeg", "png", "gif", "webp", "bmp", "epub"];

/// How the files are shown.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum View {
    List,
    Thumbs,
    /// The folders it's in to the left, a column each, then its own files.
    Columns,
}

/// A file's thumbnail: being made, made, or none to be had.
enum Thumb {
    Asked,
    Got(Arc<gpui::Image>),
    None,
}
const ROW_H: f32 = 24.0;
const KIND_W: f32 = 110.0;
const DATE_W: f32 = 140.0;
const SIZE_W: f32 = 80.0;

pub fn bind_keys(cx: &mut App) {
    let c = Some(CONTEXT);
    cx.bind_keys([
        KeyBinding::new("alt-left", Back, c),
        KeyBinding::new("secondary-[", Back, c),
        KeyBinding::new("alt-right", Forward, c),
        KeyBinding::new("secondary-]", Forward, c),
        KeyBinding::new("alt-up", Up, c),
        KeyBinding::new("secondary-up", Up, c),
        KeyBinding::new("backspace", Up, c),
        KeyBinding::new("enter", Open, c),
        KeyBinding::new("secondary-down", Open, c),
        KeyBinding::new("down", SelectNext, c),
        KeyBinding::new("up", SelectPrev, c),
        KeyBinding::new("shift-down", ExtendNext, c),
        KeyBinding::new("shift-up", ExtendPrev, c),
        KeyBinding::new("secondary-a", SelectAll, c),
        KeyBinding::new("f2", Rename, c),
        KeyBinding::new("secondary-shift-n", NewFolder, c),
        KeyBinding::new("delete", Delete, c),
        KeyBinding::new("secondary-backspace", Delete, c),
        KeyBinding::new("secondary-c", Copy, c),
        KeyBinding::new("secondary-x", Cut, c),
        KeyBinding::new("secondary-v", Paste, c),
        KeyBinding::new("f5", CopyToOther, c),
        KeyBinding::new("f6", MoveToOther, c),
        KeyBinding::new("space", TogglePreview, c),
        KeyBinding::new("secondary-f", Find, c),
        KeyBinding::new("secondary-.", ToggleHidden, c),
        KeyBinding::new("shift-delete", DeleteForever, c),
        KeyBinding::new("shift-backspace", DeleteForever, c),
        KeyBinding::new("secondary-l", TypePath, c),
        KeyBinding::new("/", Find, c),
        KeyBinding::new("secondary-2", ToggleView, c),
        KeyBinding::new("ctrl-`", ToggleTerminal, c),
    ]);
}

/// What a pane tells the window.
pub enum PaneEvent {
    /// It was clicked or got the keyboard: commands go to it.
    Activated,
    /// Copy (or move, with `moving`) these paths on its device into the other pane's folder.
    ToOther { paths: Vec<String>, moving: bool },
    /// Put these paths on the app's clipboard, to paste into a folder.
    Clip { paths: Vec<String>, moving: bool },
    /// Paste the clipboard into this folder.
    Paste,
    /// Files in `dir` on `src` changed: panes showing it list it again.
    Changed { src: String, dir: String },
    /// Add this folder of the computer's to the Favourites.
    AddFav(String),
    /// What's remembered changed: the folder shown, the view.
    Moved,
    /// Open this folder (on the same device) in a new tab.
    OpenTab(String),
    /// An action that can be undone was done: what it was, and how.
    Did(String, Undo),
    /// Compare the panes (again); with whether by content, when that changed.
    Compare(Option<bool>),
    /// Stop comparing.
    CompareStop,
    /// Write these newer files over the other pane's older ones (backed up first).
    ReplaceOlder(Vec<String>),
    /// Rename these, several at once; the names in the folder are the second.
    RenameMany(Vec<Entry>, Vec<String>),
    /// Items dropped here: copy (or move) `paths` on `src` into `to_dir` on this pane's device.
    Drop {
        src: String,
        paths: Vec<String>,
        to_dir: String,
        moving: bool,
    },
}

/// Items dragged from a pane: what's on the move, and its picture under the pointer.
#[derive(Clone)]
pub struct Dragged {
    pub src: String,
    pub paths: Vec<String>,
}

impl Render for Dragged {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let words = match self.paths.as_slice() {
            [one] => basename(one).to_string(),
            many => format!("{} items", many.len()),
        };
        div()
            .px_2()
            .py_1()
            .rounded_md()
            .bg(t.side)
            .border_1()
            .border_color(t.accent)
            .text_color(t.text)
            .child(words)
    }
}

enum Edit {
    NewFolder(Entity<TextField>),
    Rename(String, Entity<TextField>),
}

enum Notice {
    Error(String),
    Done(String),
    Working(String),
    /// Delete these, once asked.
    Delete(Vec<Entry>),
    /// Delete these with no backup (the computer's only), once asked.
    DeleteForever(Vec<Entry>),
}

pub struct Pane {
    st: Arc<AppState>,
    /// "mac", or a connected device's id.
    pub src: String,
    dev: Arc<Device>,
    /// What the device is called, for messages.
    pub label: String,
    /// The folder shown, as an app path.
    pub path: String,
    back: Vec<(String, String)>,
    forward: Vec<(String, String)>,
    /// What's shown: the folder's files, those the filter lets through, or what a search found.
    entries: Vec<Entry>,
    /// The folder's files, all of them.
    all: Vec<Entry>,
    /// The filter box under the bar (⌘F): names with what's typed in them are shown.
    filter: Option<(Entity<TextField>, Subscription)>,
    filter_text: String,
    /// The filter's kind, size and time (indexes into ferry-core's `find::KINDS`, `SIZES` and
    /// `TIMES`).
    narrow: (usize, usize, usize),
    /// What a search of the subfolders found for, and whether it went through them all.
    found: Option<(String, bool)>,
    searching: bool,
    sort: Sort,
    pub view: View,
    /// Hidden files are shown (⌘.).
    hidden: bool,
    /// How much room the device has: its storages, as `Device::space` gives them.
    space: Vec<ferry_core::device::Space>,
    space_of: String,
    /// The path typed in place of the folder's buttons (⌘L).
    typing: Option<(Entity<TextField>, Subscription)>,
    /// A text file being edited, shown in place of the files.
    editor: Option<(Entity<Editor>, Subscription)>,
    /// A database file open, shown in place of the files.
    dbv: Option<(Entity<crate::db::DbView>, Subscription)>,
    /// A book open to read or edit, shown in place of the files.
    book: Option<(Entity<crate::books::BookView>, Subscription)>,
    /// A video or sound file playing, shown in place of the files.
    player: Option<(Entity<crate::player::PlayerView>, Subscription)>,
    /// The terminal under the files, and the device it runs on; kept running while hidden.
    term: Option<(Entity<TermView>, String, Subscription)>,
    term_on: bool,
    /// Thumbnails by path, made as their tiles come into view.
    thumbs: HashMap<String, Thumb>,
    /// The column view's columns to the left: the folders the shown one is in, nearest last,
    /// with their files.
    columns: Vec<(String, Vec<Entry>)>,
    /// How wide the thumbnail view was when last drawn, for how many tiles go in a row.
    view_width: Rc<Cell<f32>>,
    selected: BTreeSet<usize>,
    /// Where the keyboard's selection is, and where a shift-click extends from.
    cursor: Option<usize>,
    loading: bool,
    asked: u64,
    /// Give the keyboard to the editor (or back to the list) when next drawn.
    focus_next: bool,
    /// What fsd found anywhere on the computer, shown in place of the folder (a Search tab):
    /// the search. Going to a folder ends it.
    pub global: Option<String>,
    /// Results waiting for the folder being listed, to be shown in its place.
    pending_found: Option<(String, Vec<Entry>, bool)>,
    /// Selected once the folder is listed again: what was just made or renamed.
    pending_select: Option<String>,
    notice: Option<Notice>,
    /// While comparing: the folder compared and its items' marks against the other pane's.
    cmp: Option<(String, HashMap<String, &'static str>)>,
    /// Files were compared by content too.
    cmp_content: bool,
    /// While comparing, the items that are the same aren't shown.
    diff_only: bool,
    edit: Option<(Edit, Subscription)>,
    menu: Option<(Point<Pixels>, bool)>,
    pub active: bool,
    pub preview_on: bool,
    preview: Entity<Preview>,
    scroll: UniformListScrollHandle,
    focus: FocusHandle,
}

impl EventEmitter<PaneEvent> for Pane {}

impl Focusable for Pane {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Pane {
    pub fn new(st: Arc<AppState>, path: String, cx: &mut Context<Self>) -> Self {
        let dev = st.mac.clone();
        let preview = cx.new(|_| Preview::new());
        // The preview widened or narrowed is drawn again with the pane.
        cx.observe(&preview, |_, _, cx| cx.notify()).detach();
        let mut this = Pane {
            label: dev.label(),
            dev,
            st,
            src: "mac".into(),
            path,
            back: vec![],
            forward: vec![],
            entries: vec![],
            all: vec![],
            filter: None,
            filter_text: String::new(),
            narrow: (0, 0, 0),
            found: None,
            searching: false,
            sort: Sort::default(),
            view: View::List,
            editor: None,
            term: None,
            term_on: false,
            player: None,
            book: None,
            dbv: None,
            hidden: crate::settings::prefs(cx).hidden,
            space: vec![],
            space_of: String::new(),
            typing: None,
            thumbs: HashMap::new(),
            columns: vec![],
            view_width: Rc::new(Cell::new(0.0)),
            selected: BTreeSet::new(),
            cursor: None,
            loading: false,
            asked: 0,
            focus_next: false,
            pending_select: None,
            global: None,
            pending_found: None,
            notice: None,
            cmp: None,
            cmp_content: false,
            diff_only: false,
            edit: None,
            menu: None,
            active: false,
            preview_on: false,
            preview,
            scroll: UniformListScrollHandle::new(),
            focus: cx.focus_handle(),
        };
        this.load(cx);
        this
    }

    /// The device's key for the caches (thumbnails, previews): "mac", or its kind and name.
    fn cache_key(&self) -> String {
        if self.src == "mac" {
            "mac".into()
        } else {
            format!("{}:{}", self.dev.kind(), self.dev.label())
        }
    }

    pub fn focus(&self, window: &mut Window) {
        window.focus(&self.focus);
    }

    /// Shows `path` on `src` (the history remembers where it was).
    pub fn go(&mut self, src: &str, path: String, cx: &mut Context<Self>) {
        if src == self.src && path == self.path {
            return;
        }
        let was = (self.src.clone(), self.path.clone());
        if self.switch(src, path, cx) {
            self.back.push(was);
            self.forward.clear();
        }
    }

    /// Changes device and folder without touching the history. False when the device isn't
    /// connected any more.
    fn switch(&mut self, src: &str, path: String, cx: &mut Context<Self>) -> bool {
        match self.st.source(Some(src)) {
            Ok(dev) => {
                if src != self.src {
                    self.label = dev.label();
                    self.dev = dev;
                    self.src = src.to_string();
                }
                self.path = path;
                self.load(cx);
                true
            }
            Err(why) => {
                self.notice = Some(Notice::Error(why));
                cx.notify();
                false
            }
        }
    }

    /// A device went: a pane showing it goes back to the computer's home folder.
    pub fn device_gone(&mut self, src: &str, home: String, cx: &mut Context<Self>) {
        self.back.retain(|(s, _)| s != src);
        self.forward.retain(|(s, _)| s != src);
        if self.src == src {
            self.switch("mac", home, cx);
        }
    }

    /// Lists the folder again, away from the UI thread.
    pub fn load(&mut self, cx: &mut Context<Self>) {
        cx.emit(PaneEvent::Moved);
        // Gone to another folder: the marks were for the one before.
        if self.cmp.as_ref().is_some_and(|c| c.0 != self.path) {
            self.cmp = None;
            self.diff_only = false;
            cx.emit(PaneEvent::CompareStop);
        }
        self.asked += 1;
        let asked = self.asked;
        let (dev, path) = (self.dev.clone(), self.path.clone());
        let columns = self.view == View::Columns;
        let hidden = self.hidden;
        self.want_space(cx);
        self.loading = true;
        self.menu = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let (read, left) = cx
                .background_executor()
                .spawn(async move {
                    // The column view also lists the folders this one is in, up to COLUMNS.
                    let mut left = vec![];
                    if columns {
                        let mut at = path.clone();
                        while at != "/" && left.len() < COLUMNS {
                            at = dirname(&at);
                            let mut es = folder::read(&dev, &at).unwrap_or_default();
                            folder::sort(&mut es, Sort::default());
                            left.push((at.clone(), es));
                        }
                        left.reverse();
                    }
                    (folder::read_with(&dev, &path, hidden), left)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.asked != asked {
                    return;
                }
                this.columns = left;
                this.loading = false;
                let chosen: Vec<String> = match this.pending_select.take() {
                    Some(p) => vec![p],
                    None => this.chosen().into_iter().map(|e| e.path).collect(),
                };
                match read {
                    Ok(mut entries) => {
                        folder::sort(&mut entries, this.sort);
                        this.all = entries;
                        this.found = None;
                        this.global = None;
                        this.refilter();
                        if let Some((q, found, complete)) = this.pending_found.take() {
                            this.put_found(q, found, complete);
                        }
                        if matches!(this.notice, Some(Notice::Error(_))) {
                            this.notice = None;
                        }
                    }
                    Err(e) => {
                        this.all.clear();
                        this.entries.clear();
                        this.notice = Some(Notice::Error(e));
                    }
                }
                // What was selected stays selected, where it still is.
                this.selected = this
                    .entries
                    .iter()
                    .enumerate()
                    .filter(|(_, e)| chosen.contains(&e.path))
                    .map(|(i, _)| i)
                    .collect();
                this.cursor = this.selected.iter().next().copied();
                match this.cursor {
                    Some(i) => this.scroll.scroll_to_item(i, ScrollStrategy::Center),
                    None => this.scroll.scroll_to_item(0, ScrollStrategy::Top),
                }
                this.show_preview(cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn chosen(&self) -> Vec<Entry> {
        self.selected
            .iter()
            .filter_map(|&i| self.entries.get(i).cloned())
            .collect()
    }

    fn show_preview(&mut self, cx: &mut Context<Self>) {
        if !self.preview_on {
            return;
        }
        let one = (self.selected.len() == 1)
            .then(|| self.chosen().into_iter().next())
            .flatten();
        let (key, dev) = (self.cache_key(), self.dev.clone());
        self.preview.update(cx, |p, cx| p.show(key, dev, one, cx));
    }

    fn back(&mut self, _: &Back, _: &mut Window, cx: &mut Context<Self>) {
        if let Some((src, path)) = self.back.pop() {
            let was = (self.src.clone(), self.path.clone());
            if self.switch(&src, path, cx) {
                self.forward.push(was);
            }
        }
    }

    fn forward(&mut self, _: &Forward, _: &mut Window, cx: &mut Context<Self>) {
        if let Some((src, path)) = self.forward.pop() {
            let was = (self.src.clone(), self.path.clone());
            if self.switch(&src, path, cx) {
                self.back.push(was);
            }
        }
    }

    fn up(&mut self, _: &Up, _: &mut Window, cx: &mut Context<Self>) {
        if self.path != "/" {
            let src = self.src.clone();
            self.go(&src, dirname(&self.path), cx);
        }
    }

    fn refresh(&mut self, _: &Refresh, _: &mut Window, cx: &mut Context<Self>) {
        self.load(cx);
    }

    fn open(&mut self, _: &Open, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(i) = self.cursor {
            self.open_entry(i, cx);
        }
    }

    /// Whether a file of this name opens in the editor rather than its own app.
    fn edits_as_text(name: &str) -> bool {
        let x = name
            .rsplit_once('.')
            .map(|(_, x)| x.to_lowercase())
            .unwrap_or_default();
        TEXT_EXTS.contains(&x.as_str())
    }

    /// Opens a folder here; a file in the computer's app for it (a phone's file: a copy of it, as
    /// the Tauri app does, so changes don't go back to the phone).
    fn open_entry(&mut self, i: usize, cx: &mut Context<Self>) {
        let Some(e) = self.entries.get(i).cloned() else {
            return;
        };
        if e.dir {
            let src = self.src.clone();
            self.go(&src, e.path, cx);
            return;
        }
        if Self::edits_as_text(&e.name) && e.size <= crate::editor::TEXT_MAX {
            self.open_editor(e.path, cx);
            return;
        }
        if crate::db::opens(&e.name) {
            let (dev, mac) = (self.dev.clone(), self.src == "mac");
            let v = cx.new(|cx| crate::db::DbView::new(dev, e.path.clone(), mac, cx));
            let sub = cx.subscribe(&v, |this, _, _: &crate::db::DbEvent, cx| {
                this.dbv = None;
                this.focus_next = true;
                cx.notify();
            });
            self.dbv = Some((v, sub));
            cx.notify();
            return;
        }
        if e.name.to_lowercase().ends_with(".epub") {
            self.open_book(e.path, cx);
            return;
        }
        if crate::player::plays(&e.name) && ferry_core::preview::ffmpeg::tools().is_some() {
            let (dev, mac) = (self.dev.clone(), self.src == "mac");
            let v = cx.new(|cx| {
                crate::player::PlayerView::new(dev, e.path.clone(), e.size, mac, e.name.clone(), cx)
            });
            let sub = cx.subscribe(&v, |this, _, _: &crate::player::PlayerEvent, cx| {
                this.player = None;
                this.focus_next = true;
                cx.notify();
            });
            self.player = Some((v, sub));
            cx.notify();
            return;
        }
        let (dev, mac) = (self.dev.clone(), self.src == "mac");
        self.work(
            format!("Opening {}", e.name),
            move || {
                let local = ferry_core::files::local_copy(&dev, mac, &e.path)?;
                platform::open(&local)?;
                Ok(None)
            },
            cx,
        );
    }

    fn select_only(&mut self, i: usize, cx: &mut Context<Self>) {
        self.selected = BTreeSet::from([i]);
        self.cursor = Some(i);
        self.show_preview(cx);
        cx.notify();
    }

    fn step(&mut self, down: bool, extend: bool, cx: &mut Context<Self>) {
        if self.entries.is_empty() {
            return;
        }
        let last = self.entries.len() - 1;
        let i = match (self.cursor, down) {
            (None, _) => 0,
            (Some(i), true) => (i + 1).min(last),
            (Some(i), false) => i.saturating_sub(1),
        };
        if extend {
            self.selected.insert(i);
            self.cursor = Some(i);
            self.show_preview(cx);
            cx.notify();
        } else {
            self.select_only(i, cx);
        }
        self.scroll.scroll_to_item(
            i,
            if down {
                ScrollStrategy::Bottom
            } else {
                ScrollStrategy::Top
            },
        );
    }

    fn select_next(&mut self, _: &SelectNext, _: &mut Window, cx: &mut Context<Self>) {
        self.step(true, false, cx);
    }

    fn select_prev(&mut self, _: &SelectPrev, _: &mut Window, cx: &mut Context<Self>) {
        self.step(false, false, cx);
    }

    fn extend_next(&mut self, _: &ExtendNext, _: &mut Window, cx: &mut Context<Self>) {
        self.step(true, true, cx);
    }

    fn extend_prev(&mut self, _: &ExtendPrev, _: &mut Window, cx: &mut Context<Self>) {
        self.step(false, true, cx);
    }

    fn select_all(&mut self, _: &SelectAll, _: &mut Window, cx: &mut Context<Self>) {
        self.selected = (0..self.entries.len()).collect();
        self.show_preview(cx);
        cx.notify();
    }

    /// A click on row `i`: selects it, adds or takes it away (⌘ or Ctrl), or selects up to it
    /// (shift); a double click opens it.
    fn click_row(&mut self, i: usize, ev: &ClickEvent, cx: &mut Context<Self>) {
        cx.emit(PaneEvent::Activated);
        let m = ev.modifiers();
        if ev.click_count() >= 2 {
            self.open_entry(i, cx);
            return;
        }
        if m.shift {
            let from = self.cursor.unwrap_or(i);
            let (a, b) = (from.min(i), from.max(i));
            self.selected = (a..=b).collect();
        } else if m.secondary() {
            if !self.selected.remove(&i) {
                self.selected.insert(i);
            }
            self.cursor = Some(i);
        } else {
            self.selected = BTreeSet::from([i]);
            self.cursor = Some(i);
        }
        self.show_preview(cx);
        cx.notify();
    }

    fn sort_by(&mut self, key: SortKey, cx: &mut Context<Self>) {
        let chosen: Vec<String> = self.chosen().into_iter().map(|e| e.path).collect();
        self.sort = self.sort.clicked(key);
        folder::sort(&mut self.all, self.sort);
        folder::sort(&mut self.entries, self.sort);
        self.selected = self
            .entries
            .iter()
            .enumerate()
            .filter(|(_, e)| chosen.contains(&e.path))
            .map(|(i, _)| i)
            .collect();
        self.cursor = self.selected.iter().next().copied();
        cx.notify();
    }

    /// Runs `job` (slow: it touches the device) in the background, saying `doing` meanwhile;
    /// then shows its message (or error) and lists the folder again, telling other panes.
    fn work(
        &mut self,
        doing: String,
        job: impl FnOnce() -> Result<Option<String>, String> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        self.work_then(doing, move || job().map(|m| (m, None)), None, cx);
    }

    /// As `work`, for an action that can be undone (the job says how, when it was done); then
    /// `select` (a path) is selected, when it's there: what was made or renamed.
    #[allow(clippy::type_complexity)]
    fn work_then(
        &mut self,
        doing: String,
        job: impl FnOnce() -> Result<(Option<String>, Option<(String, Undo)>), String> + Send + 'static,
        select: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.notice = Some(Notice::Working(doing));
        cx.notify();
        cx.spawn(async move |this, cx| {
            let done = cx.background_executor().spawn(async move { job() }).await;
            let _ = this.update(cx, |this, cx| {
                let worked = done.is_ok();
                this.notice = match done {
                    Ok((m, undo)) => {
                        if let Some((what, u)) = undo {
                            cx.emit(PaneEvent::Did(what, u));
                        }
                        m.map(Notice::Done)
                    }
                    Err(e) => Some(Notice::Error(e)),
                };
                if let Some(p) = select.filter(|_| worked) {
                    this.selected.clear();
                    this.pending_select = Some(p);
                }
                this.changed(cx);
            });
        })
        .detach();
    }

    /// The folder changed: list it again, and tell the panes that show it.
    fn changed(&mut self, cx: &mut Context<Self>) {
        self.load(cx);
        cx.emit(PaneEvent::Changed {
            src: self.src.clone(),
            dir: self.path.clone(),
        });
    }

    fn start_edit(&mut self, edit: Edit, window: &mut Window, cx: &mut Context<Self>) {
        let field = match &edit {
            Edit::NewFolder(f) | Edit::Rename(_, f) => f.clone(),
        };
        let sub = cx.subscribe_in(&field, window, |this, _, ev: &FieldEvent, window, cx| {
            match ev {
                FieldEvent::Submit(text) => this.finish_edit(text.trim().to_string(), cx),
                FieldEvent::Cancel => {
                    this.edit = None;
                    cx.notify();
                }
                FieldEvent::Changed(_) => return,
            }
            // The keys go back to the list.
            this.focus(window);
        });
        window.focus(&field.focus_handle(cx));
        self.edit = Some((edit, sub));
        cx.notify();
    }

    fn new_folder(&mut self, _: &NewFolder, window: &mut Window, cx: &mut Context<Self>) {
        let name = "New folder";
        let field = cx.new(|cx| TextField::new(name, 0..name.len(), cx));
        self.start_edit(Edit::NewFolder(field), window, cx);
    }

    fn rename(&mut self, _: &Rename, window: &mut Window, cx: &mut Context<Self>) {
        let chosen = self.chosen();
        if chosen.len() > 1 && self.found.is_none() {
            let names = self.all.iter().map(|e| e.name.clone()).collect();
            cx.emit(PaneEvent::RenameMany(chosen, names));
            return;
        }
        let [e] = chosen.as_slice() else {
            return;
        };
        // The name without its extension is selected, to type a new one over it.
        let stem = match e.name.rfind('.') {
            Some(0) | None => e.name.len(),
            Some(i) if e.dir => e.name.len().max(i),
            Some(i) => i,
        };
        let field = cx.new(|cx| TextField::new(&e.name, 0..stem, cx));
        self.start_edit(Edit::Rename(e.path.clone(), field), window, cx);
    }

    fn finish_edit(&mut self, name: String, cx: &mut Context<Self>) {
        let Some((edit, _)) = self.edit.take() else {
            return;
        };
        if name.is_empty() {
            cx.notify();
            return;
        }
        if name.contains('/') || name.contains('\\') {
            self.notice = Some(Notice::Error(format!(
                "A name can't have / or \\ in it: {name}"
            )));
            cx.notify();
            return;
        }
        let dev = self.dev.clone();
        match edit {
            Edit::NewFolder(_) => {
                let at = join(&self.path, &name);
                let made = at.clone();
                let src = self.src.clone();
                self.work_then(
                    format!("Making {name}"),
                    move || {
                        dev.mkdir(&at).map_err(|e| e.to_string())?;
                        let u = Undo::Create {
                            src,
                            path: at,
                            folder: true,
                        };
                        Ok((None, Some((format!("New folder {name}"), u))))
                    },
                    Some(made),
                    cx,
                );
            }
            Edit::Rename(path, _) => {
                if basename(&path) == name {
                    cx.notify();
                    return;
                }
                let renamed = join(&dirname(&path), &name);
                let src = self.src.clone();
                self.work_then(
                    format!("Renaming to {name}"),
                    move || {
                        let now = dev.rename(&path, &name).map_err(|e| e.to_string())?;
                        let old = basename(&path).to_string();
                        let what = format!("Renamed {old} to {name}");
                        let u = Undo::Renames {
                            src,
                            items: vec![(now, old)],
                        };
                        Ok((None, Some((what, u))))
                    },
                    Some(renamed),
                    cx,
                );
            }
        }
    }

    fn delete(&mut self, _: &Delete, _: &mut Window, cx: &mut Context<Self>) {
        let chosen = self.chosen();
        if !chosen.is_empty() {
            self.notice = Some(Notice::Delete(chosen));
            cx.notify();
        }
    }

    /// Deletes each item in turn, stopping at the first error, as the Tauri app does: on the
    /// computer to the Trash, or where there's none, as on a phone: files backed up first,
    /// folders only when empty (`Device::remove`).
    fn delete_now(&mut self, items: Vec<Entry>, cx: &mut Context<Self>) {
        let (dev, mac, place) = (self.dev.clone(), self.src == "mac", self.label.clone());
        let src = self.src.clone();
        let n = items.len();
        self.work_then(
            format!("Deleting {n} {}", if n == 1 { "item" } else { "items" }),
            move || {
                let mut trashed = 0;
                // What was deleted with a backup can be put back (what went to the Trash comes
                // back from there).
                let mut gone: Vec<(String, bool, Option<String>)> = vec![];
                for e in &items {
                    if mac && dev.trash(&e.path).map_err(|e| e.to_string())? {
                        trashed += 1;
                        continue;
                    }
                    let b = dev.remove(&e.path).map_err(|e| e.to_string())?;
                    gone.push((e.path.clone(), e.dir, b));
                }
                let what = match items.as_slice() {
                    [e] => e.name.clone(),
                    _ => format!("{n} items"),
                };
                let backed = gone.iter().any(|g| g.2.is_some());
                let note = if trashed == n {
                    format!("Moved {what} to the {}.", trash_name())
                } else if backed {
                    format!(
                        "Deleted {what} from {place}. Backups are kept on {}.",
                        platform::COMPUTER
                    )
                } else {
                    format!("Deleted {what} from {place}.")
                };
                let undo = (!gone.is_empty()).then(|| {
                    (
                        format!("Deleted {what} from {place}"),
                        Undo::Delete { src, items: gone },
                    )
                });
                Ok((Some(note), undo))
            },
            None,
            cx,
        );
    }

    fn paths(&self) -> Vec<String> {
        self.chosen().into_iter().map(|e| e.path).collect()
    }

    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        let paths = self.paths();
        if !paths.is_empty() {
            cx.emit(PaneEvent::Clip {
                paths,
                moving: false,
            });
        }
    }

    fn cut(&mut self, _: &Cut, _: &mut Window, cx: &mut Context<Self>) {
        let paths = self.paths();
        if !paths.is_empty() {
            cx.emit(PaneEvent::Clip {
                paths,
                moving: true,
            });
        }
    }

    fn paste(&mut self, _: &Paste, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(PaneEvent::Paste);
    }

    fn copy_to_other(&mut self, _: &CopyToOther, _: &mut Window, cx: &mut Context<Self>) {
        let paths = self.paths();
        if !paths.is_empty() {
            cx.emit(PaneEvent::ToOther {
                paths,
                moving: false,
            });
        }
    }

    fn move_to_other(&mut self, _: &MoveToOther, _: &mut Window, cx: &mut Context<Self>) {
        let paths = self.paths();
        if !paths.is_empty() {
            cx.emit(PaneEvent::ToOther {
                paths,
                moving: true,
            });
        }
    }

    fn toggle_preview(&mut self, _: &TogglePreview, _: &mut Window, cx: &mut Context<Self>) {
        self.preview_on = !self.preview_on;
        cx.emit(PaneEvent::Moved);
        self.show_preview(cx);
        cx.notify();
    }

    /// The paths of the items picked.
    pub fn chosen_paths(&self) -> Vec<String> {
        self.chosen().into_iter().map(|e| e.path).collect()
    }

    /// Edits `path`, a file of the computer's, in the pane, showing its folder.
    pub fn edit_file(&mut self, path: String, cx: &mut Context<Self>) {
        let dir = dirname(&path);
        if self.src != "mac" || self.path != dir {
            self.go("mac", dir, cx);
        }
        self.open_editor(path, cx);
    }

    /// What dragging item `i` takes: the items picked, when it's one of them, else it alone.
    fn dragged(&self, i: usize) -> Dragged {
        let paths = if self.selected.contains(&i) {
            self.chosen_paths()
        } else {
            self.entries
                .get(i)
                .map(|e| vec![e.path.clone()])
                .unwrap_or_default()
        };
        Dragged {
            src: self.src.clone(),
            paths,
        }
    }

    /// Items dropped into `dir` (here, or a folder in it): moved on the same device, else copied.
    /// On the Mac ⌥ copies and ⌘ moves; elsewhere Ctrl copies and Shift moves, as in File
    /// Explorer.
    fn dropped(&mut self, d: &Dragged, dir: String, window: &mut Window, cx: &mut Context<Self>) {
        // Not into one of the dragged folders, nor into the folder they're already in.
        if d.src == self.src
            && d.paths
                .iter()
                .any(|p| dir == *p || dir.starts_with(&format!("{p}/")) || dirname(p) == dir)
        {
            return;
        }
        let m = window.modifiers();
        let (copy, mv) = if cfg!(target_os = "macos") {
            (m.alt, m.platform)
        } else {
            (m.control, m.shift)
        };
        let moving = !copy && (mv || d.src == self.src);
        cx.emit(PaneEvent::Drop {
            src: d.src.clone(),
            paths: d.paths.clone(),
            to_dir: dir,
            moving,
        });
    }

    /// Files dropped from the system's file manager: copied here.
    fn dropped_outside(&mut self, paths: &gpui::ExternalPaths, cx: &mut Context<Self>) {
        let paths: Vec<String> = paths
            .paths()
            .iter()
            .map(|p| ferry_core::platform::app_path(p))
            .collect();
        if paths.is_empty() {
            return;
        }
        cx.emit(PaneEvent::Drop {
            src: "mac".into(),
            paths,
            to_dir: self.path.clone(),
            moving: false,
        });
    }

    /// Shows a database session opened elsewhere (a server's) in place of the files.
    pub fn open_db_session(
        &mut self,
        session: std::sync::Arc<dyn ferry_core::db::Session>,
        allow: bool,
        title: String,
        cx: &mut Context<Self>,
    ) {
        let mac = self.st.mac.clone();
        let v = cx.new(|cx| crate::db::DbView::from_session(mac, session, allow, title, cx));
        let sub = cx.subscribe(&v, |this, _, _: &crate::db::DbEvent, cx| {
            this.dbv = None;
            this.focus_next = true;
            cx.notify();
        });
        self.dbv = Some((v, sub));
        cx.notify();
    }

    /// Opens the book at `path` (on this pane's device) to read or edit, in place of the files.
    pub fn open_book(&mut self, path: String, cx: &mut Context<Self>) {
        let (dev, key) = (self.dev.clone(), self.cache_key());
        let v = cx.new(|cx| crate::books::BookView::new(dev, key, path, cx));
        let sub = cx.subscribe(&v, |this, _, ev: &crate::books::BookEvent, cx| match ev {
            crate::books::BookEvent::Close => {
                this.book = None;
                this.focus_next = true;
                cx.notify();
            }
            crate::books::BookEvent::Saved => this.load(cx),
        });
        self.book = Some((v, sub));
        cx.notify();
    }

    /// Shows what fsd found for `query` (anywhere on the computer) in place of the folder, once
    /// the folder being listed is in.
    pub fn show_found(
        &mut self,
        query: String,
        found: Vec<Entry>,
        complete: bool,
        cx: &mut Context<Self>,
    ) {
        if self.loading {
            self.pending_found = Some((query, found, complete));
        } else {
            self.put_found(query, found, complete);
        }
        cx.notify();
    }

    fn put_found(&mut self, query: String, found: Vec<Entry>, complete: bool) {
        let n = found.len();
        self.entries = found;
        self.found = Some((query.clone(), complete));
        self.selected.clear();
        self.cursor = None;
        self.notice = Some(Notice::Done(format!(
            "{n} found on this computer for {query}{}.",
            if complete { "" } else { " (the first ones)" }
        )));
        self.global = Some(query);
    }

    /// Whether hidden files are shown.
    pub fn hidden(&self) -> bool {
        self.hidden
    }

    /// Shows `path` on `src` selected, in its folder.
    pub fn show_file(&mut self, src: &str, path: String, cx: &mut Context<Self>) {
        let dir = dirname(&path);
        self.pending_select = Some(path);
        if src == self.src && dir == self.path {
            self.load(cx);
        } else {
            self.go(src, dir, cx);
        }
    }

    /// Marks for this folder's items against the other pane's (`transfer::Marks`), or None to
    /// stop comparing; `content` says whether files were compared by their bytes too.
    pub fn set_marks(
        &mut self,
        marks: Option<HashMap<String, &'static str>>,
        content: bool,
        cx: &mut Context<Self>,
    ) {
        self.cmp = marks.map(|m| (self.path.clone(), m));
        self.cmp_content = content;
        if self.cmp.is_none() {
            self.diff_only = false;
        }
        self.refilter();
        cx.notify();
    }

    pub fn comparing(&self) -> bool {
        self.cmp.is_some()
    }

    /// What's shown again: the filter's matches, without the same items when only differences
    /// are wanted.
    fn refilter(&mut self) {
        let mut v = filtered(&self.all, &self.filter_text);
        if self.narrow != (0, 0, 0) && self.filter.is_some() {
            let now = chrono::Utc::now().timestamp();
            v.retain(|e| ferry_core::files::find::narrowed_to(e, self.narrow, now));
        }
        if let (true, Some((_, m))) = (self.diff_only, &self.cmp) {
            v.retain(|e| m.get(&e.name).is_none_or(|x| *x != "same"));
        }
        self.entries = v;
    }

    /// The mark of an item of this folder, while comparing.
    fn mark_of(&self, e: &Entry) -> Option<&'static str> {
        let (dir, m) = self.cmp.as_ref()?;
        if dirname(&e.path) != *dir {
            return None;
        }
        m.get(&e.name).copied()
    }

    /// The paths of the items marked `mark` (files only, unless `folders`).
    fn marked(&self, mark: &str, folders: bool) -> Vec<String> {
        self.all
            .iter()
            .filter(|e| (folders || !e.dir) && self.mark_of(e) == Some(mark))
            .map(|e| e.path.clone())
            .collect()
    }

    /// Above the files while comparing: counts, Differences only, By content, and copying across.
    fn compare_bar(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let (_, m) = self.cmp.as_ref()?;
        let t = theme(cx);
        let count = |mark: &str| m.values().filter(|x| **x == mark).count();
        let mut parts = vec![];
        for (mark, what) in [
            ("only", "only here"),
            ("newer", "newer here"),
            ("older", "older here"),
            ("differs", "different"),
            ("same", "the same"),
        ] {
            let n = count(mark);
            if n > 0 {
                parts.push(format!("{n} {what}"));
            }
        }
        let summary = if parts.is_empty() {
            "Both folders are empty.".to_string()
        } else {
            parts.join(" · ")
        };
        let only = self.marked("only", true);
        let newer = self.marked("newer", false);
        let toggle = |id: &'static str, on: bool, words: &'static str| {
            div()
                .id(id)
                .flex()
                .flex_row()
                .items_center()
                .gap_1()
                .child(crate::widgets::check_box(on, t))
                .child(words)
        };
        Some(
            div()
                .flex()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap_2()
                .px_2()
                .py_1()
                .border_b_1()
                .border_color(t.line)
                .bg(t.side)
                .text_sm()
                .child(
                    div()
                        .id("cmp-summary")
                        .text_color(t.muted)
                        .child(summary)
                        .tooltip(|_, cx| {
                            crate::widgets::Tip::view(
                                "Blue: only here. Green: newer here. Orange: older here. Red: \
                                 different. Faded: the same."
                                    .into(),
                                cx,
                            )
                        }),
                )
                .child(
                    toggle("cmp-diff", self.diff_only, "Differences only").on_click(cx.listener(
                        |this, _, _, cx| {
                            this.diff_only = !this.diff_only;
                            this.refilter();
                            this.selected.clear();
                            this.cursor = None;
                            cx.notify();
                        },
                    )),
                )
                .child(
                    toggle("cmp-content", self.cmp_content, "By content").on_click(cx.listener(
                        |this, _, _, cx| cx.emit(PaneEvent::Compare(Some(!this.cmp_content))),
                    )),
                )
                .child(div().flex_1())
                .when(!only.is_empty(), |d| {
                    let n = only.len();
                    d.child(word_button(
                        "cmp-copy",
                        Some(Icon::Copy),
                        format!("Copy {n} only here across"),
                        false,
                        t,
                        cx.listener(move |_, _, _, cx| {
                            cx.emit(PaneEvent::ToOther {
                                paths: only.clone(),
                                moving: false,
                            })
                        }),
                    ))
                })
                .when(!newer.is_empty(), |d| {
                    let n = newer.len();
                    d.child(word_button(
                        "cmp-replace",
                        Some(Icon::Copy),
                        format!("Replace {n} older across"),
                        false,
                        t,
                        cx.listener(move |_, _, _, cx| {
                            cx.emit(PaneEvent::ReplaceOlder(newer.clone()))
                        }),
                    ))
                })
                .child(icon_button(
                    "cmp-again",
                    Icon::Refresh,
                    "Compare again",
                    true,
                    t,
                    cx.listener(|_, _, _, cx| cx.emit(PaneEvent::Compare(None))),
                ))
                .child(icon_button(
                    "cmp-done",
                    Icon::Close,
                    "Stop comparing",
                    true,
                    t,
                    cx.listener(|_, _, _, cx| cx.emit(PaneEvent::CompareStop)),
                ))
                .into_any_element(),
        )
    }

    /// Says something in the pane's notice line: a transfer's result, an error.
    pub fn tell(&mut self, words: String, error: bool, cx: &mut Context<Self>) {
        self.notice = Some(if error {
            Notice::Error(words)
        } else {
            Notice::Done(words)
        });
        cx.notify();
    }

    fn right_click(&mut self, i: Option<usize>, ev: &MouseDownEvent, cx: &mut Context<Self>) {
        cx.emit(PaneEvent::Activated);
        if let Some(i) = i {
            if !self.selected.contains(&i) {
                self.selected = BTreeSet::from([i]);
                self.cursor = Some(i);
                self.show_preview(cx);
            }
        } else {
            self.selected.clear();
            self.show_preview(cx);
        }
        self.menu = Some((ev.position, i.is_some()));
        cx.notify();
    }

    /// Opens the filter box (or goes back to it), as ⌘F does in the Tauri app.
    fn find(&mut self, _: &Find, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((f, _)) = &self.filter {
            window.focus(&f.focus_handle(cx));
            return;
        }
        let text = self.filter_text.clone();
        let field = cx.new(|cx| {
            let mut f = TextField::new(&text, 0..text.len(), cx);
            f.set_hint("Filter by name; Enter searches the subfolders too");
            f
        });
        let sub = cx.subscribe_in(
            &field,
            window,
            |this, _, ev: &FieldEvent, window, cx| match ev {
                FieldEvent::Changed(text) => {
                    this.filter_text = text.clone();
                    this.found = None;
                    this.refilter();
                    this.selected.clear();
                    this.cursor = None;
                    this.scroll.scroll_to_item(0, ScrollStrategy::Top);
                    cx.notify();
                }
                FieldEvent::Submit(text) => this.search(text.trim().to_string(), cx),
                FieldEvent::Cancel => {
                    this.close_filter(cx);
                    this.focus(window);
                }
            },
        );
        window.focus(&field.focus_handle(cx));
        self.filter = Some((field, sub));
        cx.notify();
    }

    /// Takes the filter away: the whole folder shows again.
    fn close_filter(&mut self, cx: &mut Context<Self>) {
        self.filter = None;
        self.filter_text.clear();
        self.found = None;
        self.refilter();
        self.selected.clear();
        self.cursor = None;
        cx.notify();
    }

    /// Searches the folder and its subfolders for names with `text` in them (* and ? match any
    /// run of characters and any one): an Everything server's own index when it has one, else by
    /// walking the folders (ferry-core's `files::find`, as the Tauri app's library does).
    fn search(&mut self, text: String, cx: &mut Context<Self>) {
        if text.is_empty() {
            return;
        }
        let (dev, dir) = (self.dev.clone(), self.path.clone());
        self.searching = true;
        self.asked += 1;
        let asked = self.asked;
        cx.notify();
        let q = text.clone();
        cx.spawn(async move |this, cx| {
            let found = cx
                .background_executor()
                .spawn(async move {
                    match dev.search(&dir, &q, false, false, false, SEARCH_MAX) {
                        Some(r) => r.map_err(|e| e.to_string()),
                        None => {
                            let m = ferry_core::files::find::find_in(
                                &dev,
                                &dir,
                                &ferry_core::files::find::Query::text(&q),
                                false,
                                SEARCH_MAX,
                                SEARCH_TIME,
                            );
                            Ok((m.entries, m.complete))
                        }
                    }
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.asked != asked {
                    return;
                }
                this.searching = false;
                match found {
                    Ok((mut entries, complete)) => {
                        folder::sort(&mut entries, this.sort);
                        this.entries = entries;
                        this.found = Some((text, complete));
                        this.selected.clear();
                        this.cursor = None;
                        this.scroll.scroll_to_item(0, ScrollStrategy::Top);
                    }
                    Err(e) => this.notice = Some(Notice::Error(e)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn filter_line(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let (field, _) = self.filter.as_ref()?;
        let t = theme(cx);
        let words = if self.searching {
            Some("Searching…".to_string())
        } else {
            self.found.as_ref().map(|(q, complete)| {
                let n = self.entries.len();
                format!(
                    "{n} found for {q}{}",
                    if *complete {
                        ""
                    } else {
                        ", the first ones only"
                    }
                )
            })
        };
        Some(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .px_2()
                .py_1()
                .border_b_1()
                .border_color(t.line)
                .bg(t.side)
                .child(icon(Icon::Search, t.muted))
                .child(div().flex_1().child(field.clone()))
                .when_some(words, |d, w| {
                    d.child(div().text_xs().text_color(t.muted).child(w))
                })
                .children(
                    [
                        (
                            0usize,
                            ferry_core::files::find::KINDS
                                .iter()
                                .map(|x| x.0)
                                .collect::<Vec<_>>(),
                        ),
                        (
                            1,
                            ferry_core::files::find::SIZES.iter().map(|x| x.0).collect(),
                        ),
                        (
                            2,
                            ferry_core::files::find::TIMES.iter().map(|x| x.0).collect(),
                        ),
                    ]
                    .into_iter()
                    .map(|(which, names)| {
                        let at = [self.narrow.0, self.narrow.1, self.narrow.2][which];
                        let on = at > 0;
                        div()
                            .id(("narrow", which))
                            .px_2()
                            .h(px(22.))
                            .flex()
                            .items_center()
                            .rounded_md()
                            .border_1()
                            .border_color(if on { t.accent } else { t.line })
                            .when(on, |d| d.bg(t.selected))
                            .text_xs()
                            .child(names[at])
                            .tooltip(|_, cx| {
                                crate::widgets::Tip::view(
                                    "Click for the next choice, right-click for the one before"
                                        .into(),
                                    cx,
                                )
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.step_narrow(which, names.len(), true, cx)
                            }))
                            .on_mouse_down(
                                MouseButton::Right,
                                cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    let n = match which {
                                        0 => ferry_core::files::find::KINDS.len(),
                                        1 => ferry_core::files::find::SIZES.len(),
                                        _ => ferry_core::files::find::TIMES.len(),
                                    };
                                    this.step_narrow(which, n, false, cx)
                                }),
                            )
                    }),
                )
                .child(icon_button(
                    "replace-shown",
                    Icon::Rename,
                    "Rename the items shown (Replace with)",
                    !self.entries.is_empty() && self.found.is_none(),
                    t,
                    cx.listener(|this, _, _, cx| {
                        let names = this.all.iter().map(|e| e.name.clone()).collect();
                        cx.emit(PaneEvent::RenameMany(this.entries.clone(), names));
                    }),
                ))
                .child(icon_button(
                    "search-sub",
                    Icon::Search,
                    "Search the subfolders too (Enter)",
                    !self.filter_text.trim().is_empty(),
                    t,
                    cx.listener(|this, _, _, cx| {
                        let q = this.filter_text.trim().to_string();
                        this.search(q, cx)
                    }),
                ))
                .child(icon_button(
                    "filter-close",
                    Icon::Close,
                    "Show the whole folder (Escape)",
                    true,
                    t,
                    cx.listener(|this, _, window, cx| {
                        this.close_filter(cx);
                        this.focus(window);
                    }),
                )),
        )
    }

    /// The next (or, with `forward` false, the one before) kind, size or time.
    fn step_narrow(&mut self, which: usize, n: usize, forward: bool, cx: &mut Context<Self>) {
        let at = match which {
            0 => &mut self.narrow.0,
            1 => &mut self.narrow.1,
            _ => &mut self.narrow.2,
        };
        *at = if forward {
            (*at + 1) % n
        } else {
            (*at + n - 1) % n
        };
        self.found = None;
        self.refilter();
        self.selected.clear();
        self.cursor = None;
        cx.notify();
    }

    fn toggle_view(&mut self, _: &ToggleView, _: &mut Window, cx: &mut Context<Self>) {
        self.view = match self.view {
            View::List => View::Thumbs,
            View::Thumbs => View::Columns,
            View::Columns => View::List,
        };
        if self.view == View::Columns {
            self.load(cx);
        }
        cx.emit(PaneEvent::Moved);
        cx.notify();
    }

    fn toggle_hidden(&mut self, _: &ToggleHidden, _: &mut Window, cx: &mut Context<Self>) {
        self.hidden = !self.hidden;
        self.tell(
            if self.hidden {
                "Hidden files are shown.".into()
            } else {
                "Hidden files aren't shown.".into()
            },
            false,
            cx,
        );
        self.load(cx);
    }

    /// Asks before deleting the selection with no backup: only the computer's files.
    fn delete_forever(&mut self, _: &DeleteForever, _: &mut Window, cx: &mut Context<Self>) {
        if self.src != "mac" {
            self.tell(
                "Only the computer's files can be deleted permanently: phones and servers keep a backup.".into(),
                true,
                cx,
            );
            return;
        }
        let chosen = self.chosen();
        if !chosen.is_empty() {
            self.notice = Some(Notice::DeleteForever(chosen));
            cx.notify();
        }
    }

    fn delete_forever_now(&mut self, items: Vec<Entry>, cx: &mut Context<Self>) {
        let dev = self.dev.clone();
        let n = items.len();
        self.work(
            format!("Deleting {n} {}", if n == 1 { "item" } else { "items" }),
            move || {
                for e in &items {
                    dev.remove_forever(&e.path).map_err(|e| e.to_string())?;
                }
                Ok(Some(match items.as_slice() {
                    [e] => format!("Deleted {} permanently.", e.name),
                    _ => format!("Deleted {n} items permanently."),
                }))
            },
            cx,
        );
    }

    /// A box in place of the folder's buttons, to type a path to go to (⌘L): on the computer
    /// as the system writes it, with ~ and variables; elsewhere as the device's own.
    fn type_path(&mut self, _: &TypePath, window: &mut Window, cx: &mut Context<Self>) {
        let now = if self.src == "mac" {
            platform::native(&self.path).display().to_string()
        } else {
            self.path.clone()
        };
        let field = cx.new(|cx| TextField::new(&now, 0..now.len(), cx));
        let sub = cx.subscribe_in(&field, window, |this, _, ev: &FieldEvent, window, cx| {
            match ev {
                FieldEvent::Submit(text) => {
                    let text = text.trim();
                    let to = if this.src == "mac" {
                        let expanded = platform::expand(text);
                        platform::app_path(std::path::Path::new(&expanded))
                    } else {
                        text.to_string()
                    };
                    this.typing = None;
                    let src = this.src.clone();
                    this.go(&src, to, cx);
                }
                FieldEvent::Cancel => this.typing = None,
                FieldEvent::Changed(_) => return,
            }
            this.focus(window);
            cx.notify();
        });
        window.focus(&field.focus_handle(cx));
        self.typing = Some((field, sub));
        cx.notify();
    }

    /// Asks how much room the device has, once for each device shown.
    fn want_space(&mut self, cx: &mut Context<Self>) {
        if self.space_of == self.src {
            return;
        }
        self.space_of = self.src.clone();
        let (dev, src) = (self.dev.clone(), self.src.clone());
        cx.spawn(async move |this, cx| {
            let space = cx
                .background_executor()
                .spawn(async move { dev.space() })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.src == src {
                    this.space = space;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// "12 GB free of 64 GB" for the storage holding the folder shown.
    fn free_text(&self) -> Option<String> {
        let inside = |s: &ferry_core::device::Space| {
            !s.path.is_empty()
                && (self.path == s.path
                    || self
                        .path
                        .starts_with(&format!("{}/", s.path.trim_end_matches('/'))))
        };
        let s = self
            .space
            .iter()
            .filter(|s| inside(s))
            .max_by_key(|s| s.path.len())
            .or_else(|| self.space.first())?;
        Some(format!(
            "{} free of {}",
            folder::human_size(s.free),
            folder::human_size(s.total)
        ))
    }

    /// Edits the selected file as text, in the pane.
    /// ⌃`: shows the terminal (a shell on the pane's device, in its folder) or hides it.
    fn toggle_terminal(&mut self, _: &ToggleTerminal, window: &mut Window, cx: &mut Context<Self>) {
        if self.term_on {
            self.term_on = false;
            self.focus(window);
            cx.notify();
            return;
        }
        // On another device than the one shown now: a new shell, on this one.
        if self.term.as_ref().is_some_and(|t| t.1 != self.src) {
            self.term = None;
        }
        if self.term.is_none() {
            let (dev, path, label) = (self.dev.clone(), self.path.clone(), self.label.clone());
            let on_computer = self.src == "mac";
            let v = cx.new(|cx| TermView::new(dev, path, label, on_computer, cx));
            let sub = cx.subscribe_in(&v, window, |this, _, ev: &TermEvent, window, cx| match ev {
                TermEvent::Hide => {
                    this.term_on = false;
                    this.focus(window);
                    cx.notify();
                }
                TermEvent::CdHere => {
                    let path = this.path.clone();
                    if let Some((t, _, _)) = &this.term {
                        t.update(cx, |t, cx| t.cd(&path, cx));
                    }
                }
            });
            self.term = Some((v, self.src.clone(), sub));
        }
        self.term_on = true;
        if let Some((t, _, _)) = &self.term {
            t.read(cx).focus(window);
        }
        cx.notify();
    }

    fn edit_text(&mut self, _: &EditText, _: &mut Window, cx: &mut Context<Self>) {
        if let [e] = self.chosen().as_slice() {
            if !e.dir {
                let path = e.path.clone();
                self.open_editor(path, cx);
            }
        }
    }

    /// Reads `path` (in the background) and edits it in the pane.
    fn open_editor(&mut self, path: String, cx: &mut Context<Self>) {
        let (dev, key) = (self.dev.clone(), self.cache_key());
        let name = basename(&path).to_string();
        self.notice = Some(Notice::Working(format!("Opening {name}")));
        cx.notify();
        cx.spawn(async move |this, cx| {
            let d = dev.clone();
            let p = path.clone();
            let read = cx
                .background_executor()
                .spawn(async move { Editor::read(&d, &p) })
                .await;
            let _ = this.update(cx, |this, cx| {
                match read {
                    Ok((text, version)) => {
                        this.notice = None;
                        let ed = cx.new(|cx| Editor::new(dev, key, path, text, version, cx));
                        let sub = cx.subscribe(&ed, |this, _, ev: &EditorEvent, cx| match ev {
                            EditorEvent::Closed => {
                                this.editor = None;
                                this.focus_next = true;
                                cx.notify();
                            }
                            EditorEvent::Saved => this.changed(cx),
                        });
                        this.editor = Some((ed, sub));
                        this.focus_next = true;
                    }
                    Err(e) => this.notice = Some(Notice::Error(e)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Opens the selected folder in a new tab.
    fn open_in_tab(&mut self, _: &OpenInTab, _: &mut Window, cx: &mut Context<Self>) {
        if let [e] = self.chosen().as_slice() {
            if e.dir {
                cx.emit(PaneEvent::OpenTab(e.path.clone()));
            }
        }
    }

    /// Adds the selected folder (or, with none, the folder shown) to the Favourites.
    fn add_fav(&mut self, _: &AddFav, _: &mut Window, cx: &mut Context<Self>) {
        if self.src != "mac" {
            return;
        }
        let path = match self.chosen().as_slice() {
            [e] if e.dir => e.path.clone(),
            _ => self.path.clone(),
        };
        cx.emit(PaneEvent::AddFav(path));
    }

    /// Asks for `e`'s thumbnail, once, when its tile is drawn: the cached one, or one made from
    /// the file (ferry-core's `preview::thumbs`, as the Tauri app's thumbnails are). A phone's are
    /// made one at a time (`AppState::thumb_lock`), so they don't crowd out its other work.
    fn want_thumb(&mut self, e: &Entry, cx: &mut Context<Self>) {
        let system = self.src == "mac" && platform::SYSTEM_THUMBS;
        let ext = e
            .name
            .rsplit_once('.')
            .map(|(_, x)| x.to_lowercase())
            .unwrap_or_default();
        let wanted = !e.dir
            && (system
                || (e.size <= ferry_core::preview::thumbs::MAX_SOURCE
                    && THUMB_EXTS.contains(&ext.as_str())));
        let allowed = self.src == "mac" || crate::settings::prefs(cx).phone_thumbs;
        if !wanted || !allowed || self.thumbs.contains_key(&e.path) {
            return;
        }
        self.thumbs.insert(e.path.clone(), Thumb::Asked);
        let (st, dev, key, phone) = (
            self.st.clone(),
            self.dev.clone(),
            self.cache_key(),
            self.src != "mac",
        );
        let (path, size, mtime) = (e.path.clone(), e.size, e.mtime);
        cx.spawn(async move |this, cx| {
            let p = path.clone();
            let made = cx
                .background_executor()
                .spawn(async move {
                    use ferry_core::preview::thumbs;
                    if let Some(t) = thumbs::cached(&key, &p, size, mtime) {
                        return t;
                    }
                    let _one = phone.then(|| st.thumb_lock.lock());
                    thumbs::make(&key, &dev, &p, size, mtime).unwrap_or(thumbs::Thumb::None)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                let got = match made {
                    ferry_core::preview::thumbs::Thumb::Image(bytes, mime) => {
                        let format = if mime == "image/png" {
                            gpui::ImageFormat::Png
                        } else {
                            gpui::ImageFormat::Jpeg
                        };
                        Thumb::Got(Arc::new(gpui::Image::from_bytes(format, bytes)))
                    }
                    ferry_core::preview::thumbs::Thumb::None => Thumb::None,
                };
                this.thumbs.insert(path, got);
                cx.notify();
            });
        })
        .detach();
    }

    /// The column view's columns to the left of the files: each folder the shown one is in,
    /// with the one on the way here marked. A click on a folder goes there; on a file, to its
    /// folder.
    fn left_columns(&self, cx: &mut Context<Self>) -> Vec<gpui::AnyElement> {
        let t = theme(cx);
        let src = self.src.clone();
        let n = self.columns.len();
        self.columns
            .iter()
            .enumerate()
            .map(|(c, (dir, es))| {
                // The folder on the way to the one shown.
                let next = match self.columns.get(c + 1) {
                    Some((d, _)) => d.clone(),
                    None => self.path.clone(),
                };
                let mut col = div()
                    .id(("column", c))
                    .w(px(COLUMN_W))
                    .flex_none()
                    .h_full()
                    .overflow_y_scroll()
                    .border_r_1()
                    .border_color(t.line)
                    .py_1();
                for (i, e) in es.iter().enumerate() {
                    let on_way = e.path == next;
                    let (src, path, to_dir) = (src.clone(), e.path.clone(), e.dir);
                    let dir = dir.clone();
                    col = col.child(
                        div()
                            .id(("col-item", c * 100_000 + i))
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .px_2()
                            .h(px(ROW_H))
                            .when(on_way, |d| d.bg(t.hover))
                            .when(!on_way, |d| d.hover(|s| s.bg(t.hover)))
                            .child(icon(
                                if e.dir { Icon::Folder } else { Icon::File },
                                if e.dir { t.accent } else { t.muted },
                            ))
                            .child(div().flex_1().truncate().child(e.name.clone()))
                            .when(e.dir, |d| d.child(icon(Icon::Forward, t.line)))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let to = if to_dir { path.clone() } else { dir.clone() };
                                this.go(&src, to, cx)
                            })),
                    );
                }
                let _ = n;
                col.into_any_element()
            })
            .collect()
    }

    /// How many tiles go in a row, for the width the view was last drawn at.
    fn per_row(&self) -> usize {
        ((self.view_width.get() / TILE_W).floor() as usize).max(1)
    }

    /// The files as tiles with thumbnails, a row of tiles at a time so only the rows in view are
    /// drawn (and only their thumbnails made).
    fn tiles(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let per = self.per_row();
        let rows = self.entries.len().div_ceil(per);
        let width = self.view_width.clone();
        div()
            .flex_1()
            .min_h_0()
            .relative()
            .child(
                gpui::canvas(
                    move |bounds, window, _| {
                        // A new width redraws, with as many tiles in a row as now fit.
                        let w: f32 = bounds.size.width.into();
                        if (w - width.get()).abs() > 1.0 {
                            width.set(w);
                            window.refresh();
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .child(
                uniform_list(
                    "tiles",
                    rows,
                    cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                        range
                            .map(|r| {
                                let from = r * per;
                                let to = (from + per).min(this.entries.len());
                                let tiles: Vec<gpui::AnyElement> =
                                    (from..to).map(|i| this.tile(i, cx)).collect();
                                div()
                                    .id(("tile-row", r))
                                    .h(px(TILE_H))
                                    .flex()
                                    .flex_row()
                                    .children(tiles)
                            })
                            .collect::<Vec<_>>()
                    }),
                )
                .track_scroll(self.scroll.clone())
                .size_full(),
            )
            .into_any_element()
    }

    fn tile(&mut self, i: usize, cx: &mut Context<Self>) -> gpui::AnyElement {
        let t = theme(cx);
        let e = self.entries[i].clone();
        let (e_dir, e_path) = (e.dir, e.path.clone());
        self.want_thumb(&e, cx);
        let chosen = self.selected.contains(&i);
        let picture: gpui::AnyElement = match self.thumbs.get(&e.path) {
            Some(Thumb::Got(img)) => gpui::img(img.clone())
                .size(px(PICTURE))
                .object_fit(gpui::ObjectFit::Contain)
                .into_any_element(),
            _ => gpui::svg()
                .path(if e.dir { Icon::Folder } else { Icon::File }.path())
                .size(px(48.))
                .text_color(if e.dir { t.accent } else { t.line })
                .into_any_element(),
        };
        div()
            .id(("tile", i))
            .w(px(TILE_W))
            .h(px(TILE_H))
            .p_1()
            .flex()
            .flex_col()
            .items_center()
            .rounded_md()
            .when(chosen && self.active, |d| d.bg(t.selected))
            .when(chosen && !self.active, |d| d.bg(t.hover))
            .when(!chosen, |d| d.hover(|s| s.bg(t.hover)))
            .child(
                div()
                    .size(px(PICTURE))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(picture),
            )
            .child(
                div()
                    .w_full()
                    .text_xs()
                    .text_center()
                    .truncate()
                    .child(e.name.clone()),
            )
            .on_click(cx.listener(move |this, ev: &ClickEvent, _, cx| this.click_row(i, ev, cx)))
            .on_drag(self.dragged(i), |d: &Dragged, _, _, cx| {
                cx.new(|_| d.clone())
            })
            .when(e_dir, |d| {
                let target = e_path.clone();
                d.drag_over::<Dragged>(move |s, _, _, cx| s.bg(theme(cx).selected))
                    .on_drop(cx.listener(move |this, d: &Dragged, window, cx| {
                        cx.stop_propagation();
                        this.dropped(d, target.clone(), window, cx)
                    }))
            })
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.right_click(Some(i), ev, cx)
                }),
            )
            .into_any_element()
    }

    fn toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap_1()
            .px_1()
            .h(px(34.))
            .border_b_1()
            .border_color(t.line)
            .bg(t.side)
            .child(icon_button(
                "back",
                Icon::Back,
                "Back",
                !self.back.is_empty(),
                t,
                cx.listener(|this, _, w, cx| this.back(&Back, w, cx)),
            ))
            .child(icon_button(
                "forward",
                Icon::Forward,
                "Forward",
                !self.forward.is_empty(),
                t,
                cx.listener(|this, _, w, cx| this.forward(&Forward, w, cx)),
            ))
            .child(icon_button(
                "up",
                Icon::Up,
                "Up to the folder holding this one",
                self.path != "/",
                t,
                cx.listener(|this, _, w, cx| this.up(&Up, w, cx)),
            ))
            .child(match &self.typing {
                Some((f, _)) => div().flex_1().child(f.clone()).into_any_element(),
                None => self.crumbs(cx).into_any_element(),
            })
            .child(icon_button(
                "view",
                match self.view {
                    View::List => Icon::Grid,
                    View::Thumbs => Icon::Columns,
                    View::Columns => Icon::List,
                },
                match self.view {
                    View::List => "Show thumbnails",
                    View::Thumbs => "Show in columns",
                    View::Columns => "Show as a list",
                },
                true,
                t,
                cx.listener(|this, _, w, cx| this.toggle_view(&ToggleView, w, cx)),
            ))
            .child(icon_button(
                "find",
                Icon::Search,
                "Filter by name, or search the subfolders",
                true,
                t,
                cx.listener(|this, _, w, cx| this.find(&Find, w, cx)),
            ))
            .child(icon_button(
                "new-folder",
                Icon::FolderPlus,
                "New folder",
                true,
                t,
                cx.listener(|this, _, w, cx| this.new_folder(&NewFolder, w, cx)),
            ))
            .child(icon_button(
                "refresh",
                Icon::Refresh,
                "List this folder again",
                true,
                t,
                cx.listener(|this, _, w, cx| this.refresh(&Refresh, w, cx)),
            ))
            .child(icon_button(
                "terminal",
                Icon::Terminal,
                if self.term_on {
                    "Hide the terminal (Ctrl+`)"
                } else {
                    "Terminal: a shell on this device, in this folder (Ctrl+`)"
                },
                true,
                t,
                cx.listener(|this, _, w, cx| this.toggle_terminal(&ToggleTerminal, w, cx)),
            ))
            .child(icon_button(
                "preview",
                Icon::Eye,
                if self.preview_on {
                    "Hide the preview"
                } else {
                    "Show the preview"
                },
                true,
                t,
                cx.listener(|this, _, w, cx| this.toggle_preview(&TogglePreview, w, cx)),
            ))
    }

    /// The folder's path, a button per folder in it.
    fn crumbs(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let mut parts: Vec<(String, String)> = vec![];
        let mut at = String::new();
        for name in self.path.split('/').filter(|s| !s.is_empty()) {
            at = format!("{at}/{name}");
            parts.push((name.to_string(), at.clone()));
        }
        let top = if self.src == "mac" {
            platform::COMPUTER.to_string()
        } else {
            self.label.clone()
        };
        let mut all = vec![(top, "/".to_string())];
        // A deep folder shows its top and its last few folders; "…" goes to the one above them.
        const KEEP: usize = 4;
        if parts.len() > KEEP + 1 {
            let cut = parts.len() - KEEP;
            all.push(("…".to_string(), parts[cut - 1].1.clone()));
            all.extend(parts.into_iter().skip(cut));
        } else {
            all.extend(parts);
        }
        let n = all.len();
        div()
            .id("crumbs")
            .flex_1()
            .min_w_0()
            .flex()
            .flex_row()
            .items_center()
            // The end shows when they don't all fit: the folder itself is what matters.
            .justify_end()
            .overflow_hidden()
            .children(all.into_iter().enumerate().map(|(i, (name, path))| {
                let last = i + 1 == n;
                let src = self.src.clone();
                div()
                    .flex()
                    .flex_row()
                    .flex_none()
                    .items_center()
                    .when(i > 0, |d| {
                        d.child(div().px_1().text_color(t.line).child("/"))
                    })
                    .child(
                        div()
                            .id(("crumb", i))
                            .px_1()
                            .rounded_sm()
                            .when(last, |d| d.text_color(t.text))
                            .when(!last, |d| d.text_color(t.muted))
                            .hover(|s| s.bg(t.hover))
                            .child(name)
                            .on_click(
                                cx.listener(move |this, _, _, cx| this.go(&src, path.clone(), cx)),
                            ),
                    )
            }))
    }

    fn header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let column = |key: SortKey, label: &'static str, cx: &mut Context<Self>| {
            let arrow = match (self.sort.key == key, self.sort.down) {
                (false, _) => "",
                (true, false) => " ▲",
                (true, true) => " ▼",
            };
            div()
                .id(label)
                .px_2()
                .truncate()
                .hover(|s| s.text_color(t.text))
                .child(format!("{label}{arrow}"))
                .on_click(cx.listener(move |this, _, _, cx| this.sort_by(key, cx)))
        };
        div()
            .flex()
            .flex_row()
            .h(px(ROW_H + 2.))
            .items_center()
            .text_xs()
            .text_color(t.muted)
            .border_b_1()
            .border_color(t.line)
            .child(column(SortKey::Name, "Name", cx).flex_1().pl(px(32.)))
            .when(self.view == View::Columns, |d| {
                d.child(column(SortKey::Size, "Size", cx).w(px(SIZE_W)))
            })
            .when(self.view != View::Columns, |d| {
                d.child(
                    column(
                        SortKey::Kind,
                        if self.found.is_some() {
                            "Folder"
                        } else {
                            "Kind"
                        },
                        cx,
                    )
                    .w(px(KIND_W)),
                )
            })
            .when(self.view != View::Columns, |d| {
                d.child(column(SortKey::Date, "Modified", cx).w(px(DATE_W)))
                    .child(column(SortKey::Size, "Size", cx).w(px(SIZE_W)))
            })
    }

    fn list(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let new_folder = match &self.edit {
            Some((Edit::NewFolder(f), _)) => Some(f.clone()),
            _ => None,
        };
        let body = if self.entries.is_empty() {
            let words = if self.loading {
                "Reading the folder…"
            } else if self.searching {
                "Searching…"
            } else if self.found.is_some() {
                "Nothing found."
            } else if !self.filter_text.is_empty() {
                "No name here has that in it. Press Enter to search the subfolders too."
            } else if self.diff_only && !self.all.is_empty() {
                "No differences: everything here is the same in the other pane."
            } else {
                "This folder is empty."
            };
            div()
                .flex_1()
                .p_4()
                .text_color(t.muted)
                .child(words)
                .into_any_element()
        } else if self.view == View::Thumbs {
            self.tiles(cx)
        } else {
            uniform_list(
                "files",
                self.entries.len(),
                cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                    range.map(|i| this.row(i, cx)).collect::<Vec<_>>()
                }),
            )
            .track_scroll(self.scroll.clone())
            .flex_1()
            .into_any_element()
        };
        div()
            .id("list")
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .when_some(new_folder, |d, f| {
                d.child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .h(px(ROW_H + 4.))
                        .px_2()
                        .bg(t.selected)
                        .child(icon(Icon::Folder, t.accent))
                        .child(f),
                )
            })
            .child(body)
            .drag_over::<Dragged>(|s, _, _, cx| s.bg(theme(cx).hover))
            .on_drop(cx.listener(|this, d: &Dragged, window, cx| {
                let here = this.path.clone();
                this.dropped(d, here, window, cx)
            }))
            .on_drop(cx.listener(|this, paths: &gpui::ExternalPaths, _, cx| {
                this.dropped_outside(paths, cx)
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, ev, _, cx| this.right_click(None, ev, cx)),
            )
    }

    fn row(&self, i: usize, cx: &mut Context<Self>) -> gpui::AnyElement {
        let t = theme(cx);
        let e = &self.entries[i];
        let (e_dir, e_path) = (e.dir, e.path.clone());
        let chosen = self.selected.contains(&i);
        let renaming = match &self.edit {
            Some((Edit::Rename(p, f), _)) if *p == e.path => Some(f.clone()),
            _ => None,
        };
        let name: gpui::AnyElement = match renaming {
            Some(f) => div().flex_1().child(f).into_any_element(),
            None => div().truncate().child(e.name.clone()).into_any_element(),
        };
        let mark = self.mark_of(e);
        let stripe = match mark {
            Some("only") => Some(t.accent),
            Some("newer") => Some(t.ok),
            Some("older") => Some(gpui::rgb(0xd98a1c)),
            Some("differs") => Some(t.danger),
            _ => None,
        };
        div()
            .id(i)
            .w_full()
            .flex()
            .flex_row()
            .items_center()
            .h(px(ROW_H))
            .when(mark == Some("same"), |d| d.opacity(0.55))
            .when(self.cmp.is_some(), |d| {
                d.child(
                    div()
                        .w(px(3.))
                        .h_full()
                        .flex_none()
                        .when_some(stripe, |d, c| d.bg(c)),
                )
            })
            .when(chosen && self.active, |d| d.bg(t.selected))
            .when(chosen && !self.active, |d| d.bg(t.hover))
            .when(!chosen && i % 2 == 1, |d| d.bg(t.stripe))
            .when(!chosen, |d| d.hover(|s| s.bg(t.hover)))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .flex_1()
                    .min_w_0()
                    .px_2()
                    .child(icon(
                        if e.dir { Icon::Folder } else { Icon::File },
                        if e.dir { t.accent } else { t.muted },
                    ))
                    .child(name),
            )
            .when(self.view != View::Columns, |d| {
                d.child(cell(
                    if self.found.is_some() {
                        within(&self.path, &dirname(&e.path))
                    } else {
                        folder::kind(e)
                    },
                    KIND_W,
                    t,
                ))
                .child(cell(folder::date(e.mtime), DATE_W, t))
            })
            .child(cell(
                if e.dir {
                    String::new()
                } else {
                    folder::human_size(e.size)
                },
                SIZE_W,
                t,
            ))
            .on_click(cx.listener(move |this, ev: &ClickEvent, _, cx| this.click_row(i, ev, cx)))
            .on_drag(self.dragged(i), |d: &Dragged, _, _, cx| {
                cx.new(|_| d.clone())
            })
            .when(e_dir, |d| {
                let target = e_path.clone();
                d.drag_over::<Dragged>(move |s, _, _, cx| s.bg(theme(cx).selected))
                    .on_drop(cx.listener(move |this, d: &Dragged, window, cx| {
                        cx.stop_propagation();
                        this.dropped(d, target.clone(), window, cx)
                    }))
            })
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.right_click(Some(i), ev, cx)
                }),
            )
            .into_any_element()
    }

    fn status(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let n = self.entries.len();
        let mut words = match n {
            1 => "1 item".to_string(),
            n => format!("{n} items"),
        };
        let chosen = self.chosen();
        if !chosen.is_empty() {
            let bytes: u64 = chosen.iter().filter(|e| !e.dir).map(|e| e.size).sum();
            words.push_str(&format!(", {} selected", chosen.len()));
            if bytes > 0 {
                words.push_str(&format!(" · {}", folder::human_size(bytes)));
            }
        }
        div()
            .px_3()
            .h(px(22.))
            .flex()
            .flex_row()
            .items_center()
            .text_xs()
            .text_color(t.muted)
            .border_t_1()
            .border_color(t.line)
            .bg(t.side)
            .child(div().flex_1().child(words))
            .when_some(self.free_text(), |d, f| d.child(div().pr_3().child(f)))
            .child(self.label.clone())
    }

    fn notice_line(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let t = theme(cx);
        let line = |color| {
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .px_3()
                .py_1()
                .border_b_1()
                .border_color(t.line)
                .text_color(color)
        };
        let dismiss = cx.listener(|this, _, _, cx| {
            this.notice = None;
            cx.notify();
        });
        Some(match self.notice.as_ref()? {
            Notice::Working(w) => line(t.muted).child(format!("{w}…")).into_any_element(),
            Notice::Error(e) => line(t.danger)
                .child(div().flex_1().child(e.clone()))
                .child(icon_button(
                    "dismiss",
                    Icon::Close,
                    "Dismiss",
                    true,
                    t,
                    dismiss,
                ))
                .into_any_element(),
            Notice::Done(m) => line(t.ok)
                .child(div().flex_1().child(m.clone()))
                .child(icon_button(
                    "dismiss",
                    Icon::Close,
                    "Dismiss",
                    true,
                    t,
                    dismiss,
                ))
                .into_any_element(),
            Notice::Delete(items) => {
                let mac = self.src == "mac";
                let words = match (items.as_slice(), mac) {
                    ([e], true) => format!("Move {} to the {}?", e.name, trash_name()),
                    (_, true) => format!("Move {} items to the {}?", items.len(), trash_name()),
                    ([e], false) => format!(
                        "Delete {} from {}? A backup is kept on {}.",
                        e.name,
                        self.label,
                        platform::COMPUTER
                    ),
                    _ => format!(
                        "Delete {} items from {}? Files are backed up on {}; folders are deleted only when empty.",
                        items.len(),
                        self.label,
                        platform::COMPUTER
                    ),
                };
                let items = items.clone();
                line(t.text)
                    .child(div().flex_1().child(words))
                    .child(word_button(
                        "delete-yes",
                        Some(Icon::Trash),
                        "Delete",
                        true,
                        t,
                        cx.listener(move |this, _, _, cx| this.delete_now(items.clone(), cx)),
                    ))
                    .child(word_button("delete-no", None, "Cancel", false, t, dismiss))
                    .into_any_element()
            }
            Notice::DeleteForever(items) => {
                let words = match items.as_slice() {
                    [e] => format!(
                        "Delete {} permanently? It isn't put in the {} and no backup is kept.",
                        e.name,
                        trash_name()
                    ),
                    _ => format!(
                        "Delete {} items permanently, folders with everything in them? Nothing is put in the {} and no backup is kept.",
                        items.len(),
                        trash_name()
                    ),
                };
                let items = items.clone();
                line(t.danger)
                    .child(div().flex_1().child(words))
                    .child(word_button(
                        "forever-yes",
                        Some(Icon::Trash),
                        "Delete permanently",
                        true,
                        t,
                        cx.listener(move |this, _, _, cx| {
                            this.delete_forever_now(items.clone(), cx)
                        }),
                    ))
                    .child(word_button("forever-no", None, "Cancel", false, t, dismiss))
                    .into_any_element()
            }
        })
    }

    fn context_menu(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let (at, on_item) = self.menu?;
        let t = theme(cx);
        let one = self.selected.len() == 1;
        let item = |id: &'static str,
                    i: Icon,
                    label: &'static str,
                    keys: &'static str,
                    enabled: bool,
                    act: Box<dyn gpui::Action>,
                    cx: &mut Context<Self>|
         -> gpui::AnyElement {
            menu_item(
                id,
                i,
                label,
                keys,
                enabled,
                t,
                cx.listener(move |this, _, window, cx| {
                    this.menu = None;
                    this.focus(window);
                    window.dispatch_action(act.boxed_clone(), cx);
                    cx.notify();
                }),
            )
            .into_any_element()
        };
        let mut m = menu_box(t);
        if on_item {
            m = m
                .child(item(
                    "m-open",
                    Icon::File,
                    "Open",
                    keys("↩", "Enter"),
                    one,
                    Box::new(Open),
                    cx,
                ))
                .child(item(
                    "m-rename",
                    Icon::Rename,
                    "Rename…",
                    "F2",
                    one,
                    Box::new(Rename),
                    cx,
                ))
                .child(separator(t))
                .child(item(
                    "m-copy",
                    Icon::Copy,
                    "Copy",
                    keys("⌘C", "Ctrl+C"),
                    true,
                    Box::new(Copy),
                    cx,
                ))
                .child(item(
                    "m-cut",
                    Icon::Move,
                    "Cut",
                    keys("⌘X", "Ctrl+X"),
                    true,
                    Box::new(Cut),
                    cx,
                ))
                .child(item(
                    "m-to-other",
                    Icon::Copy,
                    "Copy to the other pane",
                    "F5",
                    true,
                    Box::new(CopyToOther),
                    cx,
                ))
                .child(item(
                    "m-move-other",
                    Icon::Move,
                    "Move to the other pane",
                    "F6",
                    true,
                    Box::new(MoveToOther),
                    cx,
                ))
                .child(item(
                    "m-edit",
                    Icon::Edit,
                    "Edit as text",
                    "",
                    one && self.chosen().first().is_some_and(|e| !e.dir),
                    Box::new(EditText),
                    cx,
                ))
                .child(item(
                    "m-tab",
                    Icon::Plus,
                    "Open in a new tab",
                    "",
                    one && self.chosen().first().is_some_and(|e| e.dir),
                    Box::new(OpenInTab),
                    cx,
                ))
                .child(item(
                    "m-fav-item",
                    Icon::Star,
                    "Add to Favourites",
                    "",
                    self.src == "mac" && one && self.chosen().first().is_some_and(|e| e.dir),
                    Box::new(AddFav),
                    cx,
                ))
                .child(separator(t))
                .child(item(
                    "m-delete",
                    Icon::Trash,
                    "Delete…",
                    keys("⌘⌫", "Delete"),
                    true,
                    Box::new(Delete),
                    cx,
                ))
                .child(item(
                    "m-script-item",
                    Icon::FileText,
                    "Run script…",
                    "",
                    true,
                    Box::new(crate::app::RunScript),
                    cx,
                ))
                .child(item(
                    "m-forever",
                    Icon::Trash,
                    "Delete permanently…",
                    keys("⇧⌫", "Shift+Delete"),
                    self.src == "mac",
                    Box::new(DeleteForever),
                    cx,
                ));
        } else {
            m = m
                .child(item(
                    "m-new",
                    Icon::FolderPlus,
                    "New folder…",
                    keys("⇧⌘N", "Ctrl+Shift+N"),
                    true,
                    Box::new(NewFolder),
                    cx,
                ))
                .child(item(
                    "m-paste",
                    Icon::Copy,
                    "Paste",
                    keys("⌘V", "Ctrl+V"),
                    true,
                    Box::new(Paste),
                    cx,
                ))
                .child(item(
                    "m-refresh",
                    Icon::Refresh,
                    "List again",
                    "",
                    true,
                    Box::new(Refresh),
                    cx,
                ))
                .child(item(
                    "m-fav",
                    Icon::Star,
                    "Add this folder to Favourites",
                    "",
                    self.src == "mac",
                    Box::new(AddFav),
                    cx,
                ))
                .child(separator(t))
                .child(item(
                    "m-dupes",
                    Icon::Copy,
                    "Find duplicates…",
                    "",
                    true,
                    Box::new(crate::app::FindDupes),
                    cx,
                ))
                .child(item(
                    "m-compare",
                    Icon::Columns,
                    "Compare with the other pane",
                    "",
                    true,
                    Box::new(crate::app::CompareMarks),
                    cx,
                ))
                .child(item(
                    "m-sync",
                    Icon::Copy,
                    "Sync to the other pane…",
                    "",
                    true,
                    Box::new(crate::app::SyncOther),
                    cx,
                ))
                .child(item(
                    "m-library",
                    Icon::FileText,
                    "Books here (library)…",
                    "",
                    true,
                    Box::new(crate::app::OpenLibrary),
                    cx,
                ))
                .child(item(
                    "m-script",
                    Icon::FileText,
                    "Run script…",
                    "",
                    true,
                    Box::new(crate::app::RunScript),
                    cx,
                ))
                .child(item(
                    "m-import",
                    Icon::Down,
                    "Import photos from here…",
                    "",
                    true,
                    Box::new(crate::app::ImportPhotos),
                    cx,
                ));
        }
        Some(
            deferred(
                anchored().position(at).snap_to_window().child(
                    m.id("menu")
                        .occlude()
                        .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                            this.menu = None;
                            cx.notify();
                        })),
                ),
            )
            .with_priority(1),
        )
    }
}

fn cell(text: String, w: f32, t: Theme) -> impl IntoElement {
    div()
        .w(px(w))
        .flex_none()
        .px_2()
        .truncate()
        .text_color(t.muted)
        .child(text)
}

/// Keys as each system writes them: the Mac's signs there, words elsewhere.
pub const fn keys(mac: &'static str, other: &'static str) -> &'static str {
    if cfg!(target_os = "macos") {
        mac
    } else {
        other
    }
}

fn trash_name() -> &'static str {
    if cfg!(windows) {
        "Recycle Bin"
    } else {
        "Trash"
    }
}

impl Render for Pane {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        if std::mem::take(&mut self.focus_next) {
            match &self.editor {
                Some((ed, _)) => ed.read(cx).focus(window),
                None => window.focus(&self.focus),
            }
        }
        let shown: Option<gpui::AnyView> = self
            .book
            .as_ref()
            .map(|b| b.0.clone().into())
            .or_else(|| self.player.as_ref().map(|p| p.0.clone().into()))
            .or_else(|| self.dbv.as_ref().map(|d| d.0.clone().into()));
        if let Some(pl) = shown {
            return div()
                .track_focus(&self.focus)
                .size_full()
                .min_w_0()
                .flex()
                .flex_col()
                .when(self.active, |d| d.border_t_2().border_color(t.accent))
                .when(!self.active, |d| d.border_t_2().border_color(t.side))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|_, _, _, cx| cx.emit(PaneEvent::Activated)),
                )
                .child(pl)
                .into_any_element();
        }
        if let Some((ed, _)) = &self.editor {
            let ed = ed.clone();
            return div()
                .track_focus(&self.focus)
                .size_full()
                .min_w_0()
                .flex()
                .flex_col()
                .bg(t.bg)
                .text_color(t.text)
                .when(self.active, |d| d.border_t_2().border_color(t.accent))
                .when(!self.active, |d| d.border_t_2().border_color(t.side))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|_, _, _, cx| cx.emit(PaneEvent::Activated)),
                )
                .child(ed)
                .into_any_element();
        }
        let left = if self.view == View::Columns {
            self.left_columns(cx)
        } else {
            vec![]
        };
        let files = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .children((self.view != View::Thumbs).then(|| self.header(cx)))
            .child(self.list(cx));
        div()
            .track_focus(&self.focus)
            .key_context(CONTEXT)
            .on_action(cx.listener(Self::back))
            .on_action(cx.listener(Self::forward))
            .on_action(cx.listener(Self::up))
            .on_action(cx.listener(Self::refresh))
            .on_action(cx.listener(Self::open))
            .on_action(cx.listener(Self::select_next))
            .on_action(cx.listener(Self::select_prev))
            .on_action(cx.listener(Self::extend_next))
            .on_action(cx.listener(Self::extend_prev))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(Self::rename))
            .on_action(cx.listener(Self::new_folder))
            .on_action(cx.listener(Self::delete))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::cut))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::copy_to_other))
            .on_action(cx.listener(Self::move_to_other))
            .on_action(cx.listener(Self::toggle_preview))
            .on_action(cx.listener(Self::find))
            .on_action(cx.listener(Self::toggle_view))
            .on_action(cx.listener(Self::add_fav))
            .on_action(cx.listener(Self::open_in_tab))
            .on_action(cx.listener(Self::edit_text))
            .on_action(cx.listener(Self::toggle_hidden))
            .on_action(cx.listener(Self::delete_forever))
            .on_action(cx.listener(Self::type_path))
            .on_action(cx.listener(Self::toggle_terminal))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_, _, _, cx| cx.emit(PaneEvent::Activated)),
            )
            .on_mouse_down(
                MouseButton::Navigate(gpui::NavigationDirection::Back),
                cx.listener(|this, _, w, cx| this.back(&Back, w, cx)),
            )
            .on_mouse_down(
                MouseButton::Navigate(gpui::NavigationDirection::Forward),
                cx.listener(|this, _, w, cx| this.forward(&Forward, w, cx)),
            )
            .size_full()
            .min_w_0()
            .flex()
            .flex_col()
            .bg(t.bg)
            .text_color(t.text)
            .when(self.active, |d| d.border_t_2().border_color(t.accent))
            .when(!self.active, |d| d.border_t_2().border_color(t.side))
            .child(self.toolbar(cx))
            .children(self.filter_line(cx))
            .children(self.notice_line(cx))
            .children(self.compare_bar(cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_row()
                    .children(left)
                    .child(files)
                    .when(self.preview_on, |d| {
                        let wide = self.preview.read(cx).wide;
                        d.child(
                            div()
                                .when(wide, |d| d.flex_1())
                                .when(!wide, |d| d.w(px(340.)).flex_none())
                                .min_w_0()
                                .child(self.preview.clone()),
                        )
                    }),
            )
            .when_some(
                self.term
                    .as_ref()
                    .filter(|_| self.term_on)
                    .map(|t| t.0.clone()),
                |d, term| d.child(div().h(gpui::relative(0.4)).flex_none().child(term)),
            )
            .child(self.status(cx))
            .children(self.context_menu(cx))
            .into_any_element()
    }
}

/// The words for a folder in other messages: its name, or the device's for its top.
pub fn folder_name(label: &str, path: &str) -> SharedString {
    if path == "/" {
        label.to_string().into()
    } else {
        basename(path).to_string().into()
    }
}

/// The entries whose names have `text` in them (any case), or match it as a pattern with * and ?.
fn filtered(all: &[Entry], text: &str) -> Vec<Entry> {
    let text = text.trim();
    if text.is_empty() {
        return all.to_vec();
    }
    let q = ferry_core::files::find::Query::text(text);
    all.iter().filter(|e| q.fits(&e.name)).cloned().collect()
}

/// Where `dir` is under `top`, as a search result shows it: "photos/2024", or "." for `top` itself.
fn within(top: &str, dir: &str) -> String {
    let rest = dir
        .strip_prefix(top)
        .map(|r| r.trim_start_matches('/'))
        .unwrap_or(dir);
    if rest.is_empty() {
        ".".into()
    } else {
        rest.into()
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn found_files_say_where_they_are_under_the_folder() {
        assert_eq!(super::within("/a", "/a"), ".");
        assert_eq!(super::within("/a", "/a/b/c"), "b/c");
        assert_eq!(super::within("/", "/b"), "b");
    }
}
