//! The text editor: text in a view of its own, with code in colour (ferry-core's
//! `preview::highlight`), line numbers, find and replace, and undo. It knows nothing of where the
//! text is kept: `Editor::new` is a whole view with a status bar, `text_box` a box in a form,
//! `log_box` one to read; Save asks its owner to keep the text (`EditorEvent::Save`), which then
//! calls `mark_saved`. A file on a device is edited with `file_editor.rs`, which has this inside.

use crate::icons::Icon;
use crate::text_field::{FieldEvent, TextField};
use crate::theme::theme;
use crate::widgets::icon_button;
use ferry_core::find::FindOpts;
use ferry_core::preview::highlight;
use gpui::{
    App, Bounds, ClipboardItem, Context, Entity, EntityInputHandler, EventEmitter, FocusHandle,
    Focusable, MouseButton, MouseDownEvent, MouseMoveEvent, Pixels, Point, ScrollStrategy,
    StyledText, Subscription, UTF16Selection, UniformListScrollHandle, Window, actions, canvas,
    div, prelude::*, px,
};
use std::cell::{Cell, RefCell};
use std::ops::Range;
use std::rc::Rc;

mod changes;
mod choose;
mod draw;
mod edits;
mod find;
mod history;
mod input;
mod layout;
mod mouse;
mod moves;
mod runs;
mod text;
mod whole;
mod wrap;

pub use changes::Blamed;

pub use self::choose::{Chosen, Pieces, Run};
use self::history::{History, bytes_of};
pub use self::runs::Runs;
use self::text::{
    Eol, PIECE, byte_at_column, column, piece_end, selection_counts, shown, visible, without_bom,
};
pub use self::text::{language, to_lf};

actions!(
    editor,
    [
        Left,
        Right,
        Up,
        Down,
        Home,
        End,
        DocStart,
        DocEnd,
        PageUp,
        PageDown,
        SelectLeft,
        SelectRight,
        SelectUp,
        SelectDown,
        SelectHome,
        SelectEnd,
        SelectAll,
        Backspace,
        Delete,
        Newline,
        Indent,
        Outdent,
        Copy,
        Cut,
        Paste,
        Undo,
        Redo,
        Save,
        Find,
        FindCase,
        FindWord,
        FindRegex,
        FindKeepCase,
        FindPrev,
        FindReplace,
        ReplaceAll,
        Close,
        WordLeft,
        WordRight,
        SelectWordLeft,
        SelectWordRight,
        SelectDocStart,
        SelectDocEnd,
        DeleteWordLeft,
        DeleteWordRight,
        DeleteLineLeft,
        Format,
        Minify,
        NextChange,
        PrevChange
    ]
);

const CONTEXT: &str = "Editor";
/// The find widget, where the find options' keys work too.
const FIND_CONTEXT: &str = "EditorFind";
/// The replace field, where ⌘Enter replaces every match.
const REPLACE_CONTEXT: &str = "EditorReplace";
/// At most this many matches are found and marked.
const FIND_MAX: usize = 10_000;
/// A line's height, in step with the code's size (Settings > General).
fn line_h() -> f32 {
    crate::theme::size::code_line()
}
/// Empty room below the last line, and while the find widget is open above the first, which the
/// text scrolls into. The room above is as high as the widget with its replace row, and a little
/// more, so that the first lines can be read under it. A text box in a form (`bare`) has none.
const ROOM_TOP: f32 = 70.0;
const ROOM_END: f32 = 200.0;
const GUTTER: f32 = 56.0;
/// Code is coloured up to this size; bigger files are plain.
const COLOUR_MAX: usize = 1024 * 1024;
/// A tab is shown this many spaces wide.
const TAB: usize = 4;

pub fn bind_keys(cx: &mut App) {
    let c = Some(CONTEXT);
    cx.bind_keys([
        crate::keys::key("left", Left, c, cx),
        crate::keys::key("right", Right, c, cx),
        crate::keys::key("up", Up, c, cx),
        crate::keys::key("down", Down, c, cx),
        crate::keys::key("home", Home, c, cx),
        crate::keys::key("end", End, c, cx),
        crate::keys::key("secondary-home", DocStart, c, cx),
        crate::keys::key("secondary-end", DocEnd, c, cx),
        crate::keys::key("secondary-up", DocStart, c, cx),
        crate::keys::key("secondary-down", DocEnd, c, cx),
        crate::keys::key("pageup", PageUp, c, cx),
        crate::keys::key("pagedown", PageDown, c, cx),
        crate::keys::key("shift-left", SelectLeft, c, cx),
        crate::keys::key("shift-right", SelectRight, c, cx),
        crate::keys::key("shift-up", SelectUp, c, cx),
        crate::keys::key("shift-down", SelectDown, c, cx),
        crate::keys::key("shift-home", SelectHome, c, cx),
        crate::keys::key("shift-end", SelectEnd, c, cx),
        crate::keys::key("ctrl-left", WordLeft, c, cx),
        crate::keys::key("ctrl-right", WordRight, c, cx),
        crate::keys::key("shift-ctrl-left", SelectWordLeft, c, cx),
        crate::keys::key("shift-ctrl-right", SelectWordRight, c, cx),
        crate::keys::key("shift-secondary-home", SelectDocStart, c, cx),
        crate::keys::key("shift-secondary-end", SelectDocEnd, c, cx),
        crate::keys::key("shift-secondary-up", SelectDocStart, c, cx),
        crate::keys::key("shift-secondary-down", SelectDocEnd, c, cx),
        crate::keys::key("ctrl-backspace", DeleteWordLeft, c, cx),
        crate::keys::key("ctrl-delete", DeleteWordRight, c, cx),
        crate::keys::key("secondary-a", SelectAll, c, cx),
        crate::keys::key("backspace", Backspace, c, cx),
        crate::keys::key("delete", Delete, c, cx),
        crate::keys::key("enter", Newline, c, cx),
        crate::keys::key("tab", Indent, c, cx),
        crate::keys::key("shift-tab", Outdent, c, cx),
        crate::keys::key("secondary-c", Copy, c, cx),
        crate::keys::key("secondary-x", Cut, c, cx),
        crate::keys::key("secondary-v", Paste, c, cx),
        crate::keys::key("secondary-z", Undo, c, cx),
        crate::keys::key("secondary-shift-z", Redo, c, cx),
        crate::keys::key("secondary-y", Redo, c, cx),
        crate::keys::key("escape", Close, c, cx),
    ]);
    // On a Mac, ⌥ is by words, ⌘← and ⌘→ go to the line's ends and ⌘⌫ deletes back to its
    // start. Elsewhere Ctrl is by words (above), and Alt does what ⌘ does on a Mac.
    #[cfg(target_os = "macos")]
    cx.bind_keys([
        crate::keys::key("alt-left", WordLeft, c, cx),
        crate::keys::key("alt-right", WordRight, c, cx),
        crate::keys::key("shift-alt-left", SelectWordLeft, c, cx),
        crate::keys::key("shift-alt-right", SelectWordRight, c, cx),
        crate::keys::key("alt-backspace", DeleteWordLeft, c, cx),
        crate::keys::key("alt-delete", DeleteWordRight, c, cx),
        crate::keys::key("cmd-left", Home, c, cx),
        crate::keys::key("cmd-right", End, c, cx),
        crate::keys::key("shift-cmd-left", SelectHome, c, cx),
        crate::keys::key("shift-cmd-right", SelectEnd, c, cx),
        crate::keys::key("cmd-backspace", DeleteLineLeft, c, cx),
    ]);
    if !cfg!(target_os = "macos") {
        cx.bind_keys([
            crate::keys::key("alt-left", Home, c, cx),
            crate::keys::key("alt-right", End, c, cx),
            crate::keys::key("alt-up", DocStart, c, cx),
            crate::keys::key("alt-down", DocEnd, c, cx),
            crate::keys::key("shift-alt-left", SelectHome, c, cx),
            crate::keys::key("shift-alt-right", SelectEnd, c, cx),
            crate::keys::key("shift-alt-up", SelectDocStart, c, cx),
            crate::keys::key("shift-alt-down", SelectDocEnd, c, cx),
            crate::keys::key("alt-backspace", DeleteLineLeft, c, cx),
        ]);
    }
    // Keys that work in the find widget too. The text's own keys (arrows, Undo…) are bound in
    // CONTEXT only, which the find widget isn't in, so its fields keep them.
    for c in [Some(CONTEXT), Some(FIND_CONTEXT)] {
        cx.bind_keys([
            crate::keys::key("secondary-s", Save, c, cx),
            crate::keys::key("alt-secondary-l", Format, c, cx),
            crate::keys::key("alt-secondary-m", Minify, c, cx),
            crate::keys::key("f7", NextChange, c, cx),
            crate::keys::key("shift-f7", PrevChange, c, cx),
            crate::keys::key("secondary-f", Find, c, cx),
            crate::keys::key("alt-secondary-c", FindCase, c, cx),
            crate::keys::key("alt-secondary-w", FindWord, c, cx),
            crate::keys::key("alt-secondary-r", FindRegex, c, cx),
            crate::keys::key("alt-secondary-p", FindKeepCase, c, cx),
        ]);
    }
    // Find and replace, as in VS Code: ⌥⌘F on a Mac, Ctrl+H elsewhere.
    for c in [Some(CONTEXT), Some(FIND_CONTEXT)] {
        #[cfg(target_os = "macos")]
        cx.bind_keys([crate::keys::key("alt-cmd-f", FindReplace, c, cx)]);
        #[cfg(not(target_os = "macos"))]
        cx.bind_keys([crate::keys::key("ctrl-h", FindReplace, c, cx)]);
    }
    cx.bind_keys([
        crate::keys::key("shift-enter", FindPrev, Some(FIND_CONTEXT), cx),
        crate::keys::key("secondary-enter", ReplaceAll, Some(REPLACE_CONTEXT), cx),
    ]);
}

