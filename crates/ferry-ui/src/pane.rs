//! A pane: one folder on one device (the computer, a phone or a server), as a list, with its own
//! history, selection, file commands and preview. Everything it does to files goes through the
//! folder's `Device`, on a background thread; the window (`app::Ferry`) is told what needs it
//! (`PaneEvent`): which pane is in use, copies, and changes other panes may show.

use crate::drag_out::DragsOut;
use crate::file_editor::{FileEditor, FileEvent};
use crate::folder::{self, Entry, Group, Row, Sort, SortKey};
use crate::icons::Icon;
use crate::preview::{Preview, is_epub};
use crate::text_field::{FieldEvent, TextField};
use crate::theme::{Theme, theme};
use crate::widgets::{icon, icon_button, menu_box, menu_item, separator, word_button};
use ferry_core::device::{Device, basename, dirname, join};
use ferry_core::files::pasted::{self, Held, Pasted, Taken, taken};
use ferry_core::platform;
use ferry_core::state::AppState;
use ferry_core::undo::Undo;
use gpui::{
    App, ClickEvent, Context, Entity, EventEmitter, FocusHandle, Focusable, MouseButton,
    MouseDownEvent, Pixels, Point, ScrollStrategy, SharedString, Subscription,
    UniformListScrollHandle, Window, actions, anchored, deferred, div, prelude::*, px,
    uniform_list,
};
use std::cell::Cell;
use std::collections::{BTreeSet, HashMap};
use std::rc::Rc;
use std::sync::Arc;

mod band;
mod code;
mod columns;
mod commands;
mod compare;
mod convert;
mod drag;
mod filter;
mod git;
mod helpers;
pub(crate) use helpers::{grouped, took_text};
pub(crate) mod keys;
mod load;
pub(crate) mod menu;
mod nav;
mod one;
mod pathbar;
mod shown;
mod strip;
mod tags;
pub(crate) use tags::{offered, tag_dot, tag_name};
mod terminal;
mod thumbcache;
mod timeline;
mod view;
mod words;

use self::columns::*;
pub use self::drag::{Dragged, FolderDrag, cancel_drag, folder_dragging};
#[cfg(test)]
pub use self::helpers::typed_match;
use self::helpers::*;
pub use self::helpers::{folder_name, next_picture};
pub use self::keys::*;
pub use self::one::{Half, Opening};
use self::terminal::*;
use self::words::*;
pub use self::words::{FROM_WEB, PROPERTIES, QUICK_LOOK, SEND_NEARBY, keys, trash_name};

/// Most a search of the subfolders finds, and how long it looks.
/// What fsd found for a Search tab: its query, results, where its next page starts and how long
/// it took.
type Found = (String, Vec<Entry>, Option<u32>, Option<std::time::Duration>);
const SEARCH_MAX: usize = 1000;
const SEARCH_TIME: std::time::Duration = std::time::Duration::from_secs(20);
/// A tile in the thumbnail view: its picture and the tile's padding either side.
const TILE_W: f32 = 116.0;
/// The most folders shown to the left in the column view (a path that deep is rare), and how
/// wide each column is.
const COLUMNS: usize = 64;
/// A page of a folder listed a page at a time.
const PAGE: u64 = 1000;
/// How near the end of what's listed the next page is read.
const MORE_NEAR: usize = 40;
const COLUMN_W: f32 = 220.0;
/// How strongly a hidden item's icon and name are drawn (a dot name, or marked hidden by the
/// system): faded, as file managers show them, so they stand apart from the rest.
const HIDDEN_DIM: f32 = 0.5;
/// How far a row's highlight is set in from its list's sides: the list's and the column view's
/// rows, their group headings and the list's column header, which all line up.
const ROW_INSET: f32 = 4.0;
/// The room above and below a column's items, where a right-click opens its folder's menu.
const COL_ROOM: f32 = 10.0;
/// The picture, a name of up to two lines and a line of its kind and size (`TILE_LINE` each),
/// and the tile's padding above and below.
const TILE_H: f32 = 2.0 + PICTURE + 3.0 * TILE_LINE + 3.0;
/// From the top of a row of tiles to the next one's: a tile and the room under it.
const TILE_STEP: f32 = TILE_H + 4.0;
const PICTURE: f32 = 100.0;
/// A folder's icon, and a file's with no picture: nearly as big as a picture, so there's little
/// room over it.
const TILE_ICON: f32 = 88.0;
/// Room left between the picture (or icon) and the name, inside the picture's square.
const PICTURE_GAP: f32 = 4.0;
/// A line of a tile's words: closer than text's usual line height, so the tiles sit closer.
const TILE_LINE: f32 = 15.0;

/// How the files are shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum View {
    List,
    Thumbs,
    /// The folders it's in to the left, a column each, then its own files.
    Columns,
    /// The Editor: the folder as a tree beside text files in tabs.
    Code,
}

/// How many thumbnails are made at once: a phone's or a server's are made one at a time anyway
/// (`AppState::thumb_lock`). The computer's take a core each, all but one (3 to 8): decoding a
/// 12-megapixel JPEG is about 60 ms of one core.
fn thumb_workers(src: &str) -> usize {
    if src != "pc" {
        return 3;
    }
    static CORES: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *CORES.get_or_init(|| {
        std::thread::available_parallelism()
            .map_or(3, |n| n.get().saturating_sub(1))
            .clamp(3, 8)
    })
}
/// A list row's height: `size::row`, which Compact makes less.
fn row_h() -> f32 {
    crate::theme::size::row()
}

/// What a tab shows: a folder's files, a database, or what a search found.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TabKind {
    Files,
    Database,
    Search,
    /// Find duplicates or Find similar pictures.
    Duplicates,
    /// One text file, without its folder.
    Editor,
    /// One file in the preview, without its folder.
    Document,
    /// Two texts compared.
    Compare,
}

/// What a tab put back from the last run opens again, once its folder is listed: the search
/// (run again), the database file, or the kept connection (connected again).
#[derive(Clone, Debug)]
pub enum Reopen {
    Search(String),
    /// A search from the path bar, in the tab's folder.
    SearchHere(String),
    DbFile(String),
    /// One file, or two compared.
    One(Opening),
    DbConn(crate::db::connect::Saved),
    /// What a script listed (`ferry.show`), looked up again. Not kept for the next run.
    Listed(Listed),
}

/// Files listed by a script or by their tag: the list's title, where it came from ("listed by a
/// script"), and its files on the tab's device.
#[derive(Clone, Debug)]
pub struct Listed {
    pub title: SharedString,
    pub from: SharedString,
    pub paths: Arc<Vec<String>>,
}

/// Where a tab was, for Back and Forward: its device and folder, and the search shown there.
struct Past {
    src: String,
    path: String,
    search: Option<Reopen>,
}

/// What's picked in a folder gone to in the column view, once it's listed, when no item of it is
/// named (`pending_select`).
#[derive(Clone, Copy, PartialEq, Debug)]
enum Arrive {
    /// Its first item: opened with the keyboard, so the arrows go on from there.
    First,
    /// Nothing, so no column is open after it: its column's empty space was clicked.
    Nothing,
}

/// What a sidebar folder's menu does to the folder, in the pane (`Pane::act_on`), or what's
/// done to an item right-clicked in a column to the left, once its folder is shown.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum FolderAct {
    Delete,
    /// Its name can be typed over: a file just pasted.
    Rename,
    /// The item's menu, at this point of the window.
    Menu(Point<Pixels>),
    /// The folder's own menu (what a right-click on its empty space gives), with nothing
    /// picked: for a column's folder, once it's the one shown.
    FolderMenu(Point<Pixels>),
}

/// Which terminal opens under a pane.
#[derive(Clone)]
pub enum OpenTerm {
    /// The one opened from it before, else a new one.
    Go,
    /// A new one.
    New,
    /// As `Go`, unless a program runs in that one, and with this command run in it.
    Run(String),
}

