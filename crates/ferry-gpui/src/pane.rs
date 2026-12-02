//! A pane: one folder on one device (the computer, a phone or a server), as a list, with its own
//! history, selection, file commands and preview. Everything it does to files goes through the
//! folder's `Device`, on a background thread; the window (`app::Ferry`) is told what needs it
//! (`PaneEvent`): which pane is in use, copies, and changes other panes may show.

use crate::editor::{Editor, EditorEvent};
use crate::folder::{self, Entry, Group, Row, Sort, SortKey};
use crate::icons::Icon;
use crate::preview::Preview;
use crate::terminal::{TermEvent, TermView};
use crate::text_field::{FieldEvent, TextField};
use crate::theme::{theme, Theme};
use crate::widgets::{icon, icon_button, menu_box, menu_item, panel_label, separator, word_button};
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

mod code;
mod commands;
mod compare;
mod drag;
mod filter;
mod menu;
mod nav;
mod shown;
mod view;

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
        NewTextFile,
        Delete,
        Copy,
        Cut,
        Paste,
        CopyToOther,
        MoveToOther,
        TogglePreview,
        Upload,
        Download,
        Find,
        AddFav,
        OpenInTab,
        EditText,
        ToggleHidden,
        DeleteForever,
        TypePath,
        ToggleTerminal,
        QuickLook,
        OpenInApp,
        CopyName,
        CopyPath,
        GetInfo,
        ClearSelection,
        SortByName,
        SortByKind,
        SortByDate,
        SortBySize,
        SortAscending,
        SortDescending,
        ReplaceNames,
        ArrowLeft,
        ArrowRight,
    ]
);

pub const CONTEXT: &str = "Pane";
/// Where the pane's keys that type a letter work: not in a text field inside it.
pub const KEYS_CONTEXT: &str = "Pane && !TextField";
/// Most a search of the subfolders finds, and how long it looks.
const SEARCH_MAX: usize = 1000;
const SEARCH_TIME: std::time::Duration = std::time::Duration::from_secs(20);
/// A tile in the thumbnail view, and the picture in it.
const TILE_W: f32 = 132.0;
/// Folders shown to the left in the column view, and how wide each column is.
const COLUMNS: usize = 3;
/// A page of a folder listed a page at a time, as the Tauri app reads it.
const PAGE: u64 = 1000;
/// How near the end of what's listed the next page is read.
const MORE_NEAR: usize = 40;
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
const ROW_H: f32 = crate::theme::size::ROW;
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
        KeyBinding::new("secondary-f", Find, c),
        KeyBinding::new("secondary-.", ToggleHidden, c),
        KeyBinding::new("shift-delete", DeleteForever, c),
        KeyBinding::new("shift-backspace", DeleteForever, c),
        KeyBinding::new("secondary-l", TypePath, c),
        KeyBinding::new("secondary-2", ToggleView, c),
        KeyBinding::new("ctrl-`", ToggleTerminal, c),
        KeyBinding::new("secondary-i", GetInfo, c),
        KeyBinding::new("escape", ClearSelection, c),
        KeyBinding::new("secondary-r", ReplaceNames, c),
        KeyBinding::new("left", ArrowLeft, c),
        KeyBinding::new("right", ArrowRight, c),
        KeyBinding::new("alt-secondary-f", ReplaceNames, c),
    ]);
    // Keys that type a letter: not while a field (the filter, Go to page) has the keyboard.
    let typing = Some(KEYS_CONTEXT);
    cx.bind_keys([
        KeyBinding::new("space", TogglePreview, typing),
        KeyBinding::new("/", Find, typing),
    ]);
}

/// What a pane tells the window.
/// What a sidebar folder's menu does to the folder, in the pane (`Pane::act_on`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FolderAct {
    Rename,
    Delete,
}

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
    /// Rename these together; the folder's names, and what to put in Find.
    RenameMany(Vec<Entry>, Vec<String>, String),
    /// Items dropped here: copy (or move) `paths` on `src` into `to_dir` on this pane's device.
    Drop {
        src: String,
        paths: Vec<String>,
        to_dir: String,
        moving: bool,
    },
}