pub enum EditorEvent {
    /// Save was asked for: the owner keeps the text (`saved_text`), then says so with
    /// `mark_saved`.
    Save,
    /// The encoding picked in the status bar (`encodings`): the owner reads the text again in it.
    ReadAs(ferry_core::encoding::Encoding),
    /// Done with: the owner shows something else.
    Closed,
    /// The status bar is to say who changed the caret's line: the owner reads the blame
    /// (`set_blame`).
    WantBlame,
}

/// A place in the text: a line, and a byte in it.
type Pos = (usize, usize);
/// The selection counted last: its ends, the edit count, and (lines, characters).
type Picked = (Pos, Pos, u64, (usize, usize));

pub struct Editor {
    /// The status bar's language or Wrap under the pointer, drawn brighter.
    hot: crate::widgets::Hot,
    focus: FocusHandle,
    /// What the text is called (a file's name): its notes say it, and it names the language.
    name: String,
    /// How lines end in the text as saved (they're LF here); it had more than one kind of ending.
    eol: Eol,
    mixed: bool,
    /// The text as saved starts with a byte order mark: it's kept out of the lines and put back on save.
    bom: bool,
    /// What the file is saved in, for the status bar: its owner encodes the text.
    pub encoding: ferry_core::encoding::Encoding,
    lines: Vec<String>,
    cursor: Pos,
    /// Where the selection started; the cursor is its other end.
    anchor: Option<Pos>,
    /// Text being composed by an input method, as a range in the cursor's line.
    marked: Option<Range<usize>>,
    /// The history's state when last saved (or opened): the text differs when it's not this.
    saved_at: u64,
    history: History,
    /// The column Up and Down keep to while going through shorter lines.
    goal: Option<usize>,
    /// The caret's column as the status bar shows it, for the place and edit count it was for.
    caret_col: Cell<Option<(Pos, u64, usize)>>,
    /// Counts finds started, so a result for older text or words is dropped.
    find_gen: u64,
    /// The text changed and the matches aren't found again yet.
    find_stale: bool,
    /// The bytes of the text, each line with its break: kept up to date by edits.
    size: usize,
    /// The selection counted last: its ends, the edit count, and (lines, characters).
    picked: Cell<Option<Picked>>,
    /// A search in the background is for the matches now wanted.
    searching: bool,
    /// Go to the next (true) or previous match once the search finishes.
    want_hit: Option<bool>,
    /// Each line's coloured runs: byte ranges and their kind.
    colours: Vec<Vec<(Range<usize>, u8)>>,
    /// The parser's state before each line, as last coloured (None where not yet), so an edit
    /// colours only as far as it changes what follows.
    states: Vec<Option<highlight::LineState>>,
    /// The text's tree, for a language tree-sitter colours: told of each edit, so the next
    /// colouring parses again only what changed.
    tree: Option<highlight::Parsed>,
    /// The first and last lines whose colours may be wrong; None when all are right.
    stale: Option<(usize, usize)>,
    /// Counts edits, so colours made for an older text are dropped.
    edits: u64,
    /// What differs from the last commit (`changes.rs`).
    changes: changes::Changes,
    /// The buttons in the gutter that run a piece of the text (`runs.rs`).
    runs: runs::Buttons,
    scroll: UniformListScrollHandle,
    /// A character's width (the font is monospaced), and where the text is on the screen.
    char_w: Rc<Cell<f32>>,
    /// The window's scale, as last drawn: the caret goes on whole device pixels.
    scale: Cell<f32>,
    text_at: Rc<Cell<Point<Pixels>>>,
    /// How many lines are in view, for Page Up and Down.
    rows: Rc<Cell<usize>>,
    /// The first column in view (lines scroll sideways together), how many columns fit, and the
    /// part of a column the wheel has moved that isn't a whole one yet.
    hcol: Cell<usize>,
    cols: Rc<Cell<usize>>,
    hrem: f32,
    /// The rows drawn last: the line, its row (0 unless wrapped), and where its top is on the
    /// screen.
    drawn: Rc<RefCell<Vec<(usize, usize, f32)>>>,
    /// Long lines wrap (Settings' `wrap_code`, as last drawn), and their rows at the width.
    wrap: Cell<bool>,
    /// A scroll asked for before the width was known (a new editor, not drawn yet): to the row
    /// of this place, done again once the lines are wrapped at the width, as the rows then
    /// aren't the lines.
    scroll_wait: Cell<Option<(Pos, ScrollStrategy, bool)>>,
    /// The width the lines were last drawn wrapped at (0 when not wrapped): at another, the line
    /// at the top stays there.
    wrapped_at: Cell<usize>,
    wrapped: RefCell<Option<wrap::Wrapped>>,
    selecting: bool,
    /// What a double or triple click selected (its start and end, and 2 or 3): dragging on from
    /// it goes by words or lines.
    select_unit: Option<(Pos, Pos, usize)>,
    find: Option<(Entity<TextField>, Entity<TextField>, Vec<Subscription>)>,
    /// The find widget shows its replace row.
    replace_open: bool,
    /// Where what's found is: from, to (at most `FIND_MAX`).
    hits: Vec<(Pos, Pos)>,
    find_opts: FindOpts,
    /// Which piece of the text to run is being chosen (`choose.rs`).
    choosing: Option<choose::Choosing>,
    /// The parts marked for it, as last drawn.
    chosen: Vec<(Pos, Pos)>,
    /// Replace keeps each match's case (Foo becomes Bar, FOO becomes BAR).
    keep_case: bool,
    /// What's wrong with the regular expression typed.
    find_err: Option<String>,
    note: Option<(String, bool)>,
    /// Hands the note to the window's notifications as it's drawn (`told.rs`).
    teller: crate::told::Teller,
    /// Drawn in the status bar after what happened last: what to do about it.
    pub actions: Option<Actions>,
    /// The status bar is drawn by the editor's owner, with `status_line`, in a bar of its own.
    pub bar_outside: bool,
    /// A text box in a form: no status bar.
    bare: bool,
    /// Text to read, select and copy, not change: a log.
    read_only: bool,
    /// Coloured as this language (its extension in `highlight::LANGUAGES`), not as its name says.
    lang: Option<&'static str>,
    /// The database an SQL text is for, by its driver's name: Format and Minify go by it.
    pub driver: Option<String>,
    /// The computer's folder the text's file is in: Format follows the formatter settings there.
    pub folder: Option<std::path::PathBuf>,
    /// Format or Minify is at work.
    laying_out: bool,
    /// The status bar's list of languages, open where it was clicked.
    lang_menu: Option<gpui::Point<gpui::Pixels>>,
    /// Another encoding can be picked in the status bar (`EditorEvent::ReadAs`).
    pub encodings: bool,
    /// The list of them, open where it was clicked.
    encoding_menu: Option<gpui::Point<gpui::Pixels>>,
}