/// What a pane tells the window.
pub enum PaneEvent {
    /// It was clicked or got the keyboard: commands go to it.
    Activated,
    /// Copy (or move, with `moving`) these paths on its device into the other pane's folder.
    ToOther { paths: Vec<String>, moving: bool },
    /// Send these paths on its device to a nearby computer, picked next.
    SendNearby { paths: Vec<String> },
    /// Ask for a web address for its device to download into the folder shown.
    DownloadFromWeb,
    /// Put these paths on the app's clipboard, to paste into a folder.
    Clip { paths: Vec<String>, moving: bool },
    /// Paste the clipboard into this folder, or (`into`) a folder in it.
    Paste { into: Option<String> },
    /// Files in `dir` on `src` changed: panes showing it list it again.
    Changed { src: String, dir: String },
    /// Add this folder of the computer's to the Favourites.
    /// A folder (src, path) to add to Favourites.
    AddFav(String, String),
    /// What's remembered changed: the folder shown, the view.
    Moved,
    /// Open this folder (on the same device) in a new tab.
    OpenTab(String),
    /// Open the folder this file or folder (on the same device) is in, in a new tab, with it
    /// picked: a search result's location.
    OpenLocation(String),
    /// Open this database file (on the same device) in a pane beside this one.
    OpenDb(Entry),
    /// Show one file, or two compared, in a pane of its own.
    OpenOne(Opening),
    /// Keep this search of the computer in the sidebar.
    SaveSearch(String),
    /// Its database was closed (its ×): the pane goes, or shows its files when it's the last.
    DbClosed,
    /// Close this pane of its tab (its ×).
    ClosePane,
    /// A terminal under this pane, in this folder on `src`.
    OpenTerm {
        src: String,
        path: String,
        how: OpenTerm,
    },
    /// The status bar's button that changes what the pane is was clicked, at this point.
    Kinds(Point<Pixels>),
    /// Show or hide the list of notifications (the status bar's device was clicked).
    ToggleNotifications,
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
    /// Folder `from` renamed to the name of folder `into` beside it: move what it holds
    /// (`paths`) into that one, then remove it.
    Combine {
        from: String,
        into: String,
        paths: Vec<String>,
    },
    /// Items dropped here: copy (or move) `paths` on `src` into `to_dir` on this pane's device.
    Drop {
        src: String,
        paths: Vec<String>,
        to_dir: String,
        moving: bool,
    },
    /// Run this script (or only try it) on what's picked; None: open Run script. With `at`
    /// (a folder right-clicked alone), it runs in that folder, with nothing picked.
    RunScript {
        path: Option<String>,
        trial: bool,
        at: Option<String>,
    },
    /// Show what a script run on `src` in `dir` listed, in a tab of its own.
    ShowList {
        src: String,
        dir: String,
        list: ferry_core::scripts::Shown,
    },
    /// A database was opened here (a file, or a kept connection connected again): the Developer
    /// view shows its tree.
    DbOpened(Entity<crate::db::DbView>, Option<crate::db::connect::Saved>),
}

/// The preview's left edge, being dragged.
struct PreviewEdge;
enum Doc {
    Text {
        ed: Entity<FileEditor>,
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
    /// What a search of the computer found, and its query: the list can be saved.
    Found(String, String),
    /// A copy or move that stopped or failed (an error when `.1`), with Retry.
    Again(String, bool, Again),
    Working(String),
    /// Work on several items, counted as it goes, with Stop.
    Counting(String, Arc<Meter>),
}

/// What a pane said, handed to the notifications: its words, whether it's an error, and what its
/// buttons act on (the copy to run again, the query whose results can be saved).
pub struct Said {
    pub words: String,
    pub error: bool,
    pub again: Option<Again>,
    // Only fsd's searches have results to save.
    #[cfg_attr(not(feature = "fsd"), allow(dead_code))]
    pub found: Option<String>,
    /// The folder its words name, to go to from there.
    pub to: Option<Named>,
}

/// A folder named in a notification: its device and path, and how the words write it.
#[derive(Clone, Debug, PartialEq)]
pub struct Named {
    pub src: String,
    pub dir: String,
    pub words: String,
}

impl Named {
    /// Folder `dir` of device `src`, written as `shown_on` does.
    pub fn new(src: &str, dir: &str) -> Self {
        Named {
            src: src.into(),
            dir: dir.into(),
            words: ferry_core::platform::shown_on(src, dir),
        }
    }

    /// Where `words` name it: after "to", "into" or "in", as a file named before it may have
    /// the same letters ("a~b" and "~").
    pub fn within(&self, words: &str) -> Option<std::ops::Range<usize>> {
        ["to ", "in "].iter().find_map(|w| {
            let at = words.find(&format!("{w}{}", self.words))? + w.len();
            Some(at..at + self.words.len())
        })
    }
}

impl Said {
    pub fn new(words: String, error: bool) -> Self {
        Said {
            words,
            error,
            again: None,
            found: None,
            to: None,
        }
    }
}

/// A copy or move to run again: its items on `src`, into the folder `to` (device, folder). Kept
/// in `ferry.settings.json` when it wasn't finished at a quit (`Saved::unfinished`).
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Again {
    pub src: String,
    pub paths: Vec<String>,
    pub to: (String, String),
    pub moving: bool,
    pub replace: bool,
    /// What was chosen for the files whose names were taken.
    #[serde(default, skip_serializing_if = "std::collections::HashMap::is_empty")]
    pub choices: ferry_core::transfer::Choices,
}

/// How far work on several items has got, and whether it was asked to stop: shared with the
/// job, which counts each item done and looks at `stop` before the next.
#[derive(Default)]
struct Meter {
    done: std::sync::atomic::AtomicUsize,
    total: usize,
    percent: bool,
    /// When it began, for work long enough to say the time left; it stops at once.
    began: Option<std::time::Instant>,
    stop: std::sync::atomic::AtomicBool,
}

impl Meter {
    fn new(total: usize) -> Arc<Self> {
        Arc::new(Meter {
            total,
            ..Default::default()
        })
    }

    fn percent() -> Arc<Self> {
        Arc::new(Meter {
            total: 100,
            percent: true,
            ..Default::default()
        })
    }

    /// As `percent`, of work that can take long.
    fn timed() -> Arc<Self> {
        Arc::new(Meter {
            total: 1000,
            percent: true,
            began: Some(std::time::Instant::now()),
            ..Default::default()
        })
    }

    /// What's said of the time left, once it can be told.
    fn left(&self) -> Option<String> {
        let gone = self.began?.elapsed().as_secs_f64();
        let far = self.done() as f64 / self.total.max(1) as f64;
        (gone > 3.0 && far > 0.01 && far < 1.0)
            .then(|| crate::app::left_words((gone * (1.0 - far) / far).ceil() as u64))
    }

    /// How far it is, from 0 to 1.
    fn far(&self, far: f64) {
        let done = (far * self.total as f64) as usize;
        self.done.store(done, std::sync::atomic::Ordering::Relaxed);
    }

    fn done(&self) -> usize {
        self.done.load(std::sync::atomic::Ordering::Relaxed)
    }

    fn tick(&self) {
        self.done.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }

    fn stopped(&self) -> bool {
        self.stop.load(std::sync::atomic::Ordering::Relaxed)
    }
}

/// Each submenu's item's place in the menu, and the window's width, by the submenu.
type SubRoom = Rc<std::cell::RefCell<HashMap<&'static str, (gpui::Bounds<Pixels>, Pixels)>>>;
/// For Run script ▸'s folders, by level (0: a folder in Run script's own submenu): where the
/// open folder's item is and the window's width, or where its submenu is.
type FolderRoom = Rc<std::cell::RefCell<HashMap<usize, (gpui::Bounds<Pixels>, Pixels)>>>;
type FolderAt = Rc<std::cell::RefCell<HashMap<usize, gpui::Bounds<Pixels>>>>;

/// What's picked in a pane, by path (`Pane::picked`).
struct Picked {
    chosen: std::collections::HashSet<String>,
    cursor: Option<String>,
    anchor: Option<String>,
    /// `Pane::joined`'s.
    joined: Option<String>,
}

pub struct Pane {
    /// The column heading or folder link under the pointer, drawn brighter.
    pub(crate) hot: crate::widgets::Hot,
    st: Arc<AppState>,
    /// "pc", or a connected device's id.
    pub src: String,
    dev: Arc<Device>,
    /// What the device is called, for messages.
    pub label: String,
    /// The folder shown, as an app path.
    pub path: String,
    back: Vec<Past>,
    forward: Vec<Past>,
    /// Where to go if the folder being listed can't be (`go_or`).
    fallback: Option<String>,
    /// The name of the disk, not connected, whose folder is shown from fsd's index: nothing
    /// in it can be opened or changed.
    offline: Option<String>,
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
    /// Everything the search found, before the kind, size and time narrow it.
    found_all: Vec<Entry>,
    searching: bool,
    sort: Sort,
    pub view: View,
    /// The list shows as a tree: folders open in place (`kids`), their items under them.
    pub tree: bool,
    /// What the list's headings go by; the other views keep the groups together.
    pub group: Group,
    /// The groups closed in the list, by heading, and the folder they were closed in: another
    /// folder opens them all again.
    folded: (std::collections::HashSet<String>, String),
    /// How many items the closed groups leave out.
    folded_out: usize,
    /// The folders open in the tree, by path, with their items (`None` while being read), and
    /// the folder they're open in.
    kids: HashMap<String, Option<Vec<Entry>>>,
    kids_of: String,
    /// Where in the tree each of `entries` is (empty when it isn't a tree).
    places: Vec<folder::Place>,
    /// The list view's rows: `entries`, with the groups' headings among them.
    rows: Vec<Row>,
    /// Hidden files are shown (⌘.).
    hidden: bool,
    /// How much room the device has: its storages, as `Device::space` gives them.
    space: Vec<ferry_core::device::Space>,
    space_of: String,
    /// The path typed in place of the folder's buttons (⌘L).
    typing: Option<(Entity<TextField>, Vec<Subscription>)>,
    /// The list under the path field, and what it's read from.
    path_ui: pathbar::PathUi,
    /// The subfolders listed from a path bar arrow, to go to one.
    sub_list: Option<pathbar::SubList>,
    /// Which pane of its tab it is, when the tab has several: its address bar then has what it's
    /// dragged by and its Close. Set as the tab is drawn.
    pub(crate) place: Option<usize>,
    /// About how wide the folder's path may be, set as the pane is drawn.
    bar_room: f32,
    /// The path buttons' width when last drawn (0 before they are).
    crumb_room: Rc<Cell<f32>>,
    /// The Editor view, shown in place of the files while a text file is open: the files open in
    /// its tabs, the one shown, and the folders open in its tree, by path, with their items
    /// (`None` while being read).
    docs: Vec<Doc>,
    doc_at: usize,
    /// The Editor view's preview tab: a file that isn't text, shown as the preview shows it, and
    /// whether it's the tab shown.
    peek: Option<(Entry, Entity<Preview>)>,
    peek_on: bool,
    /// The text file in the Editor's preview tab, as in VS Code: a file opened from the tree or
    /// the list takes its place, until it's changed or kept open (double-clicked).
    loose: Option<Entity<FileEditor>>,
    /// Counts the files opened, so one still being told text or not gives way (`if_text`).
    telling: usize,
    /// The Editor's tabs closed, the last last, for ⌥⇧⌘T to open again.
    closed_docs: Vec<code::ClosedDoc>,
    code_open: HashMap<String, Option<Vec<Entry>>>,
    /// The Editor view's Timeline: the saves kept of the file shown.
    timeline: timeline::Timeline,
    /// The tree's rows, kept until the files or the open folders change (`code_rows`).
    code_rows: Option<Rc<Vec<(Entry, folder::Place)>>>,
    /// The paths of those rows that are deleted files' (or folders' gone with them), which git
    /// still has.
    tree_gone: std::collections::HashSet<String>,
    /// The tree's menu, where it was asked for and the item it's about (none: the tree's own).
    tree_menu: Option<(gpui::Point<Pixels>, Option<Entry>)>,
    /// An Editor tab's menu: where it was opened, and the tab (None for the preview tab).
    doc_menu: Option<(gpui::Point<Pixels>, Option<usize>)>,
    tree_scroll: gpui::UniformListScrollHandle,
    /// The Editor's tree folded away under its heading, as the Timeline folds.
    tree_folded: bool,
    /// A file to scroll the tree to once its folders there are read (Show in tree).
    tree_reveal: Option<String>,
    /// A database file open, shown in place of the files.
    dbv: Option<(Entity<crate::db::DbView>, Subscription)>,
    /// Find duplicates' results, shown in place of the files; the window follows its events.
    dupes: Option<(Entity<crate::dupes::DupesView>, Subscription)>,
    /// What Find in folder asked to be selected once a file is open in the Editor: its path,
    /// line and bytes of it.
    go_to: Option<(String, usize, std::ops::Range<usize>)>,
    /// A book open to read or edit, shown in place of the files.
    book: Option<(Entity<crate::books::BookView>, Subscription)>,
    /// A script running or run, in a sheet at the bottom.
    script_run: Option<(Entity<crate::scripts::run::ScriptRun>, Subscription)>,
    /// Set while it shows one thing instead of its folder.
    one: Option<one::One>,
    /// Thumbnails by path, made as their tiles come into view.
    thumbs: thumbcache::Cache<Arc<gpui::RenderImage>>,
    /// Thumbnails let go of, freed from the atlas at the next render: the frame on screen may
    /// still show them, and GPUI shows it again until it draws a new one, so a texture freed
    /// before then is drawn from after it's gone.
    doomed_thumbs: Vec<Arc<gpui::RenderImage>>,
    /// A redraw for arrived thumbnails is waiting (they come a few at a time).
    thumb_notify: bool,
    /// The column view's columns to the left: the folders the shown one is in, nearest last,
    /// with their files.
    columns: Vec<(String, Arc<Vec<Entry>>)>,
    /// Each left column's rows, grouped as the folder shown is (`folder::group_order`); and
    /// the picked folder's column's.
    col_rows: Vec<Rc<Vec<Row>>>,
    /// The groups closed in each column but the shown folder's, by its folder.
    col_folded: HashMap<String, std::collections::HashSet<String>>,
    next_rows: Rc<Vec<Row>>,
    /// The column view's first column, (device, folder), when a place was opened (a folder in
    /// the path or the sidebar): the columns start there rather than at the top. Going above it
    /// starts them where that is; another device clears it.
    col_root: Option<(String, String)>,
    /// The list's columns' widths as dragged in this tab, by key; the others are as wide as
    /// `ListWidths` measures.
    pub list_w: std::collections::BTreeMap<String, f32>,
    /// Shown hidden files and the sort the columns were listed with, and whether the next
    /// listing reads them again (a refresh) instead of keeping those still on the way.
    columns_how: (bool, Sort),
    columns_stale: bool,
    /// Each left column's scroll, brought to the folder on the way; the strip of columns',
    /// brought to its right end.
    col_scrolls: Vec<UniformListScrollHandle>,
    col_strip: gpui::ScrollHandle,
    /// Each column's width dragged to, by its folder (`zip:n` for a ZIP's).
    col_ws: HashMap<String, f32>,
    /// The ZIP picked in the column view, with its columns; and the last read or unpack asked
    /// for it, so an older one is let go.
    zip: Option<strip::ZipCols>,
    zip_asked: usize,
    /// The menu of an item in the ZIP's columns: where it was opened, and the item's path.
    zip_menu: Option<(Point<Pixels>, String)>,
    /// Files Open as ZIP in columns was used on (an EPUB, an Office file): picked in the
    /// column view, they get a ZIP's columns too.
    as_zip: std::collections::HashSet<String>,
    /// The folder picked in the column view, listed in the column after the shown folder's
    /// (None while it's read); and the last listing asked for, so an older one is let go.
    next_col: Option<(String, Option<strip::Listing>)>,
    next_col_asked: usize,
    /// How wide the thumbnail view was when last drawn, for how many tiles go in a row.
    view_width: Rc<Cell<f32>>,
    selected: BTreeSet<usize>,
    /// In the tree, the folder picked in place of the one item selected, on whose row it's
    /// joined: right-clicked there. Read through `joined_pick`; anything that changes what's
    /// selected clears it.
    joined: Option<Entry>,
    /// What's been typed to go to a name, and when the last key was: a pause starts again.
    typed: String,
    typed_at: Option<std::time::Instant>,
    /// Where the keyboard's selection is: the item last clicked or stepped to.
    cursor: Option<usize>,
    /// Where a shift-click or ⇧ with an arrow selects from, up to the cursor: the item last
    /// picked without shift.
    anchor: Option<usize>,
    loading: bool,
    /// The thumbnails were let go for another folder that isn't listed yet: the old tiles still
    /// shown ask for none, as they'd be for the folder before.
    thumbs_hold: bool,
    /// The rows of tiles drawn last in this frame, until their thumbnails are asked for.
    tiles_seen: Option<std::ops::Range<usize>>,
    /// The context menu's Run script ▸ is open, and where its scripts were drawn last.
    /// The context menu's submenu open beside it: "script", "sort" or "group".
    sub: Option<&'static str>,
    sub_at: Rc<Cell<Option<gpui::Bounds<Pixels>>>>,
    /// The open submenus as drawn this frame (the one beside the menu, then Run script's
    /// folders'), set aside by `beside` for `context_menu` to put beside the menu: GPUI can't
    /// draw a `deferred` inside another.
    sub_drawn: std::cell::RefCell<Vec<gpui::AnyElement>>,
    /// The folders open in Run script ▸, each inside the one before: each shows its scripts and
    /// folders in a submenu beside its item.
    script_open: std::cell::RefCell<Vec<String>>,
    /// Where each open folder's item is, by its submenu's level, for its submenu to open beside it.
    folder_room: FolderRoom,
    /// Where the folders' submenus are, by level, so a click in one isn't outside the menu.
    folder_at: FolderAt,
    /// Where each submenu's item is in the menu, and the window's width, as last drawn: its
    /// submenu opens beside it, on the side with room.
    sub_room: SubRoom,
    /// The folder shown may have changed (or was never listed) while the tab was out of sight.
    stale: bool,
    /// The device and folder `all` was listed from, to keep the scroll when the same one is
    /// listed again.
    listed_of: (String, String),
    asked: u64,
    /// Counts the filter box's edits, so a filter or search waiting for typing to pause is
    /// dropped when more is typed.
    filter_edits: u64,
    /// Give the keyboard to the editor (or back to the list) when next drawn.
    focus_next: bool,
    /// The view the Editor goes back to when its last tab closes.
    from_view: code::Return,
    /// What fsd found anywhere on the computer, shown in place of the folder (a Search tab):
    /// the search. Going to a folder ends it.
    pub global: Option<String>,
    /// What was searched for from the path bar, in the folder shown and its subfolders (a Search
    /// tab too). The filter box's searches aren't this: they're the folder's, narrowed.
    pub in_folder: Option<String>,
    /// What a script listed, shown as a search's results are (a Search tab too).
    listed: Option<Listed>,
    /// What to open again once the folder is listed: a tab put back from the last run.
    pub reopen: Option<Reopen>,
    /// Results waiting for the folder being listed, to be shown in its place.
    pending_found: Option<Found>,
    /// Where fsd's next page of a Search tab's results starts (Load more); None: all are here.
    found_next: Option<u32>,
    /// How long the search shown took, its pages loaded since included: in the status bar.
    found_took: Option<std::time::Duration>,
    /// Selected once the folder is listed again: what was just made or renamed.
    pending_select: Option<String>,
    /// Selected with it: the rest of a range shift-clicked in another column. `pending_select`
    /// stays where the next shift-click extends from.
    pending_also: Vec<String>,
    /// What to pick in the folder of this path, once it's listed (`go_picking`).
    arrive: Option<(String, Arrive)>,
    /// The folder of this path is shown scrolled this far: as it was as a column to the left,
    /// so what was clicked in it stays under the pointer.
    arrive_at: Option<(String, Point<Pixels>)>,
    /// Done to what `pending_select` picks once it's listed: a sidebar folder's Rename or Delete.
    pending_act: Option<FolderAct>,
    /// Set when that listing is in, so the next draw (which has the window) does it.
    act_now: Option<FolderAct>,
    notice: Option<Notice>,
    /// The folder the notice names, once it's done.
    notice_to: Option<Named>,
    /// While comparing: the folder compared and its items' marks against the other pane's.
    cmp: Option<(String, HashMap<String, &'static str>)>,
    /// Files were compared by content too.
    cmp_content: bool,
    /// While comparing, the items that are the same aren't shown.
    diff_only: bool,
    /// This pane's part of a sync, in the compare bar's place.
    sync_bar: Option<Entity<crate::sync::SyncSide>>,
    edit: Option<(Edit, Subscription)>,
    menu: Option<(Point<Pixels>, bool)>,
    /// The PDF last looked at for the menu's Remove password, and whether it's locked.
    pdf_locked: Option<((String, Entry), bool)>,
    /// How the folder the menu is for stands with fsd's code index, once it answered.
    #[cfg(feature = "fsd")]
    menu_code: Option<(String, ferry_core::fsd::code::CodeOf)>,
    /// What the menu's Paste says, worked out when it opens.
    paste_label: SharedString,
    /// Whether there's anything to paste, as the menu opened.
    can_paste: bool,
    /// The header's menu, for choosing the columns, where it was opened.
    col_menu: Option<Point<Pixels>>,
    /// A script's column (`--@column`), shown after the others, and its values so far.
    script_col: Option<ScriptCol>,
    repos: git::Repos,
    tagged: tags::Tagged,
    /// The filter's menu of kind, size and time choices, where it was opened.
    narrow_menu: Option<Point<Pixels>>,
    /// A column being made wider or narrower: its key, and where the pointer and its width were
    /// when it was picked up.
    resizing: Option<(&'static str, f32, f32)>,
    pub active: bool,
    pub preview_on: bool,
    /// The width of the row of files and preview, as last drawn: the preview is left out while
    /// it's too narrow for both.
    row_w: Rc<Cell<f32>>,
    /// The status bar's width, as last drawn: the free space is left out of a narrow one.
    bar_w: Rc<Cell<f32>>,
    preview: Entity<Preview>,
    scroll: UniformListScrollHandle,
    /// Where the mouse went down in the list (its own coordinates), and the keys held.
    pressed: Option<(Point<Pixels>, gpui::Modifiers)>,
    /// The rectangle being drawn to select with the mouse.
    band: Option<band::Band>,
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
        Self::make(st, path, true, cx)
    }

    /// A pane for a tab that isn't shown: its folder is listed when it first is (`wake`).
    pub fn idle(st: Arc<AppState>, path: String, cx: &mut Context<Self>) -> Self {
        Self::make(st, path, false, cx)
    }

    /// Whether it shows what's in folder `dir` of `src`: its own folder, or one open in its tree.
    pub fn lists(&self, src: &str, dir: &str) -> bool {
        self.src == src
            && (self.path == dir || (self.kids_of == self.path && self.kids.contains_key(dir)))
    }

    /// The computer's folders `lists` is true for, for the system to follow: none in an archive,
    /// nor under a Search tab's results.
    pub fn on_computer(&self) -> impl Iterator<Item = &String> {
        let here = self.src == "pc" && !self.is_search();
        let open = (self.kids_of == self.path).then(|| self.kids.keys());
        std::iter::once(&self.path)
            .chain(open.into_iter().flatten())
            .filter(move |d| here && !ferry_core::inside::is_inside(d))
    }

    /// Lists the folder now when the tab is shown, else when it next is (`wake`): a change
    /// elsewhere isn't worth a listing nobody sees.
    pub fn reload(&mut self, shown: bool, cx: &mut Context<Self>) {
        // A Search tab's results aren't the folder under them: they stay until asked again.
        if self.is_search() {
            return;
        }
        if shown {
            self.load(cx);
        } else {
            self.stale = true;
        }
    }

    /// The tab is shown: lists the folder if it's out of date.
    pub fn wake(&mut self, cx: &mut Context<Self>) {
        if self.stale {
            self.load(cx);
        }
    }

    fn make(st: Arc<AppState>, path: String, list: bool, cx: &mut Context<Self>) -> Self {
        let dev = st.pc.clone();
        let preview = cx.new(|cx| {
            let mut p = Preview::new(cx);
            // Its changes not saved are asked for before the pane goes (`unsaved`).
            p.edits_pdf = true;
            p
        });
        // The preview widened or narrowed is drawn again with the pane.
        cx.observe(&preview, |_, _, cx| cx.notify()).detach();
        cx.subscribe(&preview, |this, pv, ev, cx| this.preview_event(&pv, ev, cx))
            .detach();
        // A closed tab's pictures leave the window's atlas too (deferred: the window may be
        // in the middle of an update, which `drop_image` can't reach).
        cx.on_release(|this: &mut Pane, cx| {
            let mut imgs = this.thumbs.clear();
            imgs.append(&mut this.doomed_thumbs);
            cx.defer(move |cx| {
                for i in imgs {
                    cx.drop_image(i, None);
                }
            });
        })
        .detach();
        let mut this = Pane {
            hot: Default::default(),
            label: dev.label(),
            dev,
            st,
            src: "pc".into(),
            path,
            got: 0,
            total: 0,
            loading_more: false,
            fallback: None,
            offline: None,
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
            found_all: vec![],
            searching: false,
            sort: Sort::default(),
            view: View::List,
            tree: false,
            group: Group::None,
            folded: Default::default(),
            folded_out: 0,
            kids: HashMap::new(),
            kids_of: String::new(),
            places: vec![],
            rows: vec![],
            docs: vec![],
            doc_at: 0,
            peek: None,
            peek_on: false,
            loose: None,
            telling: 0,
            closed_docs: vec![],
            code_open: HashMap::new(),
            timeline: Default::default(),
            code_rows: None,
            tree_gone: Default::default(),
            tree_menu: None,
            doc_menu: None,
            tree_scroll: Default::default(),
            tree_folded: false,
            tree_reveal: None,
            script_run: None,
            one: None,
            book: None,
            dbv: None,
            dupes: None,
            go_to: None,
            hidden: crate::settings::prefs(cx).hidden,
            space: vec![],
            space_of: String::new(),
            typing: None,
            path_ui: Default::default(),
            sub_list: None,
            place: None,
            bar_room: 400.,
            crumb_room: Default::default(),
            thumbs: thumbcache::Cache::new(THUMBS_KEPT),
            doomed_thumbs: vec![],
            thumb_notify: false,
            columns: vec![],
            col_root: None,
            list_w: Default::default(),
            columns_how: (false, Sort::default()),
            columns_stale: false,
            col_scrolls: vec![],
            col_rows: vec![],
            col_folded: HashMap::new(),
            next_rows: Rc::default(),
            col_strip: gpui::ScrollHandle::new(),
            col_ws: HashMap::new(),
            zip: None,
            zip_asked: 0,
            zip_menu: None,
            as_zip: Default::default(),
            next_col: None,
            next_col_asked: 0,
            view_width: Rc::new(Cell::new(0.0)),
            selected: BTreeSet::new(),
            joined: None,
            typed: String::new(),
            typed_at: None,
            cursor: None,
            anchor: None,
            loading: false,
            thumbs_hold: false,
            tiles_seen: None,
            sub: None,
            sub_at: Rc::new(Cell::new(None)),
            sub_drawn: Default::default(),
            script_open: Default::default(),
            folder_room: Rc::default(),
            folder_at: Rc::default(),
            sub_room: Rc::default(),
            stale: false,
            listed_of: (String::new(), String::new()),
            asked: 0,
            filter_edits: 0,
            focus_next: false,
            from_view: Default::default(),
            pending_select: None,
            pending_also: vec![],
            arrive: None,
            arrive_at: None,
            global: None,
            in_folder: None,
            listed: None,
            reopen: None,
            pending_found: None,
            found_next: None,
            found_took: None,
            pending_act: None,
            act_now: None,

            notice: None,
            notice_to: None,
            cmp: None,
            cmp_content: false,
            diff_only: false,
            sync_bar: None,
            edit: None,
            menu: None,
            pdf_locked: None,
            #[cfg(feature = "fsd")]
            menu_code: None,
            paste_label: "Paste".into(),
            can_paste: false,
            col_menu: None,
            script_col: None,
            repos: Default::default(),
            tagged: Default::default(),
            narrow_menu: None,
            resizing: None,
            active: false,
            preview_on: false,
            row_w: Rc::new(Cell::new(f32::MAX)),
            bar_w: Rc::default(),
            preview,
            scroll: UniformListScrollHandle::new(),
            pressed: None,
            band: None,
            focus: cx.focus_handle(),
        };
        if list {
            this.load(cx);
        } else {
            this.stale = true;
        }
        this
    }

    /// Whether the folder shown is one of the computer's on its disk, where the system's own
    /// tools (Get Info, the Trash, a terminal) work: not an archive opened as a folder.
    pub(super) fn on_disk(&self) -> bool {
        self.src == "pc" && !ferry_core::inside::is_inside(&self.path)
    }

    /// The device's key for the caches (thumbnails, previews): "pc", or its kind and
    /// serial number (`Device::key`).
    fn cache_key(&self) -> String {
        if self.src == "pc" {
            "pc".into()
        } else {
            self.dev.key()
        }
    }

    pub fn focus(&self, window: &mut Window, cx: &mut gpui::App) {
        match &self.dupes {
            Some((d, _)) => {
                let h = gpui::Focusable::focus_handle(d.read(cx), cx);
                window.focus(&h, cx)
            }
            None => window.focus(&self.focus, cx),
        }
    }

    /// Shows `path` on `src` (the history remembers where it was).
    pub fn go(&mut self, src: &str, path: String, cx: &mut Context<Self>) {
        // The folder under a search's results is somewhere else than the results.
        if src == self.src && path == self.path && !self.is_search() {
            return;
        }
        let was = self.here();
        if self.is_search() {
            // A result: its folder isn't one gone down to from the folder under the results.
            self.col_root = Some((src.to_string(), path.clone()));
        }
        if self.switch(src, path, cx) {
            self.back.push(was);
            self.forward.clear();
        }
    }

    /// As `go`, picking `how` says there in the column view.
    fn go_picking(&mut self, src: &str, path: String, how: Arrive, cx: &mut Context<Self>) {
        // Here already: `go` lists nothing, and this would wait for some later listing.
        if src == self.src && path == self.path && !self.is_search() {
            return;
        }
        self.go(src, path.clone(), cx);
        if self.view == View::Columns && self.path == path {
            self.arrive = Some((path, how));
        }
    }

    /// Where the tab is, for Back and Forward.
    fn here(&self) -> Past {
        Past {
            src: self.src.clone(),
            path: self.path.clone(),
            search: self.search_shown(),
        }
    }

    /// The search a Search tab shows: anywhere on the computer, or from its path bar; or a
    /// script's list.
    pub fn search_shown(&self) -> Option<Reopen> {
        if let Some(l) = &self.listed {
            return Some(Reopen::Listed(l.clone()));
        }
        match (&self.global, &self.in_folder) {
            (Some(q), _) => Some(Reopen::Search(q.clone())),
            (None, Some(q)) => Some(Reopen::SearchHere(q.clone())),
            (None, None) => None,
        }
    }

    /// Whether this is a Search tab.
    pub(crate) fn is_search(&self) -> bool {
        self.is_from_anywhere() || self.in_folder.is_some()
    }

    /// Whether the results shown are from any folder, not the one under them: a search of the
    /// computer's, or a script's list. The filter box then narrows them.
    pub(crate) fn is_from_anywhere(&self) -> bool {
        self.global.is_some() || self.listed.is_some()
    }

    /// What a script runs on here: what's picked, else all of a search's results; and the
    /// search. Err while there's no telling what that is, rather than the folder under the
    /// results, which nobody sees.
    pub fn script_items(
        &self,
    ) -> Result<(Vec<String>, Option<ferry_core::scripts::Searched>), String> {
        let searched = self
            .found
            .as_ref()
            .map(|(text, complete)| ferry_core::scripts::Searched {
                text: text.clone(),
                dir: (!self.is_from_anywhere()).then(|| self.path.clone()),
                complete: *complete,
            });
        let picked = self.chosen_paths();
        if !picked.is_empty() {
            return Ok((picked, searched));
        }
        let coming = self.searching
            || self.pending_found.is_some()
            || matches!(
                self.reopen,
                Some(Reopen::Search(_) | Reopen::SearchHere(_) | Reopen::Listed(_))
            );
        if coming {
            return Err("Still searching: run the script once the results are in.".into());
        }
        if searched.is_none() && !self.is_search() {
            return Ok((vec![], None));
        }
        let all: Vec<String> = match &self.found {
            Some(_) => self.found_shown().into_iter().map(|e| e.path).collect(),
            None => vec![],
        };
        if all.is_empty() {
            return Err("There are no results here to run the script on.".into());
        }
        Ok((all, searched))
    }

    /// A Search tab is a folder's again.
    fn end_search(&mut self, cx: &mut Context<Self>) {
        if self.is_from_anywhere() && !self.filter_text.is_empty() {
            // It narrowed the results, not the folder.
            self.set_filter_text("", cx);
        }
        self.global = None;
        self.listed = None;
        if self.in_folder.take().is_some() {
            // Or the folder would be filtered by the words searched for.
            self.set_filter_text("", cx);
        }
    }

    /// What a preview's buttons asked for: the files' preview (`self.preview`), or one of the
    /// Editor view's (its preview tab, a file kept in a tab), which go among the files in their
    /// folder as the tree lists them rather than the list's.
    fn preview_event(
        &mut self,
        pv: &Entity<Preview>,
        ev: &crate::preview::PreviewEvent,
        cx: &mut Context<Self>,
    ) {
        use crate::preview::PreviewEvent as Ev;
        let files = *pv == self.preview;
        match ev {
            Ev::Step(by) if files => self.step_picture(*by, cx),
            Ev::Step(by) => self.step_file_doc(pv, |at| at.checked_add_signed(*by), cx),
            Ev::GoTo(place) if files => self.go_to_picture(*place, cx),
            Ev::GoTo(place) => {
                let to = place.checked_sub(1);
                self.step_file_doc(pv, move |_| to, cx)
            }
            Ev::Changed => self.load(cx),
            Ev::Prefs => cx.emit(PaneEvent::Moved),
            Ev::EditBook(p) => self.open_book(p.clone(), cx),
            Ev::CopyOut(path) => cx.emit(PaneEvent::Clip {
                paths: vec![path.clone()],
                moving: false,
            }),
            Ev::OpenOutside(e) => self.open_outside(e.clone(), cx),
            // In a pane of its own, as Open does, also for text that Open edits.
            Ev::OpenDb(e) => cx.emit(PaneEvent::OpenDb(e.clone())),
            Ev::OpenFile(e) => self.open_file(e.clone(), cx),
        }
    }

    /// The folder the column view's first column lists, on the computer.
    pub fn col_root(&self) -> Option<String> {
        self.col_root
            .as_ref()
            .filter(|(s, _)| s == "pc" && self.src == "pc")
            .map(|r| r.1.clone())
    }

    /// Put back as it was (`p.view` set): in columns, starting at `root` when the folder shown is
    /// there or in it, else at the folder shown, and listed again with the folders on the way
    /// (the listing begun as the pane was made had none: it wasn't in columns yet).
    pub fn restore_columns(&mut self, root: Option<String>, cx: &mut Context<Self>) {
        if self.view != View::Columns {
            return;
        }
        let root = root
            .filter(|r| *r == self.path || crate::app::inside(r, &self.path))
            .unwrap_or_else(|| self.path.clone());
        self.col_root = Some((self.src.clone(), root));
        // A tab not shown yet lists its folder when it is, in columns then.
        if !self.stale {
            self.load(cx);
        }
    }

    /// As `go`, the column view then starting at `path`: what opens a folder from anywhere but the
    /// files listed (the path, the sidebar, the palette, a panel). Here already, the columns start
    /// there. `go` alone is for going on from the folder shown, which keeps its columns.
    pub fn open_place(&mut self, src: &str, path: String, cx: &mut Context<Self>) {
        self.col_root = Some((src.to_string(), path.clone()));
        if src == self.src && path == self.path && !self.is_search() {
            self.load(cx);
        } else {
            self.go(src, path, cx);
        }
    }

    /// The column view starts at `root` on `src`, for a folder in it about to be shown.
    pub fn start_columns(&mut self, src: &str, root: String) {
        self.col_root = Some((src.to_string(), root));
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
                // A search Back was to run again, its folder not listed yet.
                self.reopen = None;
                self.end_search(cx);
                self.plain_filter_hint(cx);
                if src != self.src {
                    self.label = dev.label();
                    self.dev = dev;
                    self.src = src.to_string();
                    // The pictures were for the other device's files.
                    self.clear_thumbs();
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
        self.back.retain(|p| p.src != src);
        self.forward.retain(|p| p.src != src);
        if self.src == src {
            self.col_root = Some(("pc".into(), home.clone()));
            self.switch("pc", home, cx);
        }
    }

    /// The folder picked in place of the item selected, while it's still joined on its row.
    fn joined_pick(&self) -> Option<&Entry> {
        let e = self.joined.as_ref()?;
        let i = *self.selected.first().filter(|_| self.selected.len() == 1)?;
        let over = &self.places.get(i)?.over;
        over.iter().any(|o| o.path == e.path).then_some(e)
    }

    fn chosen(&self) -> Vec<Entry> {
        if let Some(e) = self.joined_pick() {
            return vec![e.clone()];
        }
        self.selected
            .iter()
            .filter_map(|&i| self.entries.get(i).cloned())
            .collect()
    }

    /// The paths of the items picked, as a set to look names up in.
    fn chosen_set(&self) -> std::collections::HashSet<String> {
        if let Some(e) = self.joined_pick() {
            return std::iter::once(e.path.clone()).collect();
        }
        self.selected
            .iter()
            .filter_map(|&i| self.entries.get(i).map(|e| e.path.clone()))
            .collect()
    }

    /// The items picked, without those in a folder (or archive) that is picked too, as they go
    /// with it: what's deleted, copied, moved or archived. An open folder of the tree and its
    /// items are picked together by a shift-click.
    fn chosen_whole(&self) -> Vec<Entry> {
        folder::outermost(self.chosen())
    }

    #[cfg(test)]
    pub(crate) fn pick_named(&mut self, names: &[&str]) {
        let all = self.entries.iter().enumerate();
        let all = all.filter(|(_, e)| names.contains(&e.name.as_str()));
        self.selected = all.map(|(i, _)| i).collect();
    }

    /// Nothing picked any more, and nowhere for a shift-click to select from.
    fn pick_none(&mut self) {
        self.selected.clear();
        self.joined = None;
        self.anchor = None;
    }

    /// What's picked, by path, to pick again (`pick_again`) once the list is laid out anew.
    fn picked(&self) -> Picked {
        let path = |i: Option<usize>| i.and_then(|i| self.entries.get(i)).map(|e| e.path.clone());
        Picked {
            chosen: self.chosen_set(),
            cursor: path(self.cursor),
            anchor: path(self.anchor),
            joined: self.joined_pick().map(|e| e.path.clone()),
        }
    }

    /// Picks the items `p` names, where they still are; for a cursor or an anchor that's gone,
    /// the first of them.
    fn pick_again(&mut self, p: Picked) {
        self.selected = folder::restore_selection(&self.entries, &p.chosen);
        // A folder picked on the row it's joined on is still there, or has its own row now.
        self.joined = None;
        if let Some(path) = p.joined.filter(|_| self.selected.is_empty()) {
            let on = self.places.iter().enumerate().find_map(|(i, at)| {
                let e = at.over.iter().find(|o| o.path == path)?;
                Some((i, e.clone()))
            });
            if let Some((i, e)) = on {
                self.selected = BTreeSet::from([i]);
                self.joined = Some(e);
            }
        }
        let first = self.selected.first().copied();
        let at = |path: Option<String>| {
            path.and_then(|p| self.entries.iter().position(|e| e.path == p))
                .or(first)
        };
        (self.cursor, self.anchor) = (at(p.cursor), at(p.anchor));
    }

    /// How many items are picked, and the bytes of the files among them, counted in place.
    fn chosen_totals(&self) -> (usize, u64) {
        self.selected
            .iter()
            .filter_map(|&i| self.entries.get(i))
            .fold((0, 0), |(n, b), e| {
                (n + 1, b + if e.dir { 0 } else { e.size })
            })
    }

    /// The paths of the items picked.
    pub fn chosen_paths(&self) -> Vec<String> {
        self.chosen().into_iter().map(|e| e.path).collect()
    }

    /// Whether the folder `dir` is listed here: the folder shown, or one open in its tree or
    /// in the Editor view's.
    pub fn shows(&self, dir: &str) -> bool {
        self.path == dir
            || self.kids.contains_key(dir)
            || self.code_open.contains_key(dir)
            || self.in_column(dir)
    }

    /// Whether `dir` has a column of its own in the column view, other than the shown folder's.
    fn in_column(&self, dir: &str) -> bool {
        self.view == View::Columns
            && (self.columns.iter().any(|(d, _)| d == dir)
                || self.next_col.as_ref().is_some_and(|n| n.0 == dir))
    }

    /// Lists again when one of `dirs`, changed, is shown here (`shows`), the columns too when
    /// it's one of theirs.
    pub fn relist_if_shown(&mut self, dirs: &[&str], cx: &mut Context<Self>) {
        if self.is_search() || !dirs.iter().any(|d| self.shows(d)) {
            return;
        }
        if dirs.iter().any(|d| self.in_column(d)) {
            self.columns_stale = true;
        }
        self.load(cx);
    }

    /// Whether hidden files are shown.
    pub fn hidden(&self) -> bool {
        self.hidden
    }

    /// Picks the folder `path` on `src` in its parent folder, then deletes it there:
    /// a sidebar folder's menu.
    pub fn act_on(&mut self, src: &str, path: String, act: FolderAct, cx: &mut Context<Self>) {
        self.pending_act = Some(act);
        self.show_file(src, path, cx);
    }

    /// Shows `path` on `src` selected, in its folder, where the column view then starts.
    pub fn show_file(&mut self, src: &str, path: String, cx: &mut Context<Self>) {
        let dir = dirname(&path);
        self.pending_select = Some(path);
        self.open_place(src, dir, cx);
    }

    /// Shows the computer's folder `path`, asked for in Settings: as `open_place`, but for one of
    /// Ferry's own, whose columns start at the "ferry-files" folder it's in.
    pub fn show_from_settings(&mut self, path: String, cx: &mut Context<Self>) {
        let Some(root) = ferry_core::settings::own_folder(&path) else {
            return self.open_place("pc", path, cx);
        };
        self.col_root = Some(("pc".to_string(), root));
        if self.src == "pc" && self.path == path {
            self.load(cx);
        } else {
            self.go("pc", path, cx);
        }
    }

    /// Whether a video or sound plays in the tab's preview.
    pub fn playing(&self, cx: &App) -> bool {
        self.preview_on && self.preview.read(cx).playing(cx)
    }

    /// What the tab shows.
    pub fn kind(&self) -> TabKind {
        if self.dupes.is_some() {
            TabKind::Duplicates
        } else if self.dbv.is_some() {
            TabKind::Database
        } else if let Some(o) = self.one() {
            o.kind()
        } else if self.is_search() {
            TabKind::Search
        } else {
            TabKind::Files
        }
    }

    /// Whether the files are hidden behind what's read: a book, or the preview filling the
    /// pane.
    pub fn covered(&self, cx: &App) -> bool {
        self.book.is_some()
            || (self.preview_shown() && self.view != View::Code && self.preview.read(cx).max)
    }

    /// Whether it has a bar for its grip and Close: a book and Find duplicates have none.
    pub(crate) fn has_bar(&self) -> bool {
        self.book.is_none() && self.dupes.is_none()
    }

    /// The tab's name: the database's, the search's, else the folder's.
    pub fn tab_name(&self, cx: &App) -> SharedString {
        if let Some((v, _)) = &self.dupes {
            return v.read(cx).title().into();
        }
        if let (None, Some(o)) = (&self.dbv, self.one()) {
            return o.name().into();
        }
        match (&self.dbv, self.global.as_ref().or(self.in_folder.as_ref())) {
            (Some((v, _)), _) => v.read(cx).name().into(),
            _ if self.listed.is_some() => self
                .listed
                .as_ref()
                .map_or_else(Default::default, |l| l.title.clone()),
            (None, Some(q)) => format!("`{q}`").into(),
            _ => folder_name(&self.label, &self.path),
        }
    }

    /// What a tab's name in full is, for its tooltip: the folder's whole path (native on the
    /// computer, after the device's name elsewhere), else its name.
    pub fn tab_tip(&self, cx: &App) -> SharedString {
        match self.kind() {
            TabKind::Files if self.src == "pc" => self.shown_path(&self.path).into(),
            TabKind::Editor | TabKind::Document => {
                let path = self.one().map_or("", Opening::path);
                match self.src == "pc" {
                    true => self.shown_path(path).into(),
                    false => format!("{}: {path}", self.label).into(),
                }
            }
            TabKind::Files => format!("{}: {}", self.label, self.path).into(),
            TabKind::Search if !self.is_from_anywhere() => format!(
                "{} in {}",
                self.tab_name(cx),
                folder_name(&self.label, &self.path)
            )
            .into(),
            _ => self.tab_name(cx),
        }
    }

    /// The database put away: the files shown again.
    pub fn drop_db(&mut self, cx: &mut Context<Self>) {
        self.dbv = None;
        self.focus_next = true;
        cx.notify();
    }

    /// Shows Find duplicates' results `v` in place of the files, the window following them with
    /// `sub`.
    pub fn show_dupes(
        &mut self,
        v: Entity<crate::dupes::DupesView>,
        sub: Subscription,
        cx: &mut Context<Self>,
    ) {
        self.dupes = Some((v, sub));
        self.focus_next = true;
        cx.notify();
    }

    /// Find duplicates' results put away: the files shown again.
    pub fn drop_dupes(&mut self, cx: &mut Context<Self>) {
        self.dupes = None;
        self.focus_next = true;
        cx.notify();
    }

    /// Find duplicates' results shown in place of the files, if they are.
    pub fn dupes_view(&self) -> Option<&Entity<crate::dupes::DupesView>> {
        self.dupes.as_ref().map(|d| &d.0)
    }

    /// The database shown in place of the files, if one is.
    pub fn db_view(&self) -> Option<&Entity<crate::db::DbView>> {
        self.dbv.as_ref().map(|d| &d.0)
    }

    /// Says what in this pane has changes not saved, if anything: a file being edited, a book, a
    /// PDF's contents or pages.
    pub fn unsaved(&self, cx: &App) -> Option<String> {
        if let Some(name) = self.preview.read(cx).unsaved_pdf(cx) {
            return Some(format!(
                "{name} has changes that aren't saved: save or discard them first."
            ));
        }
        let what = if self.editors().any(|e| e.read(cx).is_dirty(cx)) {
            "The file being edited"
        } else if self
            .book
            .as_ref()
            .is_some_and(|(b, _)| b.read(cx).dirty(cx))
        {
            "The book"
        } else if self
            .dbv
            .as_ref()
            .is_some_and(|(d, _)| d.read(cx).unsaved(cx))
        {
            "The SQL script"
        } else {
            return None;
        };
        Some(format!(
            "{what} has changes that aren't saved: save them, or close it first."
        ))
    }

    /// Says something in the notifications: a transfer's result, an error.
    /// As `tell`, with Retry for a copy or move that stopped or failed.
    pub fn tell_again(
        &mut self,
        words: String,
        error: bool,
        again: Option<Again>,
        to: Option<Named>,
        cx: &mut Context<Self>,
    ) {
        self.notice_to = to;
        match again {
            Some(a) => {
                self.notice = Some(Notice::Again(words, error, a));
                cx.notify();
            }
            None => {
                self.notice = Some(if error {
                    Notice::Error(words)
                } else {
                    Notice::Done(words)
                });
                cx.notify();
            }
        }
    }

    /// Runs `query` with fsd once the folder being listed is: a new tab made to show it.
    pub(crate) fn search_when_listed(&mut self, query: String, cx: &mut Context<Self>) {
        if self.loading {
            self.reopen = Some(Reopen::Search(query));
        } else {
            self.reopen_now(Reopen::Search(query), cx);
        }
    }

    /// What was said last (done, an error), handed over once: the window's notifications keep it
    /// from then on. Work going on stays here.
    pub(crate) fn take_said(&mut self) -> Option<Said> {
        let mut said = match self.notice.take()? {
            Notice::Done(w) => Said::new(w, false),
            Notice::Error(w) => Said::new(w, true),
            Notice::Found(w, query) => Said {
                found: Some(query),
                ..Said::new(w, false)
            },
            Notice::Again(w, error, again) => Said {
                again: Some(again),
                ..Said::new(w, error)
            },
            doing => {
                self.notice = Some(doing);
                return None;
            }
        };
        said.to = self.notice_to.take();
        Some(said)
    }

    /// `tell`, of something put in folder `to`, which its words name.
    pub(crate) fn tell_of(
        &mut self,
        words: String,
        error: bool,
        to: Named,
        cx: &mut Context<Self>,
    ) {
        self.tell(words, error, cx);
        self.notice_to = Some(to);
    }

    /// The work going on, changing as it does (a count going up too).
    pub(crate) fn doing_now(&self) -> Option<String> {
        match self.notice.as_ref()? {
            Notice::Working(w) => Some(w.clone()),
            Notice::Counting(w, m) => Some(format!("{w} {} {}", m.done(), m.stopped())),
            _ => None,
        }
    }

    /// Whether what `query` found on the computer is what's shown.
    #[cfg(feature = "fsd")]
    pub(crate) fn shows_search(&self, query: Option<&str>) -> bool {
        query.is_some() && self.global.as_deref() == query
    }

    pub fn tell(&mut self, words: String, error: bool, cx: &mut Context<Self>) {
        self.notice_to = None;
        self.notice = Some(if error {
            Notice::Error(words)
        } else {
            Notice::Done(words)
        });
        cx.notify();
    }
}

impl Render for Pane {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        for old in std::mem::take(&mut self.doomed_thumbs) {
            cx.drop_image(old, Some(window));
        }
        measure_list(window, cx);
        self.fill_script_col(cx);
        // The path gets about what's left of half the window after the toolbar's buttons.
        self.bar_room = (f32::from(window.viewport_size().width) / 2. - 324.).max(120.);
        // What a sidebar folder's menu asked for, once the folder is picked (only that one).
        if let Some(act) = self.act_now.take() {
            match act {
                FolderAct::FolderMenu(at) => {
                    self.pick_none();
                    self.open_menu(at, false, cx)
                }
                _ if self.selected.len() != 1 => {}
                FolderAct::Delete => self.delete(&Delete, window, cx),
                FolderAct::Rename => self.rename(&Rename, window, cx),
                FolderAct::Menu(at) => self.open_menu(at, true, cx),
            }
        }
        if std::mem::take(&mut self.focus_next) {
            // Tabs left open in the Editor aren't shown in the other views.
            let doc = self.doc().filter(|_| self.view == View::Code);
            match doc {
                Some(ed) => ed.update(cx, |x, cx| x.focus(window, cx)),
                None => self.focus(window, cx),
            }
        }
        if let Some((v, _)) = &self.dbv {
            let grip = self.place.map(|at| (at, cx.entity_id()));
            v.update(cx, |v, _| v.place = grip);
        }
        let shown: Option<gpui::AnyView> = self
            .book
            .as_ref()
            .map(|b| b.0.clone().into())
            .or_else(|| self.dbv.as_ref().map(|d| d.0.clone().into()))
            .or_else(|| self.dupes.as_ref().map(|d| d.0.clone().into()));
        if let Some(pl) = shown {
            return div()
                .id("pane")
                .role(gpui::Role::Group)
                .aria_label(self.tab_name(cx))
                .track_focus(&crate::reach::stop(&self.focus))
                .size_full()
                .min_w_0()
                .flex()
                .flex_col()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|_, _, _, cx| cx.emit(PaneEvent::Activated)),
                )
                .child(div().flex_1().min_h_0().child(pl))
                .into_any_element();
        }
        if self.one.is_some() {
            return self.one_view(cx);
        }
        // The Editor: the toolbar, then the tree and the tabs in place of the files and the
        // status bar. Only the pane's shortcuts that don't act on the files work in it, so keys
        // the editor leaves don't reach a list that isn't shown.
        if self.view == View::Code {
            return div()
                .id("pane")
                .role(gpui::Role::Group)
                .aria_label(self.tab_name(cx))
                .track_focus(&crate::reach::stop(&self.focus))
                .key_context(CONTEXT)
                .on_action(cx.listener(Self::back))
                .on_action(cx.listener(Self::forward))
                .on_action(cx.listener(Self::up))
                .on_action(cx.listener(Self::refresh))
                .on_action(cx.listener(Self::toggle_view))
                .on_action(cx.listener(Self::view_list))
                .on_action(cx.listener(Self::view_thumbs))
                .on_action(cx.listener(Self::view_columns))
                .on_action(cx.listener(Self::view_code))
                .on_action(cx.listener(|this, _: &crate::editor::NextChange, w, cx| {
                    this.go_to_change(false, w, cx)
                }))
                .on_action(cx.listener(|this, _: &crate::editor::PrevChange, w, cx| {
                    this.go_to_change(true, w, cx)
                }))
                .on_action(cx.listener(Self::type_path))
                .on_action(cx.listener(Self::toggle_terminal))
                .on_action(cx.listener(Self::toggle_hidden))
                .on_action(cx.listener(Self::new_folder))
                .on_action(cx.listener(Self::new_text_file))
                .on_action(
                    cx.listener(|this, _: &crate::app::CloseTab, _, cx| this.close_shown_doc(cx)),
                )
                .on_action(
                    cx.listener(|this, _: &crate::app::ReopenDoc, _, cx| this.reopen_doc(cx)),
                )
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
                .child(self.toolbar(window, cx))
                .children(self.sync_bar.clone())
                .children(self.compare_bar(cx))
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .flex()
                        .flex_col()
                        .on_drag_move(crate::split::follow(SCRIPT_LOG))
                        .on_drop(crate::split::done)
                        .child(self.code_view(cx))
                        .children(self.script_strip(cx)),
                )
                .child(self.code_status(cx))
                .children(self.tree_menu_view(cx))
                .children(self.doc_menu_view(cx))
                .into_any_element();
        }
        // Clipped: the header's columns keep their widths, so in a pane narrowed by the preview
        // they would run on under it.
        let columns = self.view == View::Columns;
        let files = div()
            .flex_1()
            .min_w_0()
            .overflow_hidden()
            .flex()
            .flex_col()
            .when(!columns, |d| {
                d.children((self.view != View::Thumbs).then(|| self.header(cx)))
            })
            .child(self.list(cx))
            .children(self.more_bar(cx))
            .children(self.found_more_bar(cx));
        // In columns, the folders on the way and the one shown are a strip that scrolls sideways
        // when they don't fit.
        let files = if columns {
            self.strip(files.into_any_element(), cx)
        } else {
            files.into_any_element()
        };