/// The preview's left edge, being dragged.
struct PreviewEdge;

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
            .rounded(crate::theme::size::r8())
            .bg(t.overlay)
            .shadow(t.floating())
            .border_1()
            .border_color(t.accent)
            .text_color(t.text)
            .child(words)
    }
}

/// A file open in a tab of the Editor view.
enum Doc {
    Text {
        ed: Entity<Editor>,
        _sub: Subscription,
    },
    /// A file that isn't text, kept open from the preview tab: shown as the preview shows it.
    File(Entry, Entity<Preview>),
}

enum Edit {
    NewFolder(Entity<TextField>),
    NewFile(Entity<TextField>),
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
    /// Where to go if the folder being listed can't be (`go_or`).
    fallback: Option<String>,
    /// A folder listed a page at a time (on an Everything or fsd server): how many of its items
    /// were read, and how many it has. Equal when all are here.
    got: u64,
    total: u64,
    loading_more: bool,
    /// What's shown: the folder's files, those the filter lets through, or what a search found.
    entries: Vec<Entry>,
    /// The folder's files, all of them.
    all: Vec<Entry>,
    /// The filter box under the bar (⌘F): names with what's typed in them are shown.
    filter: Option<(Entity<TextField>, Subscription)>,
    filter_text: String,
    /// The filter's Match case, whole word and regex, and what's wrong with its pattern.
    filter_opts: ferry_core::find::FindOpts,
    bad_filter: Option<String>,
    /// The filter's kind, size and time (indexes into ferry-core's `find::KINDS`, `SIZES` and
    /// `TIMES`).
    narrow: (usize, usize, usize),
    /// What a search of the subfolders found for, and whether it went through them all.
    found: Option<(String, bool)>,
    searching: bool,
    sort: Sort,
    pub view: View,
    /// The list shows as a tree: folders open in place (`kids`), their items under them.
    pub tree: bool,
    /// What the list's headings go by; the other views keep the groups together.
    pub group: Group,
    /// The folders open in the tree, by path, with their items (`None` while being read), and
    /// the folder they're open in.
    kids: HashMap<String, Option<Vec<Entry>>>,
    kids_of: String,
    /// How deep in the tree each of `entries` is (empty when it isn't a tree).
    depth: Vec<usize>,
    /// The list view's rows: `entries`, with the groups' headings among them.
    rows: Vec<Row>,
    /// Hidden files are shown (⌘.).
    hidden: bool,
    /// How much room the device has: its storages, as `Device::space` gives them.
    space: Vec<ferry_core::device::Space>,
    space_of: String,
    /// The path typed in place of the folder's buttons (⌘L).
    typing: Option<(Entity<TextField>, Subscription)>,
    /// The Editor view, shown in place of the files while a text file is open: the files open in
    /// its tabs, the one shown, and the folders open in its tree, by path, with their items
    /// (`None` while being read).
    docs: Vec<Doc>,
    doc_at: usize,
    /// The Editor view's preview tab: a file that isn't text, shown as the preview shows it, and
    /// whether it's the tab shown.
    peek: Option<(Entry, Entity<Preview>)>,
    peek_on: bool,
    code_open: HashMap<String, Option<Vec<Entry>>>,
    /// The tree's menu, where it was asked for and the item it's about (none: the tree's own).
    tree_menu: Option<(gpui::Point<Pixels>, Option<Entry>)>,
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
    /// What's been typed to go to a name, and when the last key was: a pause starts again.
    typed: String,
    typed_at: Option<std::time::Instant>,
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
    /// Done to what `pending_select` picks once it's listed: a sidebar folder's Rename or Delete.
    pending_act: Option<FolderAct>,
    /// Set when that listing is in, so the next draw (which has the window) does it.
    act_now: Option<FolderAct>,
    notice: Option<Notice>,
    /// While comparing: the folder compared and its items' marks against the other pane's.
    cmp: Option<(String, HashMap<String, &'static str>)>,
    /// Files were compared by content too.
    cmp_content: bool,
    /// While comparing, the items that are the same aren't shown.
    diff_only: bool,
    edit: Option<(Edit, Subscription)>,
    menu: Option<(Point<Pixels>, bool)>,
    /// The header's menu, for choosing the columns, where it was opened.
    col_menu: Option<Point<Pixels>>,
    /// A column being made wider or narrower: its key, and where the pointer and its width were
    /// when it was picked up.
    resizing: Option<(&'static str, f32, f32)>,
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
        let preview = cx.new(Preview::new);
        // The preview widened or narrowed is drawn again with the pane.
        cx.observe(&preview, |_, _, cx| cx.notify()).detach();
        cx.subscribe(
            &preview,
            |this, _, ev: &crate::preview::PreviewEvent, cx| match ev {
                crate::preview::PreviewEvent::Step(by) => this.step_picture(*by, cx),
                crate::preview::PreviewEvent::Prefs => cx.emit(PaneEvent::Moved),
                crate::preview::PreviewEvent::EditBook(p) => this.open_book(p.clone(), cx),
            },
        )
        .detach();
        let mut this = Pane {
            label: dev.label(),
            dev,
            st,
            src: "mac".into(),
            path,
            got: 0,
            total: 0,
            loading_more: false,
            fallback: None,
            back: vec![],
            forward: vec![],
            entries: vec![],
            all: vec![],
            filter: None,
            filter_text: String::new(),
            filter_opts: Default::default(),
            bad_filter: None,
            narrow: (0, 0, 0),
            found: None,
            searching: false,
            sort: Sort::default(),
            view: View::List,
            tree: false,
            group: Group::None,
            kids: HashMap::new(),
            kids_of: String::new(),
            depth: vec![],
            rows: vec![],
            docs: vec![],
            doc_at: 0,
            peek: None,
            peek_on: false,
            code_open: HashMap::new(),
            tree_menu: None,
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
            typed: String::new(),
            typed_at: None,
            cursor: None,
            loading: false,
            asked: 0,
            focus_next: false,
            pending_select: None,
            global: None,
            pending_found: None,
            pending_act: None,
            act_now: None,

            notice: None,
            cmp: None,
            cmp_content: false,
            diff_only: false,
            edit: None,
            menu: None,
            col_menu: None,
            resizing: None,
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

    /// As `go`, to `path` or, when it can't be listed (it's gone), to `fallback`.
    pub fn go_or(&mut self, src: &str, path: String, fallback: String, cx: &mut Context<Self>) {
        self.go(src, path, cx);
        if self.src == src {
            self.fallback = Some(fallback);
        }
    }

    /// Changes device and folder without touching the history. False when the device isn't
    /// connected any more.
    fn switch(&mut self, src: &str, path: String, cx: &mut Context<Self>) -> bool {
        self.fallback = None;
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
        let sort = self.sort;
        // Gone to another folder: the tree's open folders were in the one before. Here still,
        // they're listed again with it.
        if self.kids_of != self.path {
            self.kids.clear();
            self.kids_of = self.path.clone();
        }
        let open: Vec<String> = self.kids.keys().cloned().collect();
        self.relist_tree(cx);
        self.want_space(cx);
        self.loading = true;
        self.loading_more = false;
        self.menu = None;
        self.col_menu = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let (read, left, kids) = cx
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
                    let kids: Vec<(String, Option<Vec<Entry>>)> = open
                        .into_iter()
                        .map(|k| {
                            let es = folder::read_with(&dev, &k, hidden).ok().map(|mut es| {
                                folder::sort(&mut es, sort);
                                es
                            });
                            (k, es)
                        })
                        .collect();
                    (
                        folder::read_page(&dev, &path, hidden, 0, PAGE, sort),
                        left,
                        kids,
                    )
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.asked != asked {
                    return;
                }
                this.columns = left;
                this.loading = false;
                // An open folder that can't be read now (gone) closes.
                for (k, es) in kids {
                    match es {
                        Some(es) if this.kids.contains_key(&k) => {
                            this.kids.insert(k, Some(es));
                        }
                        Some(_) => {}
                        None => folder::close_kids(&mut this.kids, &k),
                    }
                }
                let chosen: Vec<String> = match this.pending_select.take() {
                    Some(p) => {
                        this.act_now = this.pending_act.take();
                        vec![p]
                    }
                    None => this.chosen().into_iter().map(|e| e.path).collect(),
                };
                let fell_back = this.fallback.take();
                match read {
                    Ok(page) => {
                        let mut entries = page.entries;
                        (this.got, this.total) = (page.read, page.total);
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
                    // The folder last shown there has gone: its home folder instead.
                    Err(_) if fell_back.is_some() => {
                        this.path = fell_back.unwrap_or_default();
                        this.load(cx);
                        return;
                    }
                    Err(e) => {
                        (this.got, this.total) = (0, 0);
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
                    Some(i) => this.scroll_to(i, ScrollStrategy::Center),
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

    /// The paths of the items picked.
    pub fn chosen_paths(&self) -> Vec<String> {
        self.chosen().into_iter().map(|e| e.path).collect()
    }

    /// Whether the folder `dir` is listed here: the folder shown, or one open in its tree or
    /// in the Editor view's.
    pub fn shows(&self, dir: &str) -> bool {
        self.path == dir || self.kids.contains_key(dir) || self.code_open.contains_key(dir)
    }

    /// Whether hidden files are shown.
    pub fn hidden(&self) -> bool {
        self.hidden
    }

    /// Shows the terminal in the folder `path` on `src`, going there first when it's on another
    /// device: a sidebar folder's Open in terminal.
    pub fn terminal_at(
        &mut self,
        src: &str,
        path: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if src != self.src {
            self.go(src, path.clone(), cx);
        }
        if !self.term_on {
            self.toggle_terminal(&ToggleTerminal, window, cx);
        }
        if let Some((t, _, _)) = &self.term {
            t.update(cx, |t, cx| t.cd(&path, cx));
        }
    }

    /// Picks the folder `path` on `src` in its parent folder, then renames or deletes it there:
    /// a sidebar folder's menu.
    pub fn act_on(&mut self, src: &str, path: String, act: FolderAct, cx: &mut Context<Self>) {
        self.pending_act = Some(act);
        self.show_file(src, path, cx);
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

    /// What in this pane has changes not saved, if anything: a file being edited or a book.
    pub fn unsaved(&self, cx: &App) -> Option<&'static str> {
        if self.editors().any(|e| e.read(cx).is_dirty()) {
            Some("The file being edited")
        } else if self
            .book
            .as_ref()
            .is_some_and(|(b, _)| b.read(cx).dirty(cx))
        {
            Some("The book")
        } else {
            None
        }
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
}

/// The list's columns besides Name, as the header's menu lists them.
const LIST_COLS: [(&str, &str); 3] = [("kind", "Kind"), ("date", "Modified"), ("size", "Size")];

/// A group's heading in the list, with how many are in it.
fn head_row(name: String, count: usize, cx: &mut Context<Pane>) -> gpui::AnyElement {
    let t = theme(cx);
    div()
        .w_full()
        .h(px(ROW_H))
        .px_3()
        .flex()
        .flex_row()
        .items_end()
        .pb_1()
        .gap_2()
        .text_xs()
        .child(
            div()
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(t.muted)
                .child(name),
        )
        .child(div().text_color(t.subtle).child(grouped(count as u64)))
        .into_any_element()
}

/// The list's columns after the name, by key, with their widths before any is dragged; their names are in
/// `LIST_COLS`.
const COL_WIDTHS: [(&str, f32); 3] = [("kind", KIND_W), ("date", DATE_W), ("size", SIZE_W)];
/// The narrowest and widest a column is dragged to.
const COL_MIN: f32 = 50.0;
const COL_MAX: f32 = 400.0;

/// The columns in the order dragged to (`stored`), then any it doesn't name.
fn list_order(stored: &[String]) -> Vec<&'static str> {
    let mut v: Vec<&'static str> = vec![];
    for k in stored {
        if let Some(c) = LIST_COLS.iter().find(|c| c.0 == k) {
            if !v.contains(&c.0) {
                v.push(c.0);
            }
        }
    }
    v.extend(
        LIST_COLS
            .iter()
            .map(|c| c.0)
            .filter(|k| !v.contains(k))
            .collect::<Vec<_>>(),
    );
    v
}

/// Column `key`'s width: as dragged, or its default.
fn col_w(p: &crate::settings::Prefs, key: &str) -> f32 {
    p.list_w
        .get(key)
        .copied()
        .or_else(|| COL_WIDTHS.iter().find(|c| c.0 == key).map(|c| c.1))
        .unwrap_or(KIND_W)
        .clamp(COL_MIN, COL_MAX)
}

/// A column header being dragged to another place: its key and label.
#[derive(Clone)]
struct DraggedCol(&'static str, &'static str);

impl Render for DraggedCol {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        div()
            .px_2()
            .py_0p5()
            .rounded(crate::theme::size::r4())
            .bg(t.overlay)
            .shadow(t.floating())
            .text_xs()
            .text_color(t.text)
            .child(self.1)
    }
}

/// A column's left edge being dragged (`Pane::resizing` says which).
struct ColResize;

/// Shows a hidden column or hides a shown one.
fn toggle_col(hidden: &mut BTreeSet<String>, key: &str) {
    if !hidden.remove(key) {
        hidden.insert(key.to_string());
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

/// Download's words: where the file goes.
const DOWNLOAD: &str = if cfg!(target_os = "macos") {
    "Download to the Mac…"
} else if cfg!(windows) {
    "Download to the PC…"
} else {
    "Download to the computer…"
};

pub fn trash_name() -> &'static str {
    if cfg!(windows) {
        "Recycle Bin"
    } else {
        "Trash"
    }
}

impl Render for Pane {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        // What a sidebar folder's menu asked for, once the folder is picked (only that one).
        if let Some(act) = self.act_now.take() {
            if self.selected.len() == 1 {
                match act {
                    FolderAct::Rename => self.rename(&Rename, window, cx),
                    FolderAct::Delete => self.delete(&Delete, window, cx),
                }
            }
        }
        if std::mem::take(&mut self.focus_next) {
            match (self.doc(), &self.player) {
                (Some(ed), _) => ed.read(cx).focus(window),
                (None, Some((p, _))) if self.book.is_none() => window.focus(&p.read(cx).focus),
                _ => window.focus(&self.focus),
            }
        }
        let shown: Option<gpui::AnyView> = self
            .book
            .as_ref()
            .map(|b| b.0.clone().into())
            .or_else(|| self.player.as_ref().map(|p| p.0.clone().into()))
            .or_else(|| self.dbv.as_ref().map(|d| d.0.clone().into()));
        if let Some(pl) = shown {
            // The player takes its keys itself (`player.rs`), once it has the focus.
            return div()
                .track_focus(&self.focus)
                .size_full()
                .min_w_0()
                .flex()
                .flex_col()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|_, _, _, cx| cx.emit(PaneEvent::Activated)),
                )
                .children(self.notice_line(cx))
                .child(div().flex_1().min_h_0().child(pl))
                .into_any_element();
        }
        if !self.docs.is_empty() || self.peek.is_some() {
            return div()
                .track_focus(&self.focus)
                .size_full()
                .min_w_0()
                .flex()
                .flex_col()
                .bg(t.bg)
                .text_color(t.text)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|_, _, _, cx| cx.emit(PaneEvent::Activated)),
                )
                .children(self.notice_line(cx))
                .child(self.code_view(cx))
                .when_some(
                    self.term
                        .as_ref()
                        .filter(|_| self.term_on)
                        .map(|t| t.0.clone()),
                    |d, term| d.child(div().h(gpui::relative(0.4)).flex_none().child(term)),
                )
                .children(self.tree_menu_view(cx))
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
            .child(self.list(cx))
            .children(self.more_bar(cx));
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
            .on_action(cx.listener(Self::new_text_file))
            .on_action(cx.listener(Self::delete))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::cut))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::copy_to_other))
            .on_action(cx.listener(Self::move_to_other))
            .on_action(cx.listener(Self::toggle_preview))
            .on_action(cx.listener(Self::find))
            .on_action(cx.listener(Self::upload))
            .on_action(cx.listener(Self::download))
            .on_action(cx.listener(Self::toggle_view))
            .on_action(cx.listener(Self::add_fav))
            .on_action(cx.listener(Self::open_in_tab))
            .on_action(cx.listener(Self::edit_text))
            .on_action(cx.listener(Self::toggle_hidden))
            .on_action(cx.listener(Self::delete_forever))
            .on_action(cx.listener(Self::type_path))
            .on_action(cx.listener(Self::toggle_terminal))
            .on_action(cx.listener(Self::quick_look))
            .on_action(cx.listener(Self::open_in_app))
            .on_action(cx.listener(Self::copy_name))
            .on_action(cx.listener(Self::copy_path))
            .on_action(cx.listener(Self::get_info))
            .on_action(cx.listener(Self::replace_names))
            .on_action(cx.listener(|this, _: &ArrowLeft, _, cx| this.arrow(-1, cx)))
            .on_action(cx.listener(|this, _: &ArrowRight, _, cx| this.arrow(1, cx)))
            .on_action(cx.listener(|this, _: &SortByName, _, cx| {
                this.set_sort(this.sort.by(SortKey::Name), cx)
            }))
            .on_action(cx.listener(|this, _: &SortByKind, _, cx| {
                this.set_sort(this.sort.by(SortKey::Kind), cx)
            }))
            .on_action(cx.listener(|this, _: &SortByDate, _, cx| {
                this.set_sort(this.sort.by(SortKey::Date), cx)
            }))
            .on_action(cx.listener(|this, _: &SortBySize, _, cx| {
                this.set_sort(this.sort.by(SortKey::Size), cx)
            }))
            .on_action(cx.listener(|this, _: &SortAscending, _, cx| {
                let key = this.sort.key;
                this.set_sort(Sort { key, down: false }, cx)
            }))
            .on_action(cx.listener(|this, _: &SortDescending, _, cx| {
                let key = this.sort.key;
                this.set_sort(Sort { key, down: true }, cx)
            }))
            .on_action(cx.listener(Self::clear_selection))
            .on_key_down(cx.listener(Self::type_to_select))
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
            .text_color(t.text)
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
                    .on_drag_move(
                        cx.listener(|_, e: &gpui::DragMoveEvent<PreviewEdge>, _, cx| {
                            let room = f32::from(e.bounds.size.width);
                            let w = f32::from(e.bounds.right() - e.event.position.x);
                            let mut p = crate::settings::prefs(cx);
                            p.preview_w = crate::settings::preview_width(w, room);
                            cx.set_global(p);
                            cx.notify();
                        }),
                    )
                    .on_drop(cx.listener(|_, _: &PreviewEdge, _, cx| cx.emit(PaneEvent::Moved)))
                    .when(self.preview_on, |d| {
                        let wide = self.preview.read(cx).wide;
                        let w = crate::settings::prefs(cx).preview_w;
                        d.child(
                            div()
                                .relative()
                                .when(wide, |d| d.flex_1())
                                .when(!wide, |d| d.w(px(w)).flex_none())
                                .min_w_0()
                                .child(self.preview.clone())
                                // Its left edge, dragged to make it wider or narrower.
                                .when(!wide, |d| {
                                    d.child(
                                        div()
                                            .id("preview-edge")
                                            .absolute()
                                            .top_0()
                                            .bottom_0()
                                            .left_0()
                                            .w(px(6.))
                                            .cursor_col_resize()
                                            .on_drag(PreviewEdge, |_, _, _, cx| {
                                                cx.new(|_| gpui::Empty)
                                            }),
                                    )
                                }),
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
            .children(self.col_menu(cx))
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

/// The entries whose names the filter lets through (`ferry_core::find::NameFilter`: text in
/// them, any case; a pattern with * and ?; or as the find options say). A pattern that doesn't
/// work filters nothing out, and says why.
fn filtered(
    all: &[Entry],
    text: &str,
    o: ferry_core::find::FindOpts,
) -> (Vec<Entry>, Option<String>) {
    match ferry_core::find::NameFilter::new(text, o) {
        Ok(ferry_core::find::NameFilter::All) => (all.to_vec(), None),
        Ok(f) => (
            all.iter().filter(|e| f.fits(&e.name)).cloned().collect(),
            None,
        ),
        Err(e) => (all.to_vec(), Some(e)),
    }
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
    use super::{col_w, list_order, COL_MAX, DATE_W};

    #[test]
    fn columns_keep_the_order_dragged_to() {
        let stored = vec!["size".to_string(), "bogus".into(), "size".into()];
        assert_eq!(list_order(&stored), ["size", "kind", "date"]);
        assert_eq!(list_order(&[]), ["kind", "date", "size"]);
        let mut p = crate::settings::Prefs::default();
        assert_eq!(col_w(&p, "date"), DATE_W);
        p.list_w.insert("date".into(), 9000.);
        assert_eq!(col_w(&p, "date"), COL_MAX);
    }

    #[test]
    fn found_files_say_where_they_are_under_the_folder() {
        assert_eq!(super::within("/a", "/a"), ".");
        assert_eq!(super::within("/a", "/a/b/c"), "b/c");
        assert_eq!(super::within("/", "/b"), "b");
    }
}

/// What Quick Look is called: elsewhere than the Mac the file opens in its default app.
pub const QUICK_LOOK: &str = if cfg!(target_os = "macos") {
    "Quick Look"
} else {
    "Open in default app"
};

/// The system's window about a file: Finder's, Explorer's, the file manager's.
pub const PROPERTIES: &str = if cfg!(target_os = "macos") {
    "Get Info"
} else {
    "Properties"
};

/// The item to go to for what's typed: the next name after `at` starting with it, the one at
/// `at` while more letters still fit it, or, for the same letter typed again, the next with it.
/// The background menu's Sort by part: what by, then which way, with a tick by the ones now.
fn sort_items(
    now: Sort,
    item: &impl Fn(
        &'static str,
        Icon,
        &'static str,
        &'static str,
        bool,
        Box<dyn gpui::Action>,
        &mut Context<Pane>,
    ) -> gpui::AnyElement,
    cx: &mut Context<Pane>,
) -> Vec<gpui::AnyElement> {
    let tick = |on: bool| if on { Icon::Check } else { Icon::Blank };
    let keys: [(&'static str, SortKey, &'static str, Box<dyn gpui::Action>); 4] = [
        ("m-sort-name", SortKey::Name, "Name", Box::new(SortByName)),
        ("m-sort-kind", SortKey::Kind, "Kind", Box::new(SortByKind)),
        (
            "m-sort-date",
            SortKey::Date,
            "Date modified",
            Box::new(SortByDate),
        ),
        ("m-sort-size", SortKey::Size, "Size", Box::new(SortBySize)),
    ];
    let mut v: Vec<gpui::AnyElement> = keys
        .into_iter()
        .map(|(id, k, label, act)| item(id, tick(now.key == k), label, "", true, act, cx))
        .collect();
    v.push(item(
        "m-sort-up",
        tick(!now.down),
        "Ascending",
        "",
        true,
        Box::new(SortAscending),
        cx,
    ));
    v.push(item(
        "m-sort-down",
        tick(now.down),
        "Descending",
        "",
        true,
        Box::new(SortDescending),
        cx,
    ));
    v
}

/// A count with its thousands set apart: 12,345.
fn grouped(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// Where the cursor goes `by` items on, among `len`: the first item when there's none yet, and
/// no further than either end.
fn stepped(cursor: Option<usize>, by: isize, len: usize) -> Option<usize> {
    let last = len.checked_sub(1)?;
    Some(match cursor {
        None => 0,
        Some(i) => i.saturating_add_signed(by).min(last),
    })
}

/// The index of the picture `by` pictures on from `from` in a folder (`pics`: whether each item
/// is a picture), or None past either end.
pub fn next_picture(pics: &[bool], from: Option<usize>, by: isize) -> Option<usize> {
    let pics: Vec<usize> = (0..pics.len()).filter(|&i| pics[i]).collect();
    let at = match from {
        Some(f) => match pics.binary_search(&f) {
            Ok(k) => k as isize + by,
            // Not on a picture: the next one that way.
            Err(k) => k as isize + if by > 0 { by - 1 } else { by },
        },
        None if by > 0 => by - 1,
        None => return None,
    };
    usize::try_from(at).ok().and_then(|k| pics.get(k).copied())
}

pub fn typed_match(names: &[&str], at: Option<usize>, typed: &str) -> Option<usize> {
    let typed = typed.to_lowercase();
    let first = typed.chars().next()?;
    let n = names.len();
    let find = |prefix: &str, from: usize| {
        (0..n)
            .map(|k| (from + k) % n)
            .find(|&i| names[i].to_lowercase().starts_with(prefix))
    };
    let next = at.map_or(0, |i| i + 1);
    if typed.chars().count() == 1 {
        return find(&typed, next);
    }
    find(&typed, at.unwrap_or(0)).or_else(|| {
        typed
            .chars()
            .all(|c| c == first)
            .then(|| find(&first.to_string(), next))
            .flatten()
    })
}

#[cfg(test)]
mod typed_tests {
    #[test]
    fn columns_toggle() {
        use super::toggle_col;
        use std::collections::BTreeSet;
        let mut hidden = BTreeSet::new();
        toggle_col(&mut hidden, "date");
        assert!(hidden.contains("date"));
        toggle_col(&mut hidden, "date");
        assert!(hidden.is_empty());
    }

    #[test]
    fn counts_are_grouped() {
        use super::grouped;
        assert_eq!(grouped(0), "0");
        assert_eq!(grouped(999), "999");
        assert_eq!(grouped(1000), "1,000");
        assert_eq!(grouped(1234567), "1,234,567");
    }

    #[test]
    fn steps_stop_at_the_ends() {
        use super::stepped;
        assert_eq!(stepped(None, 1, 5), Some(0));
        assert_eq!(stepped(Some(1), 4, 10), Some(5));
        assert_eq!(stepped(Some(1), -4, 10), Some(0));
        assert_eq!(stepped(Some(8), 4, 10), Some(9));
        assert_eq!(stepped(Some(0), 1, 0), None);
    }

    #[test]
    fn arrows_step_over_what_isnt_a_picture() {
        // folder, a.jpg, notes.txt, b.png, c.gif
        let pics = [false, true, false, true, true];
        assert_eq!(super::next_picture(&pics, Some(1), 1), Some(3));
        assert_eq!(super::next_picture(&pics, Some(3), -1), Some(1));
        assert_eq!(super::next_picture(&pics, Some(4), 1), None);
        assert_eq!(super::next_picture(&pics, Some(1), -1), None);
        assert_eq!(super::next_picture(&pics, Some(2), 1), Some(3));
        assert_eq!(super::next_picture(&pics, Some(2), -1), Some(1));
        assert_eq!(super::next_picture(&pics, None, 1), Some(1));
    }

    use super::typed_match;

    #[test]
    fn finds_by_start() {
        let names = ["Apple", "banana", "Berry", "bread", "cherry"];
        assert_eq!(typed_match(&names, None, "b"), Some(1));
        assert_eq!(typed_match(&names, Some(1), "b"), Some(2));
        assert_eq!(typed_match(&names, Some(3), "b"), Some(1));
        assert_eq!(typed_match(&names, Some(1), "br"), Some(3));
        assert_eq!(typed_match(&names, Some(2), "be"), Some(2));
        assert_eq!(typed_match(&names, Some(1), "bb"), Some(2));
        assert_eq!(typed_match(&names, Some(0), "CH"), Some(4));
        assert_eq!(typed_match(&names, Some(0), "x"), None);
        assert_eq!(typed_match(&[], None, "a"), None);
    }
}