/// Something the editor's owner puts in its status bar.
pub type Actions = Rc<dyn Fn(&mut App) -> gpui::AnyElement>;

impl EventEmitter<EditorEvent> for Editor {}

impl Focusable for Editor {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Editor {
    /// `text`, called `name`, in a view of its own with a status bar.
    pub fn new(name: String, text: String, cx: &mut Context<Self>) -> Self {
        Self::make(name, None, text, cx)
    }

    fn make(
        name: String,
        lang: Option<&'static str>,
        text: String,
        cx: &mut Context<Self>,
    ) -> Self {
        let (text, bom) = without_bom(text);
        let (text, eol, mixed) = to_lf(text);
        let lines: Vec<String> = text.split('\n').map(|l| l.to_string()).collect();
        let size = bytes_of(&lines);
        let mut this = Editor {
            hot: Default::default(),
            focus: cx.focus_handle(),
            name,
            eol,
            mixed,
            bom,
            encoding: Default::default(),
            lines,
            cursor: (0, 0),
            anchor: None,
            marked: None,
            saved_at: 0,
            history: History::default(),
            goal: None,
            caret_col: Cell::new(None),
            find_gen: 0,
            find_stale: false,
            size,
            picked: Cell::new(None),
            searching: false,
            want_hit: None,
            states: vec![],
            tree: None,
            stale: Some((0, usize::MAX)),
            colours: vec![],
            edits: 0,
            changes: Default::default(),
            runs: Default::default(),
            scroll: UniformListScrollHandle::new(),
            char_w: Rc::new(Cell::new(8.0)),
            scale: Cell::new(1.0),
            text_at: Rc::new(Cell::new(Point::default())),
            rows: Rc::new(Cell::new(30)),
            hcol: Cell::new(0),
            cols: Rc::new(Cell::new(0)),
            hrem: 0.0,
            drawn: Rc::new(RefCell::new(vec![])),
            wrap: Cell::new(false),
            scroll_wait: Cell::new(None),
            wrapped_at: Cell::new(0),
            wrapped: RefCell::new(None),
            selecting: false,
            select_unit: None,
            find: None,
            replace_open: false,
            hits: vec![],
            find_opts: FindOpts::default(),
            choosing: None,
            chosen: vec![],
            keep_case: false,
            find_err: None,
            note: None,
            teller: Default::default(),
            actions: None,
            bar_outside: false,
            bare: false,
            read_only: false,
            lang,
            driver: None,
            folder: None,
            laying_out: false,
            lang_menu: None,
            encodings: false,
            encoding_menu: None,
        };
        this.recolour(cx);
        this
    }

    pub fn focus(&self, window: &mut Window, cx: &mut gpui::App) {
        window.focus(&self.focus, cx);
    }

    fn text(&self) -> String {
        self.lines.join("\n")
    }

    /// A text box in a form, coloured as `lang` (its extension in `highlight::LANGUAGES`), if
    /// it's code: no status bar.
    pub fn text_box(text: String, lang: Option<&'static str>, cx: &mut Context<Self>) -> Self {
        let mut e = Self::make(String::new(), lang, text, cx);
        e.bare = true;
        e
    }

    /// A box of text to read, select and copy (⌘C), which nothing typed changes: a log, its
    /// lines added with `append_lines`.
    pub fn log_box(cx: &mut Context<Self>) -> Self {
        let mut e = Self::text_box(String::new(), None, cx);
        e.read_only = true;
        e
    }

    /// A box of `text` to read, select and copy, coloured as `lang`: an answer's body.
    pub fn read_box(text: String, lang: Option<&'static str>, cx: &mut Context<Self>) -> Self {
        let mut e = Self::text_box(text, lang, cx);
        e.read_only = true;
        e
    }

    /// Adds `more` lines at the end (each may hold line breaks). The cursor follows them while
    /// it's on the last line with nothing selected, so the newest stay in view; else it's left
    /// where it is, with what's selected.
    pub fn append_lines(&mut self, more: &[String], cx: &mut Context<Self>) {
        if more.is_empty() {
            return;
        }
        let follow = self.anchor.is_none() && self.cursor.0 + 1 >= self.lines.len();
        if self.lines.len() == 1 && self.lines[0].is_empty() {
            self.lines.clear();
        }
        for l in more {
            self.lines
                .extend(l.split('\n').map(|s| s.trim_end_matches('\r').to_string()));
        }
        self.size = history::bytes_of(&self.lines);
        self.colours.clear();
        self.states.clear();
        self.tree = None;
        self.stale = Some((0, usize::MAX));
        if follow {
            self.cursor = (self.lines.len() - 1, 0);
            self.reveal();
        }
        self.recolour(cx);
        cx.notify();
    }

    /// Puts `lines` in place of all the text, as `append_lines` adds them.
    pub fn set_lines(&mut self, lines: &[String], cx: &mut Context<Self>) {
        self.lines = vec![String::new()];
        self.cursor = (0, 0);
        self.anchor = None;
        self.append_lines(lines, cx);
    }

    /// All of the text, lines joined with LF.
    pub fn all_text(&self) -> String {
        self.text()
    }

    /// The selection as byte offsets in `all_text`; with nothing selected, the cursor's (empty).
    pub fn selected_range(&self) -> std::ops::Range<usize> {
        let at = |(l, b): Pos| self.lines[..l].iter().map(|s| s.len() + 1).sum::<usize>() + b;
        match self.selection() {
            Some((a, b)) => at(a)..at(b),
            None => at(self.cursor)..at(self.cursor),
        }
    }

    /// What Run runs of an SQL script with a single statement: the selection, else all of the
    /// text.
    pub fn run_text(&self) -> String {
        self.selected_text().unwrap_or_else(|| self.text())
    }

    fn selection(&self) -> Option<(Pos, Pos)> {
        let a = self.anchor?;
        if a == self.cursor {
            return None;
        }
        Some(if a < self.cursor {
            (a, self.cursor)
        } else {
            (self.cursor, a)
        })
    }