        div()
            .id("pane")
            .role(gpui::Role::Group)
            .aria_label(self.tab_name(cx))
            .track_focus(&crate::reach::stop(&self.focus))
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
            .on_action(cx.listener(Self::paste_into))
            .on_action(cx.listener(Self::copy_to_other))
            .on_action(cx.listener(Self::send_nearby))
            .on_action(cx.listener(Self::download_from_web))
            .on_action(cx.listener(Self::move_to_other))
            .on_action(cx.listener(Self::toggle_preview))
            .on_action(cx.listener(Self::toggle_preview_max))
            .on_action(cx.listener(Self::switch_preview_focus))
            .on_action(cx.listener(Self::find))
            .on_action(cx.listener(Self::upload))
            .on_action(cx.listener(Self::download))
            .on_action(cx.listener(Self::toggle_view))
            .on_action(cx.listener(Self::view_list))
            .on_action(cx.listener(Self::view_thumbs))
            .on_action(cx.listener(Self::view_columns))
            .on_action(cx.listener(Self::view_code))
            .on_action(cx.listener(Self::add_fav))
            .on_action(cx.listener(Self::open_in_tab))
            .on_action(cx.listener(Self::open_in_pane))
            .on_action(cx.listener(Self::compare_pane))
            .on_action(cx.listener(Self::edit_text))
            .on_action(cx.listener(Self::read_book))
            .on_action(cx.listener(Self::check_book))
            .on_action(cx.listener(Self::show_as_text))
            .on_action(cx.listener(Self::show_as_bytes))
            .on_action(cx.listener(Self::open_as_archive))
            .on_action(cx.listener(Self::open_as_zip))
            .on_action(cx.listener(Self::open_as_video))
            .on_action(cx.listener(Self::open_location))
            .on_action(cx.listener(Self::convert_to_zip))
            .on_action(cx.listener(Self::merge_archive))
            .on_action(cx.listener(Self::convert_to_fsid))
            .on_action(cx.listener(Self::reduce_pdf))
            .on_action(cx.listener(Self::convert_pictures))
            .on_action(cx.listener(Self::unlock_pdf))
            .on_action(cx.listener(Self::merge_pdfs))
            .on_action(cx.listener(Self::archive_as_zip))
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
            .on_action(cx.listener(|this, _: &SortByTags, _, cx| {
                this.set_sort(this.sort.by(SortKey::Tags), cx)
            }))
            .on_action(cx.listener(|this, _: &SortAscending, _, cx| {
                let sort = this.sort;
                this.set_sort(
                    Sort {
                        down: false,
                        ..sort
                    },
                    cx,
                )
            }))
            .on_action(cx.listener(|this, _: &SortDescending, _, cx| {
                let sort = this.sort;
                this.set_sort(Sort { down: true, ..sort }, cx)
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
            .child(self.toolbar(window, cx))
            .children(self.filter_line(window, cx))
            .children(self.sync_bar.clone())
            .children(self.compare_bar(cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .on_drag_move(crate::split::follow(SCRIPT_LOG))
                    .on_drop(crate::split::done)
                    .child(self.files_row(files, cx))
                    .children(self.script_strip(cx)),
            )
            .child(self.status(cx))
            .children(self.context_menu(cx).into_iter().flatten())
            .children(self.zip_menu_view(cx))
            .children(self.col_menu(cx))
            .children(self.narrow_dropdown(cx))
            .into_any_element()
    }
}
#[cfg(test)]
mod tests;