    fn selected_text(&self) -> Option<String> {
        self.selection().map(|(a, b)| self.between(a, b))
    }

    /// The text from one place to a later one.
    fn between(&self, (l0, b0): Pos, (l1, b1): Pos) -> String {
        if l0 == l1 {
            return self.lines[l0][b0..b1].to_string();
        }
        let mut s = self.lines[l0][b0..].to_string();
        for l in &self.lines[l0 + 1..l1] {
            s.push('\n');
            s.push_str(l);
        }
        s.push('\n');
        s.push_str(&self.lines[l1][..b1]);
        s
    }

    /// (lines, characters) selected, counted from the lines (the text isn't copied), and kept
    /// until the selection or the text changes.
    fn picked_counts(&self) -> (usize, usize) {
        let Some((a, b)) = self.selection() else {
            return (0, 0);
        };
        if let Some((pa, pb, e, n)) = self.picked.get()
            && (pa, pb, e) == (a, b, self.edits)
        {
            return n;
        }
        let n = selection_counts(&self.lines, a, b);
        self.picked.set(Some((a, b, self.edits, n)));
        n
    }

    /// Scrolls the caret's line into view, if it isn't: just far enough when it's next to the
    /// lines shown, else to the middle.
    fn reveal(&self) {
        let l = self.row_index(self.cursor);
        let (lo, hi) = {
            let d = self.drawn.borrow();
            let rows: Vec<usize> = d
                .iter()
                .map(|(i, k, _)| self.row_index_of_row(*i, *k))
                .collect();
            (rows.iter().min().copied(), rows.iter().max().copied())
        };
        let near = self.rows.get().max(1);
        let how = match (lo, hi) {
            (Some(lo), Some(hi)) if l + near >= lo && l <= hi + near => {
                if l <= lo {
                    ScrollStrategy::Top
                } else {
                    ScrollStrategy::Bottom
                }
            }
            _ => ScrollStrategy::Center,
        };
        // Not strict: a line already wholly in view doesn't move.
        self.scroll_to(self.cursor, how, false);
        self.reveal_x();
    }

    /// Scrolls to the row of `p`; before the editor knows its width, again once it does.
    fn scroll_to(&self, p: Pos, how: ScrollStrategy, strict: bool) {
        let r = self.row_index(p);
        if self.cols.get() == 0 {
            self.scroll_wait.set(Some((p, how, strict)));
        } else if !self.bare {
            self.scroll_row(r, how, strict);
            return;
        }
        let r = r + self.room().0;
        if strict {
            self.scroll.scroll_to_item_strict(r, how);
        } else {
            self.scroll.scroll_to_item(r, how);
        }
    }

    /// Scrolls to row `r`, with the room around the text: the list's own way to a row counts its
    /// padding wrong. Unless `strict`, a row wholly in view doesn't move.
    fn scroll_row(&self, r: usize, how: ScrollStrategy, strict: bool) {
        let mut s = self.scroll.0.borrow_mut();
        s.deferred_scroll_to_item = None;
        let at = s.base_handle.offset();
        let h = f32::from(s.base_handle.bounds().size.height);
        // Where the row is in the text, and in the view.
        let room = self.room_top();
        let top = room + r as f32 * line_h();
        let y = top + f32::from(at.y);
        // A match gone to isn't left under the find widget.
        let from = if how == ScrollStrategy::Center {
            room
        } else {
            0.
        };
        if !strict && y >= from && y + line_h() <= h {
            return;
        }
        let to = match how {
            ScrollStrategy::Center => (h - line_h()) / 2.,
            ScrollStrategy::Top if strict => 0.,
            ScrollStrategy::Bottom if strict => h - line_h(),
            _ if y < 0. => 0.,
            _ => h - line_h(),
        };
        // The first row is shown with the room above it. Too far down, the list stops at its end.
        let to = if r == 0 { 0. } else { (to - top).min(0.) };
        s.base_handle.set_offset(gpui::point(at.x, px(to)));
    }

    /// The room above the first line.
    fn room_top(&self) -> f32 {
        if self.find.is_some() && !self.bare {
            ROOM_TOP
        } else {
            0.
        }
    }

    /// The find widget was opened or closed, and the room above the text came or went: the
    /// lines stay where they are, except that at the top they move down from under the widget,
    /// and back up.
    fn keep_place(&self, room_before: f32) {
        let s = self.scroll.0.borrow();
        let at = s.base_handle.offset();
        let y = f32::from(at.y);
        if y < 0. {
            let y = (y + room_before - self.room_top()).min(0.);
            s.base_handle.set_offset(gpui::point(at.x, px(y)));
        }
    }

    /// The empty rows before the first line and after the last, for the room around the text.
    fn room(&self) -> (usize, usize) {
        if self.bare {
            return (0, 0);
        }
        // In a low editor, less of it below, so that a line or two stay in view.
        let below = (ROOM_END / line_h()).ceil() as usize;
        let fits = self.rows.get().saturating_sub(2).max(1);
        (
            (self.room_top() / line_h()).ceil() as usize,
            below.min(fits),
        )
    }

    /// Scrolls the caret's line to the middle when it isn't in view (a match gone to).
    fn reveal_center(&self) {
        self.scroll_to(self.cursor, ScrollStrategy::Center, false);
        self.reveal_x();
    }

    /// The line at the top of the view (the caret's, before the editor has been drawn).
    pub fn top_line(&self) -> usize {
        // A row or two above the view are drawn too.
        let view = f32::from(self.text_at.get().y);
        self.drawn
            .borrow()
            .iter()
            .filter(|d| d.2 + line_h() > view)
            .min_by(|a, b| a.2.total_cmp(&b.2))
            .map_or(self.cursor.0, |d| d.0)
    }

    /// Puts the caret at the start of line `l` and scrolls that line to the top of the view.
    pub fn show_line(&mut self, l: usize, cx: &mut Context<Self>) {
        let l = l.min(self.lines.len().saturating_sub(1));
        self.move_to((l, 0), false, cx);
        self.scroll_to((l, 0), ScrollStrategy::Top, true);
    }

    /// Scrolls sideways, if need be, so the caret is in view with a little room past it.
    fn reveal_x(&self) {
        let cols = self.cols.get();
        // Wrapped, every column is in view.
        if cols == 0 || self.wrapping() {
            return;
        }
        let (l, b) = self.cursor;
        let Some(line) = self.lines.get(l) else {
            return;
        };
        let c = column(line, b);
        let (h, room) = (self.hcol.get(), (cols / 4).min(8));
        if c < h {
            self.hcol.set(c.saturating_sub(room));
        } else if c + 1 > h + cols {
            self.hcol.set(c + 1 + room - cols);
        }
    }

    /// The furthest the lines go sideways, in columns: the widest line in view (as last drawn)
    /// and a little past its end, at the right edge. 0 when wrapped.
    fn last_hcol(&self) -> usize {
        if self.wrapping() {
            return 0;
        }
        let widest = self
            .drawn
            .borrow()
            .iter()
            .filter_map(|(l, _, _)| self.lines.get(*l))
            .map(|s| column(s, s.len()))
            .max()
            .unwrap_or(0);
        (widest + 2).saturating_sub(self.cols.get())
    }

    /// Lines move sideways with the wheel or trackpad, as far as the widest line in view goes.
    /// A text box in a page (`bare`) keeps the wheel: at its end, or with little in it, the page
    /// around it would scroll instead while the pointer is over the box.
    fn wheel(&mut self, ev: &gpui::ScrollEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.bare {
            cx.stop_propagation();
        }
        let dx: f32 = ev.delta.pixel_delta(window.line_height()).x.into();
        if dx == 0.0 || self.wrapping() {
            return;
        }
        self.hrem -= dx / self.char_w.get();
        let step = self.hrem.trunc();
        if step == 0.0 {
            return;
        }
        self.hrem -= step;
        let h = self.hcol.get();
        let new = if step < 0.0 {
            h.saturating_sub(-step as usize)
        } else {
            (h + step as usize).min(self.last_hcol().max(h))
        };
        if new != h {
            self.hcol.set(new);
            cx.notify();
        }
    }
}

impl Render for Editor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let id = cx.entity_id();
        self.teller.hand_on(id, &mut self.note, &self.name, cx);
        let t = theme(cx);
        // The font is monospaced: one character's width places the caret and the selection.
        let font_size = px(crate::theme::size::code_text());
        let style = window.text_style();
        let mut font = style.font();
        let family = crate::theme::code_font(cx);
        font.family = family.clone();
        let m = window.text_system().shape_line(
            "M".into(),
            font_size,
            &[gpui::TextRun {
                len: 1,
                font,
                color: style.color,
                background_color: None,
                underline: None,
                strikethrough: None,
            }],
            None,
        );
        self.char_w.set(m.width.into());
        self.scale.set(window.scale_factor());
        let wrap = crate::settings::prefs_ref(cx).wrap_code;
        if wrap != self.wrap.get() {
            // From the left edge, wrapped or not, with the caret's row in view.
            self.wrap.set(wrap);
            self.hcol.set(0);
            self.goal = None;
            // A scroll waiting for the width (a new editor's first frame) is kept: it's where
            // the editor was asked to open.
            let waiting = self.scroll_wait.take();
            if waiting.is_none() {
                self.reveal();
            }
            self.scroll_wait.set(waiting);
        }
        if self.cols.get() > 0 {
            if let Some((p, how, strict)) = self.scroll_wait.take() {
                self.scroll_to(text::clamp_pos(&self.lines, p), how, strict);
            } else if self.wrapping() && ![0, self.cols.get()].contains(&self.wrapped_at.get()) {
                // Wrapped again (the width or the font settled, the window resized): the rows
                // above moved, so the view would show another line.
                let top = self.top_line();
                self.scroll_to((top, 0), ScrollStrategy::Top, true);
            }
        }
        self.wrapped_at
            .set(if self.wrapping() { self.cols.get() } else { 0 });
        // Wrapped, with a scroll waiting for the width: no lines this frame, which would be at the
        // wrong place; they come next frame, the width known, already scrolled.
        let waiting = self.scroll_wait.take();
        let hold = self.cols.get() == 0 && self.wrap.get() && waiting.is_some();
        self.scroll_wait.set(waiting);
        let (above, below) = self.room();
        let top_room = self.room_top();
        let lines = if hold { 0 } else { self.row_count() };
        let n = if hold { 0 } else { above + lines + below };
        // The sideways bar, from the lines last drawn; the caret taken past them (`reveal_x`)
        // makes the room as far as it.
        let w = self.char_w.get();
        let side = self.last_hcol().max(self.hcol.get());
        let across = (
            px(self.hcol.get() as f32 * w),
            px(side as f32 * w),
            cx.entity().downgrade(),
        );
        // Filled again as the lines in view are drawn.
        self.drawn.borrow_mut().clear();
        let (text_at, rows, cols, char_w) = (
            self.text_at.clone(),
            self.rows.clone(),
            self.cols.clone(),
            self.char_w.clone(),
        );
        let gutter = self.gutter();
        let find_bar = self.find_widget(window, cx);
        self.chosen = self.chosen_marks();
        let choosing_bar = self.choosing_bar(cx);
        let body = div()
            .id("editor-body")
            .key_context(CONTEXT)
            .track_focus(&self.focus)
            .flex_1()
            .min_h_0()
            .relative()
            .font_family(family)
            .text_size(font_size)
            .bg(t.bg)
            .cursor_text()
            .on_mouse_down(MouseButton::Left, cx.listener(Self::mouse_down))
            .on_mouse_move(cx.listener(Self::mouse_move))
            .on_scroll(cx.listener(Self::wheel))
            .child(
                canvas(
                    move |b, window, _| {
                        text_at.set(gpui::point(b.origin.x + px(gutter), b.origin.y));
                        let h: f32 = b.size.height.into();
                        rows.set((h / line_h()) as usize);
                        let w: f32 = b.size.width.into();
                        // A column short, for the caret at a wrapped row's end.
                        let fit = ((w - gutter) / char_w.get() - 1.0).max(1.0) as usize;
                        // A new width wraps the lines again, next frame: `refresh` while drawing
                        // does nothing.
                        if cols.replace(fit) != fit {
                            window.request_animation_frame();
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .child({
                let me = cx.entity();
                let focus = self.focus.clone();
                canvas(
                    |_, _, _| {},
                    move |b, _, window, cx| {
                        window.handle_input(&focus, gpui::ElementInputHandler::new(b, me), cx);
                    },
                )
                .absolute()
                .size_full()
            })
            .child(
                crate::scrollbar::uniform(
                    gpui::uniform_list(
                        "editor-lines",
                        n,
                        cx.processor(move |this, range: Range<usize>, _, cx| {
                            range
                                .map(|r| {
                                    if (above..above + lines).contains(&r) {
                                        this.row_at(r - above, cx)
                                    } else {
                                        div().h(px(line_h())).into_any_element()
                                    }
                                })
                                .collect::<Vec<_>>()
                        }),
                    )
                    .track_scroll(&self.scroll)
                    .size_full()
                    .when(!self.bare, |l| {
                        // The list's padding takes back what the room's whole rows are too much
                        // by (under 0, it draws the rows that reach into it too).
                        let over = above as f32 * line_h() - top_room;
                        let under = (below as f32 * line_h() - ROOM_END).max(0.);
                        l.pt(px(-over)).pb(px(-under))
                    })
                    // A sideways swipe moves the lines sideways (`wheel`), not up and down.
                    .map(|mut l| {
                        l.style().restrict_scroll_to_axis = Some(true);
                        l
                    }),
                    Some(&self.scroll),
                )
                .across(across.0, across.1, move |x, cx| {
                    let _ = across.2.update(cx, |e, cx| {
                        let col = (f32::from(x) / e.char_w.get()).round() as usize;
                        if col != e.hcol.get() {
                            e.hcol.set(col);
                            cx.notify();
                        }
                    });
                }),
            );
        let body = Self::choosing_keys(body, cx)
            .on_action(cx.listener(Self::left))
            .on_action(cx.listener(Self::right))
            .on_action(cx.listener(Self::up))
            .on_action(cx.listener(Self::down))
            .on_action(cx.listener(Self::home))
            .on_action(cx.listener(Self::end))
            .on_action(cx.listener(Self::doc_start))
            .on_action(cx.listener(Self::doc_end))
            .on_action(cx.listener(Self::page_up))
            .on_action(cx.listener(Self::page_down))
            .on_action(cx.listener(Self::select_left))
            .on_action(cx.listener(Self::select_right))
            .on_action(cx.listener(Self::select_up))
            .on_action(cx.listener(Self::select_down))
            .on_action(cx.listener(Self::select_home))
            .on_action(cx.listener(Self::select_end))
            .on_action(cx.listener(Self::word_left))
            .on_action(cx.listener(Self::word_right))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::select_word_left))
            .on_action(cx.listener(Self::select_word_right))
            .on_action(cx.listener(Self::select_doc_start))
            .on_action(cx.listener(Self::select_doc_end))
            .on_action(cx.listener(|this, _: &NextChange, _, cx| this.go_to_change(false, cx)))
            .on_action(cx.listener(|this, _: &PrevChange, _, cx| this.go_to_change(true, cx)));
        // What changes the text, left out of a log.
        let body = if self.read_only {
            body
        } else {
            body.on_action(cx.listener(Self::backspace))
                .on_action(cx.listener(Self::delete))
                .on_action(cx.listener(Self::newline))
                .on_action(cx.listener(Self::indent))
                .on_action(cx.listener(Self::outdent))
                .on_action(cx.listener(Self::cut))
                .on_action(cx.listener(Self::paste))
                .on_action(cx.listener(Self::undo))
                .on_action(cx.listener(Self::redo))
                .on_action(cx.listener(Self::delete_word_left))
                .on_action(cx.listener(Self::delete_word_right))
                .on_action(cx.listener(Self::delete_line_left))
        };
        // The editing actions are on the text alone (above); these work from the find widget too.
        div()
            .when(!self.read_only, |d| {
                d.on_action(cx.listener(|_, _: &Save, _, cx| cx.emit(EditorEvent::Save)))
                    .on_action(cx.listener(Self::open_replace))
                    .on_action(cx.listener(|this, _: &Format, _, cx| this.format(cx)))
                    .on_action(cx.listener(|this, _: &Minify, _, cx| this.minify(cx)))
                    .on_action(cx.listener(|this, _: &ReplaceAll, _, cx| this.replace_all(cx)))
            })
            .on_action(cx.listener(Self::open_find))
            .on_action(cx.listener(|this, _: &FindPrev, _, cx| this.prev_hit(cx)))
            .on_action(cx.listener(|this, _: &FindCase, _, cx| {
                this.set_find_opt(|o, _| o.case = !o.case, cx)
            }))
            .on_action(cx.listener(|this, _: &FindWord, _, cx| {
                this.set_find_opt(|o, _| o.word = !o.word, cx)
            }))
            .on_action(cx.listener(|this, _: &FindRegex, _, cx| {
                this.set_find_opt(|o, _| o.regex = !o.regex, cx)
            }))
            .on_action(
                cx.listener(|this, _: &FindKeepCase, _, cx| this.set_find_opt(|_, k| *k = !*k, cx)),
            )
            .on_action(cx.listener(Self::close))
            .size_full()
            .flex()
            .flex_col()
            // The find widget floats over the text's top right corner, as in VS Code.
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .child(body)
                    .children(find_bar)
                    .children(choosing_bar),
            )
            .children((!self.bare && !self.bar_outside).then(|| self.status_bar(cx)))
    }
}

#[cfg(test)]
mod tests {
    use super::text::{selected, shift_colours};
    use super::*;

    #[test]
    fn line_endings_selections_and_languages() {
        assert_eq!(to_lf("a\nb".into()), ("a\nb".into(), Eol::Lf, false));
        assert_eq!(
            to_lf("a\r\nb\r\n".into()),
            ("a\nb\n".into(), Eol::Crlf, false)
        );
        assert_eq!(
            to_lf("a\r\nb\nc\r\n".into()),
            ("a\nb\nc\n".into(), Eol::Crlf, true)
        );
        // Old Mac files end lines in CR alone; they're kept that way.
        assert_eq!(to_lf("a\rb\rc".into()), ("a\nb\nc".into(), Eol::Cr, false));
        assert_eq!(to_lf("a\rb\nc".into()), ("a\nb\nc".into(), Eol::Lf, true));
        assert_eq!(Eol::Cr.as_str(), "\r");
        assert_eq!(Eol::Cr.label(), "CR");
        assert_eq!(selected(""), (0, 0));
        assert_eq!(selected("ab\ncd\n"), (2, 6));
        assert_eq!(selected("é"), (1, 1));
        assert_eq!(language("main.RS"), Some("Rust"));
        assert_eq!(language("Dockerfile.dev"), Some("Dockerfile"));
        assert_eq!(language("notes.txt"), None);
    }

    fn v(s: &[&str]) -> Vec<String> {
        s.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn places_are_clamped_to_the_text() {
        let lines = v(&["aé", "b"]);
        assert_eq!(text::clamp_pos(&lines, (0, 2)), (0, 1));
        assert_eq!(text::clamp_pos(&lines, (0, 99)), (0, 3));
        assert_eq!(text::clamp_pos(&lines, (9, 9)), (1, 1));
        assert_eq!(text::clamp_pos(&[], (1, 1)), (0, 0));
        // A column in the middle of a character doesn't panic.
        assert_eq!(column("aé", 2), 1);
    }

    #[test]
    fn indent_and_outdent_each_line() {
        let mut lines = v(&["a", "", "\tb", "      c", "d"]);
        let d = text::shift_lines(&mut lines, 0, 3, false);
        assert_eq!(d, [4, 0, 4, 4]);
        assert_eq!(lines, v(&["    a", "", "    \tb", "          c", "d"]));
        let d = text::shift_lines(&mut lines, 0, 3, true);
        assert_eq!(d, [-4, 0, -4, -4]);
        assert_eq!(lines, v(&["a", "", "\tb", "      c", "d"]));
        let d = text::shift_lines(&mut lines, 1, 4, true);
        assert_eq!(d, [0, -1, -4, 0]);
        assert_eq!(text::shift_pos((3, 2), 1, &d), (3, 0));
        assert_eq!(text::shift_pos((2, 5), 1, &d), (2, 4));
        assert_eq!(text::shift_pos((0, 3), 1, &d), (0, 3));
        assert_eq!(text::shift_pos((9, 3), 1, &d), (9, 3));
    }

    #[test]
    fn utf16_slices_cover_only_what_is_asked() {
        let lines = v(&["a😀", "bc", ""]);
        // a, two units for the emoji, a break, b, c, a break
        assert_eq!(text::slice_utf16(&lines, 0..3), ("a😀".into(), 0..3));
        assert_eq!(text::slice_utf16(&lines, 3..6), ("\nbc".into(), 3..6));
        assert_eq!(text::slice_utf16(&lines, 4..99), ("bc\n".into(), 4..7));
        assert_eq!(text::slice_utf16(&lines, 50..60), (String::new(), 7..7));
    }

    #[test]
    fn colours_move_with_their_lines() {
        let mut c: Vec<Vec<u8>> = vec![vec![0], vec![1], vec![2], vec![3]];
        // Line 1 split in two: the new line is plain, the ones below move down.
        shift_colours(&mut c, 1, 1, 2);
        assert_eq!(c, vec![vec![0], vec![1], vec![], vec![2], vec![3]]);
        // Lines 1 and 2 joined into one.
        shift_colours(&mut c, 1, 2, 1);
        assert_eq!(c, vec![vec![0], vec![1], vec![2], vec![3]]);
        // Three lines taken out from line 1.
        shift_colours(&mut c, 1, 3, 0);
        assert_eq!(c, vec![vec![0]]);
        // Past what's coloured: nothing to move.
        shift_colours(&mut c, 5, 1, 3);
        assert_eq!(c.len(), 1);
    }

    #[test]
    fn only_the_columns_in_view_are_drawn() {
        assert_eq!(visible("abc", 0, 80), (0..3, 0));
        // From column 2, 3 wide: columns 2 to 5 (one past the edge, so a cut character shows).
        assert_eq!(visible("abcdefgh", 2, 3), (2..6, 2));
        // Characters of two bytes are cut at their edges.
        let long = "é".repeat(100_000);
        let (r, c) = visible(&long, 50_000, 100);
        assert_eq!((r.start, r.end, c), (100_000, 100_202, 50_000));
        // A tab across the left edge is left out; the text after it starts at its stop.
        assert_eq!(visible("a\tb", 2, 10), (2..3, 4));
        // Scrolled past a short line's end, nothing of it is drawn.
        assert_eq!(visible("ab", 5, 10), (2..2, 2));
    }

    #[test]
    fn pieces_hold_whole_lines() {
        let lines = v(&["aaaa", "bbbb", "cccc", "dd"]);
        assert_eq!(text::piece_end(&lines, 0, 8), 2);
        assert_eq!(text::piece_end(&lines, 2, 8), 4);
        assert_eq!(text::piece_end(&lines, 0, 1000), 4);
        assert_eq!(text::piece_end(&lines, 1, 1), 2, "a line at least");
        assert_eq!(text::piece_end(&lines, 4, 8), 4);
    }

    #[test]
    fn selections_are_counted_as_their_text_is() {
        let lines = v(&["héllo", "", "wörld", "end"]);
        let text = lines.join("\n");
        let at = |(l, b): Pos| lines[..l].iter().map(|s| s.len() + 1).sum::<usize>() + b;
        for a in [(0, 0), (0, 3), (1, 0), (2, 3)] {
            for b in [(0, 3), (1, 0), (2, 0), (2, 6), (3, 3)] {
                if a < b {
                    assert_eq!(
                        selection_counts(&lines, a, b),
                        selected(&text[at(a)..at(b)]),
                        "{a:?} {b:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn matches_get_their_places() {
        let text = "ab\ncab\n";
        assert_eq!(
            Editor::places(text, vec![(0, 2), (4, 6), (7, 7)]),
            vec![((0, 0), (0, 2)), ((1, 1), (1, 3)), ((2, 0), (2, 0))]
        );
    }

    #[test]
    fn tabs_are_shown_as_spaces_to_the_next_stop() {
        let (s, map) = shown("\tab\tc", 0);
        assert_eq!(shown("\tc", 6).0, "  c");
        assert_eq!(s, "    ab  c");
        assert_eq!(map[1], 4);
        assert_eq!(map[4], 8);
        assert_eq!(column("\tab", 2), 5);
        assert_eq!(byte_at_column("\tab", 5), 2);
        assert_eq!(byte_at_column("abc", 9), 3);
    }

    #[test]
    fn a_double_click_takes_a_run_of_one_kind() {
        let l = "let foo_1 =  bar;";
        assert_eq!(&l[text::word_range(l, 5)], "foo_1");
        assert_eq!(&l[text::word_range(l, 4)], "foo_1");
        assert_eq!(&l[text::word_range(l, 11)], "  ");
        assert_eq!(&l[text::word_range(l, l.len())], ";");
        assert_eq!(text::word_range("", 0), 0..0);
        assert_eq!(&"héllo wörld"[text::word_range("héllo wörld", 8)], "wörld");
    }

    #[test]
    fn colours_on_a_line_move_with_its_edit() {
        let mut runs = vec![(0..3, 'a'), (4..7, 'b'), (8..10, 'c')];
        // Two bytes typed at 5, in the middle of b.
        text::shift_runs(&mut runs, 5, 2);
        assert_eq!(runs, vec![(0..3, 'a'), (4..9, 'b'), (10..12, 'c')]);
        // Typed where a run ends: it doesn't grow.
        text::shift_runs(&mut runs, 3, 1);
        assert_eq!(runs, vec![(0..3, 'a'), (5..10, 'b'), (11..13, 'c')]);
        // Bytes 5 to 11 deleted: b goes, c starts where the deletion did.
        text::shift_runs(&mut runs, 5, -6);
        assert_eq!(runs, vec![(0..3, 'a'), (5..7, 'c')]);
    }

    /// A mark takes no column of its own and 中 or an emoji two; the caret never goes inside one.
    #[test]
    fn columns_are_those_of_the_characters_seen() {
        // Ầ as a, circumflex and grave: five bytes, one column.
        let l = "Ca\u{302}\u{300}m.mov";
        assert_eq!(column(l, l.len()), 7);
        assert_eq!((column(l, 1), column(l, 6), column(l, 7)), (1, 2, 3));
        assert_eq!(column(l, 4), 1, "inside it, where it starts");
        assert_eq!(byte_at_column(l, 2), 6);
        assert_eq!(visible(l, 0, 3), (0..8, 0));
        assert_eq!(visible(l, 2, 80), (6..l.len(), 2));
        assert_eq!(column("中文x", 6), 4);
        assert_eq!(byte_at_column("中文x", 4), 6);
        assert_eq!(column("👍🏽x", "👍🏽".len()), 2);
        // A tab goes to its stop from there, and each byte keeps its place.
        let (s, map) = shown("中\te\u{301}", 0);
        assert_eq!(s, "中  e\u{301}");
        assert_eq!(map, [0, 1, 2, 3, 5, 6, 7, 8]);
    }

    /// What follows a character of another font is drawn from its own column.
    #[test]
    fn a_line_is_drawn_in_pieces_at_their_columns() {
        let all = |l: &str| text::pieces(l, 0..l.len(), 0);
        assert_eq!(all("plain"), [(0, 0)]);
        assert_eq!(all(""), [(0, 0)]);
        assert_eq!(all("aéb"), [(0, 0), (3, 2)]);
        assert_eq!(all("a中文b"), [(0, 0), (1, 1), (4, 3), (7, 5)]);
        assert_eq!(text::pieces("ab中c", 1..6, 1), [(1, 1), (2, 2), (5, 4)]);
    }

    #[test]
    fn columns_count_on_from_a_known_place() {
        let l = "ab\tcd\té";
        for b in [0, 2, 3, 5, 6, l.len()] {
            for from in [0, 2, 3] {
                if from <= b {
                    assert_eq!(
                        text::column_from(l, from, column(l, from), b),
                        column(l, b),
                        "{from} {b}"
                    );
                }
            }
        }
    }

    /// The text scrolls into the room above and below it, with every line in view drawn, and the
    /// caret's line is shown without moving one that's already in view.
    #[gpui::test]
    fn the_text_scrolls_past_its_start_and_end(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            cx.set_global(crate::theme::Theme::new(
                gpui::WindowAppearance::Light,
                Default::default(),
            ));
            cx.set_global(crate::settings::Prefs {
                wrap_code: false,
                ..Default::default()
            });
        });
        let text = vec!["line"; 100].join("\n");
        let (ed, cx) = cx.add_window_view(|_, cx| Editor::new("a.txt".into(), text, cx));
        cx.simulate_resize(gpui::size(px(800.), px(611.)));
        let draw = |cx: &mut gpui::VisualTestContext| {
            for _ in 0..3 {
                cx.run_until_parked();
                cx.update(|window, cx| {
                    window.refresh();
                    window.draw(cx).clear(cx)
                });
            }
        };
        // Each line drawn and its top, from the top of the view; and the view's height.
        let shown = |cx: &mut gpui::VisualTestContext| {
            ed.read_with(cx, |e, _| {
                let b = e.scroll.0.borrow().base_handle.bounds();
                let mut v: Vec<(usize, f32)> = e
                    .drawn
                    .borrow()
                    .iter()
                    .map(|d| (d.0, d.2 - f32::from(b.top())))
                    .collect();
                v.retain(|d| d.1 + line_h() > 0. && d.1 < f32::from(b.size.height));
                v.sort_by_key(|d| d.0);
                v.dedup_by_key(|d| d.0);
                (v, f32::from(b.size.height))
            })
        };
        let scroll = |y: f32, cx: &mut gpui::VisualTestContext| {
            ed.update(cx, |e, cx| {
                let h = e.scroll.0.borrow().base_handle.clone();
                h.set_offset(gpui::point(px(0.), px(-y)));
                cx.notify();
            });
            draw(cx);
        };
        draw(cx);
        let (v, h) = shown(cx);
        assert_eq!(v[0], (0, 0.));
        assert!(h > 400.);
        // Anywhere in the text, with the find widget and its room above it and without, no line
        // that shows is left out.
        let find = |on: bool, cx: &mut gpui::VisualTestContext| {
            ed.update_in(cx, |e, window, cx| {
                if on {
                    e.open_find(&Find, window, cx)
                } else {
                    e.close(&Close, window, cx)
                }
            });
            draw(cx);
        };
        for (on, room) in [(true, ROOM_TOP), (false, 0.)] {
            find(on, cx);
            for y in (0..100).chain(330..360).map(|y| y as f32) {
                scroll(y, cx);
                let (v, h) = shown(cx);
                let last = v.last().unwrap();
                assert!(last.1 + line_h() >= h, "at {y}: {last:?} of {h}");
                assert!(v[0].1 <= 0. || v[0] == (0, room - y), "at {y}: {:?}", v[0]);
            }
        }
        // At the top, opening it moves the text down from under it, and closing it back.
        scroll(0., cx);
        find(true, cx);
        assert_eq!(shown(cx).0[0], (0, ROOM_TOP));
        let widget = cx.debug_bounds("find-widget").unwrap().size.height;
        ed.update_in(cx, |e, window, cx| e.open_replace(&FindReplace, window, cx));
        draw(cx);
        let both = cx.debug_bounds("find-widget").unwrap().size.height;
        assert!(widget < both && both <= px(ROOM_TOP), "{widget} {both}");
        find(false, cx);
        assert_eq!(shown(cx).0[0], (0, 0.));
        // Further down, the lines stay where they are.
        scroll(400., cx);
        let was = shown(cx).0;
        find(true, cx);
        assert_eq!(shown(cx).0, was);
        find(false, cx);
        assert_eq!(shown(cx).0, was);
        // As far as it goes: the last line, then the room.
        scroll(99999., cx);
        let (v, h) = shown(cx);
        let end = v.iter().find(|d| d.0 == 99).unwrap().1 + line_h();
        assert!((h - end - ROOM_END).abs() < 0.1, "{end} of {h}");
        // The caret to a line near the top that's wholly in view: nothing moves.
        scroll(390., cx);
        let was = shown(cx).0;
        let line = was.iter().find(|d| d.1 >= 0.).unwrap().0;
        ed.update(cx, |e, cx| e.move_to((line, 0), false, cx));
        draw(cx);
        assert_eq!(shown(cx).0, was);
        // To the first line, and to the last: in view.
        ed.update(cx, |e, cx| e.move_to((0, 0), false, cx));
        draw(cx);
        assert_eq!(shown(cx).0[0], (0, 0.));
        ed.update(cx, |e, cx| e.move_to((99, 0), false, cx));
        draw(cx);
        let (v, h) = shown(cx);
        let y = v.iter().find(|d| d.0 == 99).unwrap().1;
        assert!(y >= 0. && y + line_h() <= h, "{y} of {h}");
        // Going to a line puts it at the top.
        ed.update(cx, |e, cx| e.show_line(50, cx));
        draw(cx);
        assert!(shown(cx).0.contains(&(50, 0.)), "{:?}", shown(cx).0[0]);
    }

    /// Unwrapped, a long line scrolls sideways with the wheel, a short first line or not, and the
    /// text doesn't move up or down with it.
    #[gpui::test]
    fn long_lines_scroll_sideways(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            cx.set_global(crate::theme::Theme::new(
                gpui::WindowAppearance::Light,
                Default::default(),
            ));
            cx.set_global(crate::settings::Prefs {
                wrap_code: false,
                ..Default::default()
            });
        });
        let text = format!("a\n{}\n{}", "x".repeat(400), vec!["b"; 60].join("\n"));
        let (ed, cx) = cx.add_window_view(|_, cx| Editor::new("a.txt".into(), text, cx));
        cx.simulate_resize(gpui::size(px(400.), px(300.)));
        let draw = |cx: &mut gpui::VisualTestContext| {
            for _ in 0..3 {
                cx.run_until_parked();
                cx.update(|window, cx| {
                    window.refresh();
                    window.draw(cx).clear(cx)
                });
            }
        };
        draw(cx);
        let at = |cx: &mut gpui::VisualTestContext| {
            ed.read_with(cx, |e, _| {
                (e.hcol.get(), e.scroll.0.borrow().base_handle.offset().y)
            })
        };
        let (h0, y0) = at(cx);
        assert_eq!(h0, 0);
        let mid = gpui::point(px(200.), px(150.));
        let wheel = |d: gpui::Point<Pixels>, cx: &mut gpui::VisualTestContext| {
            cx.simulate_event(gpui::ScrollEvent {
                source: gpui::ScrollSource::Pointer,
                position: mid,
                delta: gpui::ScrollDelta::Pixels(d),
                modifiers: Default::default(),
                touch_phase: gpui::TouchPhase::Moved,
            });
            draw(cx);
        };
        wheel(gpui::point(px(-200.), px(0.)), cx);
        let (h, y) = at(cx);
        assert!(h > 0, "sideways: {h}");
        assert_eq!(y, y0, "the text moved up or down");
        // And back to the left edge.
        wheel(gpui::point(px(400.), px(0.)), cx);
        assert_eq!(at(cx), (0, y0));
    }

    /// A text box in a form has no room around its text.
    #[gpui::test]
    fn a_text_box_has_no_room(cx: &mut gpui::TestAppContext) {
        let e = cx.update(|cx| cx.new(|cx| Editor::text_box("a".into(), None, cx)));
        assert_eq!(e.read_with(cx, |e, _| e.room()), (0, 0));
    }

    /// A box is coloured as the language its owner gives it, and has no name to ask about.
    #[gpui::test]
    fn a_text_box_is_coloured_as_its_language(cx: &mut gpui::TestAppContext) {
        let sql = "SELECT 1 FROM t";
        let coloured = |lang, cx: &mut gpui::TestAppContext| {
            let e = cx.update(|cx| cx.new(|cx| Editor::text_box(sql.into(), lang, cx)));
            cx.executor()
                .advance_clock(std::time::Duration::from_secs(1));
            cx.run_until_parked();
            e.read_with(cx, |e, _| e.colours.iter().any(|l| !l.is_empty()))
        };
        assert!(coloured(Some("sql"), cx));
        assert!(!coloured(None, cx));
    }

    /// Text put in place of all of it is a change to save; text loaded is as it's saved, with
    /// its own line endings. Both are undone.
    #[gpui::test]
    fn all_of_the_text_is_replaced(cx: &mut gpui::TestAppContext) {
        let e = cx.update(|cx| cx.new(|cx| Editor::new("a".into(), "a\r\nb".into(), cx)));
        e.update(cx, |e, cx| {
            e.put_text("\u{feff}c\nd".into(), cx);
            assert_eq!((e.saved_text(), e.is_dirty()), ("c\r\nd".into(), true));
            let state = e.seal();
            e.mark_saved(state, cx);
            assert!(!e.is_dirty());
            e.load_text("\u{feff}e\nf".into(), cx);
            assert_eq!(
                (e.saved_text(), e.is_dirty()),
                ("\u{feff}e\nf".into(), false)
            );
            for want in ["c\nd", "a\nb"] {
                e.history.undo(&mut e.lines);
                assert_eq!(e.all_text(), want);
                assert!(e.is_dirty());
            }
        });
    }
}
