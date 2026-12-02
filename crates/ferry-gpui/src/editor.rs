//! The text editor (the Tauri app's `src/app/editor.rs`): a text file on any device, edited in a
//! pane, with code in colour (ferry-core's `preview::highlight`), line numbers, find and replace,
//! undo, and Save, which writes through `Device::write` with the version the file was opened at,
//! so a file changed meanwhile on the device isn't written over, and the old one is backed up.

use crate::icons::Icon;
use crate::text_field::{FieldEvent, TextField};
use crate::theme::{theme, MONO};
use crate::widgets::{icon_button, word_button};
use ferry_core::device::{DevError, Device};
use ferry_core::preview::highlight;
use gpui::{
    actions, canvas, div, prelude::*, px, App, Bounds, ClipboardItem, Context, Entity,
    EntityInputHandler, EventEmitter, FocusHandle, Focusable, KeyBinding, MouseButton,
    MouseDownEvent, MouseMoveEvent, Pixels, Point, ScrollStrategy, StyledText, Subscription,
    UTF16Selection, UniformListScrollHandle, Window,
};
use std::cell::{Cell, RefCell};
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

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
        Copy,
        Cut,
        Paste,
        Undo,
        Redo,
        Save,
        Find,
        Close,
        WordLeft,
        WordRight
    ]
);

const CONTEXT: &str = "Editor";
const LINE_H: f32 = 20.0;
const GUTTER: f32 = 56.0;
/// Text files bigger than this open as downloads instead, as in the Tauri app (`TEXT_MAX`).
pub const TEXT_MAX: u64 = 5 * 1024 * 1024;
/// Code is coloured up to this size; bigger files are plain.
const COLOUR_MAX: usize = 1024 * 1024;
/// A tab is shown this many spaces wide.
const TAB: usize = 4;

pub fn bind_keys(cx: &mut App) {
    let c = Some(CONTEXT);
    cx.bind_keys([
        KeyBinding::new("left", Left, c),
        KeyBinding::new("right", Right, c),
        KeyBinding::new("up", Up, c),
        KeyBinding::new("down", Down, c),
        KeyBinding::new("home", Home, c),
        KeyBinding::new("end", End, c),
        KeyBinding::new("secondary-home", DocStart, c),
        KeyBinding::new("secondary-end", DocEnd, c),
        KeyBinding::new("secondary-up", DocStart, c),
        KeyBinding::new("secondary-down", DocEnd, c),
        KeyBinding::new("pageup", PageUp, c),
        KeyBinding::new("pagedown", PageDown, c),
        KeyBinding::new("shift-left", SelectLeft, c),
        KeyBinding::new("shift-right", SelectRight, c),
        KeyBinding::new("shift-up", SelectUp, c),
        KeyBinding::new("shift-down", SelectDown, c),
        KeyBinding::new("shift-home", SelectHome, c),
        KeyBinding::new("shift-end", SelectEnd, c),
        KeyBinding::new("alt-left", WordLeft, c),
        KeyBinding::new("alt-right", WordRight, c),
        KeyBinding::new("ctrl-left", WordLeft, c),
        KeyBinding::new("ctrl-right", WordRight, c),
        KeyBinding::new("secondary-a", SelectAll, c),
        KeyBinding::new("backspace", Backspace, c),
        KeyBinding::new("delete", Delete, c),
        KeyBinding::new("enter", Newline, c),
        KeyBinding::new("tab", Indent, c),
        KeyBinding::new("secondary-c", Copy, c),
        KeyBinding::new("secondary-x", Cut, c),
        KeyBinding::new("secondary-v", Paste, c),
        KeyBinding::new("secondary-z", Undo, c),
        KeyBinding::new("secondary-shift-z", Redo, c),
        KeyBinding::new("secondary-y", Redo, c),
        KeyBinding::new("secondary-s", Save, c),
        KeyBinding::new("secondary-f", Find, c),
        KeyBinding::new("escape", Close, c),
    ]);
}

pub enum EditorEvent {
    /// Done with: the pane shows its folder again.
    Closed,
    /// Saved: the folder it's in changed.
    Saved,
}

/// Where Save puts the text instead of the file.
type SaveTo = Box<dyn Fn(&str) -> Result<(), String>>;

/// A place in the text: a line, and a byte in it.
type Pos = (usize, usize);

pub struct Editor {
    focus: FocusHandle,
    dev: Arc<Device>,
    /// Names the device and file for the colours kept between pieces.
    key: String,
    pub path: String,
    pub name: String,
    /// What the file was when opened (or last saved), so a change made elsewhere is noticed.
    version: String,
    lines: Vec<String>,
    cursor: Pos,
    /// Where the selection started; the cursor is its other end.
    anchor: Option<Pos>,
    /// Text being composed by an input method, as a range in the cursor's line.
    marked: Option<Range<usize>>,
    dirty: bool,
    undo: Vec<(Vec<String>, Pos)>,
    redo: Vec<(Vec<String>, Pos)>,
    /// Each line's coloured runs: byte ranges and their kind.
    colours: Vec<Vec<(Range<usize>, u8)>>,
    /// Counts edits, so colours made for an older text are dropped.
    edits: u64,
    scroll: UniformListScrollHandle,
    /// A character's width (the font is monospaced), and where the text is on the screen.
    char_w: Rc<Cell<f32>>,
    text_at: Rc<Cell<Point<Pixels>>>,
    /// How many lines are in view, for Page Up and Down.
    rows: Rc<Cell<usize>>,
    /// The lines drawn last, and where each one's top is on the screen.
    drawn: Rc<RefCell<Vec<(usize, f32)>>>,
    selecting: bool,
    find: Option<(Entity<TextField>, Entity<TextField>, Vec<Subscription>)>,
    /// Where what's found is: (line, byte range).
    hits: Vec<(usize, Range<usize>)>,
    note: Option<(String, bool)>,
    saving: bool,
    /// Asked to close with changes not saved: closing again leaves them.
    leaving: bool,
    /// Where Save puts the text instead of the file: a book's chapter, kept in the book until
    /// the book is saved.
    save_to: Option<SaveTo>,
}

impl EventEmitter<EditorEvent> for Editor {}

impl Focusable for Editor {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

/// `line` as shown, tabs as spaces, and where each byte of it is in what's shown.
fn shown(line: &str) -> (String, Vec<usize>) {
    let mut out = String::with_capacity(line.len());
    let mut at = Vec::with_capacity(line.len() + 1);
    let mut col = 0;
    for (i, c) in line.char_indices() {
        for _ in 0..c.len_utf8() {
            at.push(out.len());
        }
        let _ = i;
        if c == '\t' {
            let n = TAB - col % TAB;
            out.extend(std::iter::repeat_n(' ', n));
            col += n;
        } else {
            out.push(c);
            col += 1;
        }
    }
    at.push(out.len());
    (out, at)
}

/// How many characters across byte `b` of `line` is shown (tabs as spaces).
fn column(line: &str, b: usize) -> usize {
    let mut col = 0;
    for c in line[..b.min(line.len())].chars() {
        col += if c == '\t' { TAB - col % TAB } else { 1 };
    }
    col
}

/// The byte of `line` nearest `col` characters across.
fn byte_at_column(line: &str, col: usize) -> usize {
    let mut c = 0;
    for (i, ch) in line.char_indices() {
        let w = if ch == '\t' { TAB - c % TAB } else { 1 };
        if c + w / 2 >= col && c >= col.saturating_sub(w / 2) {
            return i;
        }
        if c + w > col {
            return if col - c > w / 2 {
                i + ch.len_utf8()
            } else {
                i
            };
        }
        c += w;
    }
    line.len()
}

impl Editor {
    /// Opens `path` on `dev` (slow: on a background thread): its text and version.
    pub fn read(dev: &Device, path: &str) -> Result<(String, String), String> {
        let st = dev
            .stat(path)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| format!("No such file: {path}"))?;
        if st.dir {
            return Err(format!("{path} is a folder."));
        }
        if st.size > TEXT_MAX {
            return Err(format!(
                "{} is too big to edit here ({} MB).",
                st.name,
                st.size / 1024 / 1024
            ));
        }
        let (data, version) = dev.read(path).map_err(|e| e.to_string())?;
        let text = String::from_utf8(data)
            .map_err(|_| format!("{} isn't UTF-8 text, so it can't be edited here.", st.name))?;
        Ok((text, version))
    }

    pub fn new(
        dev: Arc<Device>,
        key: String,
        path: String,
        text: String,
        version: String,
        cx: &mut Context<Self>,
    ) -> Self {
        let name = ferry_core::device::basename(&path).to_string();
        let lines: Vec<String> = text.split('\n').map(|l| l.to_string()).collect();
        let mut this = Editor {
            focus: cx.focus_handle(),
            dev,
            key,
            path,
            name,
            version,
            lines,
            cursor: (0, 0),
            anchor: None,
            marked: None,
            dirty: false,
            undo: vec![],
            redo: vec![],
            colours: vec![],
            edits: 0,
            scroll: UniformListScrollHandle::new(),
            char_w: Rc::new(Cell::new(8.0)),
            text_at: Rc::new(Cell::new(Point::default())),
            rows: Rc::new(Cell::new(30)),
            drawn: Rc::new(RefCell::new(vec![])),
            selecting: false,
            find: None,
            hits: vec![],
            note: None,
            saving: false,
            leaving: false,
            save_to: None,
        };
        this.recolour(cx);
        this
    }

    pub fn focus(&self, window: &mut Window) {
        window.focus(&self.focus);
    }

    /// Save gives the text to `f` instead of writing the file.
    pub fn save_to(&mut self, f: impl Fn(&str) -> Result<(), String> + 'static) {
        self.save_to = Some(Box::new(f));
    }

    fn text(&self) -> String {
        self.lines.join("\n")
    }

    /// Colours the text again, in the background, a moment after the last edit.
    fn recolour(&mut self, cx: &mut Context<Self>) {
        let text = self.text();
        if text.len() > COLOUR_MAX || !crate::settings::prefs(cx).colour {
            self.colours.clear();
            return;
        }
        let (key, name, edits) = (
            format!("{}\n{}", self.key, self.path),
            self.name.clone(),
            self.edits,
        );
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(250))
                .await;
            if this
                .update(cx, |this, _| this.edits != edits)
                .unwrap_or(true)
            {
                return;
            }
            let runs = cx
                .background_executor()
                .spawn(async move {
                    let c = highlight::colour(&key, &name, 0, &text, None);
                    crate::preview::lines(&text, c.runs.as_deref())
                        .into_iter()
                        .map(|(_, spans)| spans)
                        .collect::<Vec<_>>()
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.edits == edits {
                    this.colours = runs;
                    cx.notify();
                }
            });
        })
        .detach();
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
        let ((l0, b0), (l1, b1)) = self.selection()?;
        if l0 == l1 {
            return Some(self.lines[l0][b0..b1].to_string());
        }
        let mut s = self.lines[l0][b0..].to_string();
        for l in &self.lines[l0 + 1..l1] {
            s.push('\n');
            s.push_str(l);
        }
        s.push('\n');
        s.push_str(&self.lines[l1][..b1]);
        Some(s)
    }

    /// Remembers the text for Undo, before a change.
    fn before_edit(&mut self) {
        self.undo.push((self.lines.clone(), self.cursor));
        if self.undo.len() > 200 {
            self.undo.remove(0);
        }
        self.redo.clear();
    }

    fn after_edit(&mut self, cx: &mut Context<Self>) {
        self.dirty = true;
        self.leaving = false;
        self.edits += 1;
        self.anchor = None;
        self.reveal();
        if self.find.is_some() {
            self.find_all(cx);
        }
        self.recolour(cx);
        cx.notify();
    }

    /// Takes out the selection, leaving the cursor where it was.
    fn delete_selection(&mut self) -> bool {
        let Some(((l0, b0), (l1, b1))) = self.selection() else {
            return false;
        };
        let tail = self.lines[l1][b1..].to_string();
        self.lines[l0].truncate(b0);
        self.lines[l0].push_str(&tail);
        self.lines.drain(l0 + 1..=l1);
        self.cursor = (l0, b0);
        self.anchor = None;
        true
    }

    /// Puts `text` in at the cursor, over the selection.
    fn insert(&mut self, text: &str) {
        self.delete_selection();
        let (l, b) = self.cursor;
        let tail = self.lines[l].split_off(b);
        let mut parts = text.split('\n');
        let first = parts.next().unwrap_or("");
        self.lines[l].push_str(first);
        let mut at = l;
        for p in parts {
            at += 1;
            self.lines.insert(at, p.to_string());
        }
        let end = self.lines[at].len();
        self.lines[at].push_str(&tail);
        self.cursor = (at, end);
    }

    fn type_text(&mut self, text: &str, cx: &mut Context<Self>) {
        self.before_edit();
        self.insert(&text.replace("\r\n", "\n").replace('\r', "\n"));
        self.after_edit(cx);
    }

    fn reveal(&self) {
        self.scroll
            .scroll_to_item(self.cursor.0, ScrollStrategy::Center);
    }

    fn prev_char(&self, (l, b): Pos) -> Pos {
        if b > 0 {
            let line = &self.lines[l];
            let p = line[..b].char_indices().next_back().map_or(0, |(i, _)| i);
            (l, p)
        } else if l > 0 {
            (l - 1, self.lines[l - 1].len())
        } else {
            (0, 0)
        }
    }

    fn next_char(&self, (l, b): Pos) -> Pos {
        let line = &self.lines[l];
        if b < line.len() {
            let n = line[b..].chars().next().map_or(0, char::len_utf8);
            (l, b + n)
        } else if l + 1 < self.lines.len() {
            (l + 1, 0)
        } else {
            (l, b)
        }
    }

    fn word_edge(&self, from: Pos, forward: bool) -> Pos {
        let mut p = from;
        let is_word = |c: char| c.is_alphanumeric() || c == '_';
        let char_at = |p: Pos, this: &Self| -> Option<char> {
            if forward {
                this.lines[p.0][p.1..].chars().next()
            } else {
                this.lines[p.0][..p.1].chars().next_back()
            }
        };
        let step = |p: Pos, this: &Self| {
            if forward {
                this.next_char(p)
            } else {
                this.prev_char(p)
            }
        };
        while let Some(c) = char_at(p, self) {
            if is_word(c) {
                break;
            }
            let n = step(p, self);
            if n == p {
                return p;
            }
            p = n;
        }
        while let Some(c) = char_at(p, self) {
            if !is_word(c) {
                break;
            }
            p = step(p, self);
        }
        p
    }

    /// The cursor moved to `to`; with `extend`, the selection grows to it.
    fn move_to(&mut self, to: Pos, extend: bool, cx: &mut Context<Self>) {
        if extend {
            self.anchor.get_or_insert(self.cursor);
        } else {
            self.anchor = None;
        }
        self.cursor = to;
        self.reveal();
        cx.notify();
    }

    /// The place `rows` lines up or down, as near the same column as the line has.
    fn vertical(&self, rows: isize) -> Pos {
        let (l, b) = self.cursor;
        let col = column(&self.lines[l], b);
        let nl = (l as isize + rows).clamp(0, self.lines.len() as isize - 1) as usize;
        (nl, byte_at_column(&self.lines[nl], col))
    }

    fn left(&mut self, _: &Left, _: &mut Window, cx: &mut Context<Self>) {
        let to = match self.selection() {
            Some((a, _)) => a,
            None => self.prev_char(self.cursor),
        };
        self.move_to(to, false, cx);
    }

    fn right(&mut self, _: &Right, _: &mut Window, cx: &mut Context<Self>) {
        let to = match self.selection() {
            Some((_, b)) => b,
            None => self.next_char(self.cursor),
        };
        self.move_to(to, false, cx);
    }

    fn up(&mut self, _: &Up, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.vertical(-1), false, cx);
    }

    fn down(&mut self, _: &Down, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.vertical(1), false, cx);
    }

    fn home(&mut self, _: &Home, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.line_start(), false, cx);
    }

    fn end(&mut self, _: &End, _: &mut Window, cx: &mut Context<Self>) {
        let l = self.cursor.0;
        self.move_to((l, self.lines[l].len()), false, cx);
    }

    /// Home goes to where the line's text starts, then to its very start.
    fn line_start(&self) -> Pos {
        let (l, b) = self.cursor;
        let indent = self.lines[l].len() - self.lines[l].trim_start().len();
        (l, if b == indent { 0 } else { indent })
    }

    fn doc_start(&mut self, _: &DocStart, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to((0, 0), false, cx);
    }

    fn doc_end(&mut self, _: &DocEnd, _: &mut Window, cx: &mut Context<Self>) {
        let l = self.lines.len() - 1;
        self.move_to((l, self.lines[l].len()), false, cx);
    }

    fn page_up(&mut self, _: &PageUp, _: &mut Window, cx: &mut Context<Self>) {
        let n = self.rows.get().max(2) as isize - 1;
        self.move_to(self.vertical(-n), false, cx);
    }

    fn page_down(&mut self, _: &PageDown, _: &mut Window, cx: &mut Context<Self>) {
        let n = self.rows.get().max(2) as isize - 1;
        self.move_to(self.vertical(n), false, cx);
    }

    fn select_left(&mut self, _: &SelectLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.prev_char(self.cursor), true, cx);
    }

    fn select_right(&mut self, _: &SelectRight, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.next_char(self.cursor), true, cx);
    }

    fn select_up(&mut self, _: &SelectUp, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.vertical(-1), true, cx);
    }

    fn select_down(&mut self, _: &SelectDown, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.vertical(1), true, cx);
    }

    fn select_home(&mut self, _: &SelectHome, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.line_start(), true, cx);
    }

    fn select_end(&mut self, _: &SelectEnd, _: &mut Window, cx: &mut Context<Self>) {
        let l = self.cursor.0;
        self.move_to((l, self.lines[l].len()), true, cx);
    }

    fn word_left(&mut self, _: &WordLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.word_edge(self.cursor, false), false, cx);
    }

    fn word_right(&mut self, _: &WordRight, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.word_edge(self.cursor, true), false, cx);
    }

    fn select_all(&mut self, _: &SelectAll, _: &mut Window, cx: &mut Context<Self>) {
        let l = self.lines.len() - 1;
        self.anchor = Some((0, 0));
        self.cursor = (l, self.lines[l].len());
        cx.notify();
    }

    fn backspace(&mut self, _: &Backspace, _: &mut Window, cx: &mut Context<Self>) {
        self.before_edit();
        if !self.delete_selection() {
            let from = self.prev_char(self.cursor);
            if from == self.cursor {
                self.undo.pop();
                return;
            }
            self.anchor = Some(from);
            self.delete_selection();
        }
        self.after_edit(cx);
    }

    fn delete(&mut self, _: &Delete, _: &mut Window, cx: &mut Context<Self>) {
        self.before_edit();
        if !self.delete_selection() {
            let to = self.next_char(self.cursor);
            if to == self.cursor {
                self.undo.pop();
                return;
            }
            self.anchor = Some(to);
            self.delete_selection();
        }
        self.after_edit(cx);
    }

    /// A new line, indented as the one it's split from.
    fn newline(&mut self, _: &Newline, _: &mut Window, cx: &mut Context<Self>) {
        let line = &self.lines[self.cursor.0];
        let indent: String = line
            .chars()
            .take_while(|c| *c == ' ' || *c == '\t')
            .collect();
        self.type_text(&format!("\n{indent}"), cx);
    }

    fn indent(&mut self, _: &Indent, _: &mut Window, cx: &mut Context<Self>) {
        self.type_text(&" ".repeat(TAB), cx);
    }

    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(t) = self.selected_text() {
            cx.write_to_clipboard(ClipboardItem::new_string(t));
        }
    }

    fn cut(&mut self, _: &Cut, w: &mut Window, cx: &mut Context<Self>) {
        if self.selection().is_some() {
            self.copy(&Copy, w, cx);
            self.before_edit();
            self.delete_selection();
            self.after_edit(cx);
        }
    }

    fn paste(&mut self, _: &Paste, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(t) = cx.read_from_clipboard().and_then(|c| c.text()) {
            self.type_text(&t, cx);
        }
    }

    fn undo(&mut self, _: &Undo, _: &mut Window, cx: &mut Context<Self>) {
        if let Some((lines, cur)) = self.undo.pop() {
            self.redo
                .push((std::mem::replace(&mut self.lines, lines), self.cursor));
            self.cursor = cur;
            self.dirty = true;
            self.edits += 1;
            self.anchor = None;
            self.reveal();
            self.recolour(cx);
            cx.notify();
        }
    }

    fn redo(&mut self, _: &Redo, _: &mut Window, cx: &mut Context<Self>) {
        if let Some((lines, cur)) = self.redo.pop() {
            self.undo
                .push((std::mem::replace(&mut self.lines, lines), self.cursor));
            self.cursor = cur;
            self.dirty = true;
            self.edits += 1;
            self.anchor = None;
            self.reveal();
            self.recolour(cx);
            cx.notify();
        }
    }

    /// Writes the text back through `Device::write`, which refuses when the file changed on the
    /// device since it was opened (or saved), and backs up what it replaces.
    fn save(&mut self, _: &Save, _: &mut Window, cx: &mut Context<Self>) {
        if self.saving {
            return;
        }
        if let Some(f) = &self.save_to {
            match f(&self.text()) {
                Ok(()) => {
                    self.dirty = false;
                    self.note =
                        Some(("Kept in the book. Save the book to write it.".into(), false));
                    cx.emit(EditorEvent::Saved);
                }
                Err(e) => self.note = Some((e, true)),
            }
            cx.notify();
            return;
        }
        self.saving = true;
        self.note = Some(("Saving…".into(), false));
        cx.notify();
        let (dev, path, text, version) = (
            self.dev.clone(),
            self.path.clone(),
            self.text(),
            self.version.clone(),
        );
        let edits = self.edits;
        cx.spawn(async move |this, cx| {
            let done = cx
                .background_executor()
                .spawn(async move { dev.write(&path, text.as_bytes(), Some(&version), false) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.saving = false;
                match done {
                    Ok(w) => {
                        this.version = w.version;
                        this.dirty = this.edits != edits;
                        this.note = Some((
                            match w.backup {
                                Some(_) => format!(
                                    "Saved. The old one is backed up on {}.",
                                    ferry_core::platform::COMPUTER
                                ),
                                None => "Saved.".into(),
                            },
                            false,
                        ));
                        cx.emit(EditorEvent::Saved);
                    }
                    Err(DevError::Conflict(m)) => {
                        this.note = Some((
                            format!("{m} Close it and open it again to see the change."),
                            true,
                        ))
                    }
                    Err(e) => this.note = Some((e.to_string(), true)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn close(&mut self, _: &Close, window: &mut Window, cx: &mut Context<Self>) {
        if self.find.is_some() {
            self.find = None;
            self.hits.clear();
            self.focus(window);
            cx.notify();
            return;
        }
        self.leave(cx);
    }

    /// Back to the folder; with changes not saved, only when asked a second time.
    fn leave(&mut self, cx: &mut Context<Self>) {
        if self.dirty && !self.leaving {
            self.leaving = true;
            self.note = Some((
                "Not saved. Save, or close again to leave without saving.".into(),
                true,
            ));
            cx.notify();
            return;
        }
        cx.emit(EditorEvent::Closed);
    }

    /// The find bar: what to find, what to put instead; Enter goes to the next match.
    fn open_find(&mut self, _: &Find, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((f, _, _)) = &self.find {
            window.focus(&f.focus_handle(cx));
            return;
        }
        let picked = self
            .selected_text()
            .filter(|t| !t.contains('\n'))
            .unwrap_or_default();
        let find = cx.new(|cx| {
            let mut f = TextField::new(&picked, 0..picked.len(), cx);
            f.set_hint("Find");
            f
        });
        let with = cx.new(|cx| {
            let mut f = TextField::new("", 0..0, cx);
            f.set_hint("Replace with");
            f
        });
        let subs = vec![
            cx.subscribe_in(
                &find,
                window,
                |this, _, ev: &FieldEvent, window, cx| match ev {
                    FieldEvent::Changed(_) => this.find_all(cx),
                    FieldEvent::Submit(_) => this.next_hit(cx),
                    FieldEvent::Cancel => this.close(&Close, window, cx),
                },
            ),
            cx.subscribe_in(
                &with,
                window,
                |this, _, ev: &FieldEvent, window, cx| match ev {
                    FieldEvent::Submit(_) => this.replace_one(cx),
                    FieldEvent::Cancel => this.close(&Close, window, cx),
                    FieldEvent::Changed(_) => {}
                },
            ),
        ];
        window.focus(&find.focus_handle(cx));
        self.find = Some((find, with, subs));
        self.find_all(cx);
    }

    fn find_text(&self, cx: &App) -> String {
        self.find
            .as_ref()
            .map(|(f, _, _)| f.read(cx).text().to_string())
            .unwrap_or_default()
    }

    /// Finds every match (any case) of what's typed in the find box.
    fn find_all(&mut self, cx: &mut Context<Self>) {
        let q = self.find_text(cx).to_lowercase();
        self.hits.clear();
        if !q.is_empty() {
            for (l, line) in self.lines.iter().enumerate() {
                let low = line.to_lowercase();
                // Lowercasing keeps byte offsets only for text it doesn't change in length.
                if low.len() != line.len() {
                    continue;
                }
                let mut from = 0;
                while let Some(i) = low[from..].find(&q) {
                    self.hits.push((l, from + i..from + i + q.len()));
                    from += i + q.len().max(1);
                }
            }
        }
        cx.notify();
    }

    fn next_hit(&mut self, cx: &mut Context<Self>) {
        let after = self.cursor;
        let next = self
            .hits
            .iter()
            .find(|(l, r)| (*l, r.start) >= after)
            .or_else(|| self.hits.first())
            .cloned();
        if let Some((l, r)) = next {
            self.anchor = Some((l, r.start));
            self.cursor = (l, r.end);
            self.reveal();
            cx.notify();
        }
    }

    /// Replaces the match selected, then goes to the next.
    fn replace_one(&mut self, cx: &mut Context<Self>) {
        let Some((_, with, _)) = &self.find else {
            return;
        };
        let with = with.read(cx).text().to_string();
        let q = self.find_text(cx).to_lowercase();
        let picked = self.selected_text().map(|t| t.to_lowercase());
        if !q.is_empty() && picked.as_deref() == Some(q.as_str()) {
            self.type_text(&with, cx);
        }
        self.next_hit(cx);
    }

    fn replace_all(&mut self, cx: &mut Context<Self>) {
        let Some((_, with, _)) = &self.find else {
            return;
        };
        let with = with.read(cx).text().to_string();
        if self.hits.is_empty() {
            return;
        }
        self.before_edit();
        for (l, r) in self.hits.clone().into_iter().rev() {
            self.lines[l].replace_range(r, &with);
        }
        let n = self.hits.len();
        self.note = Some((
            format!("Replaced {n} {}.", if n == 1 { "match" } else { "matches" }),
            false,
        ));
        self.after_edit(cx);
    }

    /// The place under the mouse: on the line drawn there (or the nearest one drawn).
    fn pos_at(&self, p: Point<Pixels>) -> Pos {
        let origin = self.text_at.get();
        let y: f32 = p.y.into();
        let drawn = self.drawn.borrow();
        let l = drawn
            .iter()
            .find(|(_, top)| y >= *top && y < top + LINE_H)
            .or_else(|| {
                drawn
                    .iter()
                    .min_by(|a, b| (a.1 - y).abs().total_cmp(&(b.1 - y).abs()))
            })
            .map_or(self.cursor.0, |(l, _)| *l)
            .min(self.lines.len() - 1);
        let x: f32 = (p.x - origin.x).into();
        let col = (x / self.char_w.get()).round().max(0.0) as usize;
        (l, byte_at_column(&self.lines[l], col))
    }

    /// Where line `l` is drawn, when it is.
    fn top_of(&self, l: usize) -> Option<f32> {
        self.drawn
            .borrow()
            .iter()
            .find(|(i, _)| *i == l)
            .map(|(_, y)| *y)
    }

    fn mouse_down(&mut self, ev: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.focus(window);
        let at = self.pos_at(ev.position);
        if ev.click_count >= 2 {
            self.anchor = Some(self.word_edge(at, false));
            self.cursor = self.word_edge(at, true);
            cx.notify();
            return;
        }
        if ev.modifiers.shift {
            self.anchor.get_or_insert(self.cursor);
        } else {
            self.anchor = Some(at);
        }
        self.cursor = at;
        self.selecting = true;
        cx.notify();
    }

    fn mouse_move(&mut self, ev: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.selecting && ev.pressed_button == Some(MouseButton::Left) {
            self.cursor = self.pos_at(ev.position);
            cx.notify();
        } else {
            self.selecting = false;
        }
    }

    /// The text's flat UTF-16 offset of `p`, as input methods count.
    fn utf16_of(&self, (l, b): Pos) -> usize {
        let before: usize = self.lines[..l]
            .iter()
            .map(|s| s.encode_utf16().count() + 1)
            .sum();
        before + self.lines[l][..b].encode_utf16().count()
    }

    fn pos_of_utf16(&self, mut at: usize) -> Pos {
        for (l, line) in self.lines.iter().enumerate() {
            let n = line.encode_utf16().count();
            if at <= n {
                let mut u = 0;
                for (i, c) in line.char_indices() {
                    if u >= at {
                        return (l, i);
                    }
                    u += c.len_utf16();
                }
                return (l, line.len());
            }
            at -= n + 1;
        }
        let l = self.lines.len() - 1;
        (l, self.lines[l].len())
    }

    fn row(&self, i: usize, cx: &mut Context<Self>) -> gpui::AnyElement {
        let t = theme(cx);
        let line = &self.lines[i];
        let (text, map) = shown(line);
        let cw = self.char_w.get();
        let mut highlights: Vec<(Range<usize>, gpui::HighlightStyle)> = self
            .colours
            .get(i)
            .map(|spans| {
                spans
                    .iter()
                    .filter(|(r, _)| r.end <= line.len())
                    .map(|(r, k)| (map[r.start]..map[r.end], crate::preview::style_of(*k, &t)))
                    .collect()
            })
            .unwrap_or_default();
        highlights.retain(|(r, _)| r.start < r.end);
        let x_of = |b: usize| column(line, b) as f32 * cw;
        let mut marks: Vec<(f32, f32, gpui::Rgba)> = self
            .hits
            .iter()
            .filter(|(l, _)| *l == i)
            .map(|(_, r)| (x_of(r.start), x_of(r.end), gpui::rgba(0xffd40055)))
            .collect();
        if let Some(((l0, b0), (l1, b1))) = self.selection() {
            if i >= l0 && i <= l1 {
                let a = if i == l0 { x_of(b0) } else { 0.0 };
                let b = if i == l1 {
                    x_of(b1)
                } else {
                    x_of(line.len()) + cw
                };
                marks.push((a, b, t.selected));
            }
        }
        let caret = (self.cursor.0 == i).then(|| x_of(self.cursor.1));
        let current = self.cursor.0 == i;
        let drawn = self.drawn.clone();
        div()
            .id(("line", i))
            .h(px(LINE_H))
            .relative()
            .flex()
            .flex_row()
            .when(current, |d| d.bg(t.stripe))
            .child(
                canvas(
                    move |b, _, _| {
                        let mut d = drawn.borrow_mut();
                        d.retain(|(l, _)| *l != i);
                        d.push((i, b.origin.y.into()));
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .child(
                div()
                    .w(px(GUTTER))
                    .flex_none()
                    .pr_3()
                    .text_right()
                    .text_color(if current { t.muted } else { t.line })
                    .child((i + 1).to_string()),
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .whitespace_nowrap()
                    .children(marks.into_iter().map(|(a, b, c)| {
                        div()
                            .absolute()
                            .top_0()
                            .left(px(a))
                            .w(px((b - a).max(2.0)))
                            .h(px(LINE_H))
                            .bg(c)
                    }))
                    .child(StyledText::new(text).with_highlights(highlights))
                    .when_some(caret, |d, x| {
                        d.child(
                            div()
                                .absolute()
                                .top_0()
                                .left(px(x))
                                .w(px(1.5))
                                .h(px(LINE_H))
                                .bg(t.accent),
                        )
                    }),
            )
            .into_any_element()
    }
}

impl EntityInputHandler for Editor {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        actual: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let text: Vec<u16> = self.text().encode_utf16().collect();
        let r = range.start.min(text.len())..range.end.min(text.len());
        actual.replace(r.clone());
        Some(String::from_utf16_lossy(&text[r]))
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let (a, b) = self.selection().unwrap_or((self.cursor, self.cursor));
        Some(UTF16Selection {
            range: self.utf16_of(a)..self.utf16_of(b),
            reversed: self.anchor.is_some_and(|a| a > self.cursor),
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        let m = self.marked.clone()?;
        let l = self.cursor.0;
        Some(self.utf16_of((l, m.start))..self.utf16_of((l, m.end)))
    }

    fn unmark_text(&mut self, _: &mut Window, _: &mut Context<Self>) {
        self.marked = None;
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(r) = range {
            self.anchor = Some(self.pos_of_utf16(r.start));
            self.cursor = self.pos_of_utf16(r.end);
        } else if let Some(m) = self.marked.take() {
            let l = self.cursor.0;
            self.anchor = Some((l, m.start));
            self.cursor = (l, m.end);
        }
        self.marked = None;
        self.type_text(text, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        _: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(r) = range {
            self.anchor = Some(self.pos_of_utf16(r.start));
            self.cursor = self.pos_of_utf16(r.end);
        } else if let Some(m) = self.marked.take() {
            let l = self.cursor.0;
            self.anchor = Some((l, m.start));
            self.cursor = (l, m.end);
        }
        let start = self.selection().map_or(self.cursor, |(a, _)| a);
        self.type_text(text, cx);
        self.marked =
            (!text.is_empty() && !text.contains('\n')).then(|| start.1..start.1 + text.len());
    }

    fn bounds_for_range(
        &mut self,
        range: Range<usize>,
        _: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let (l, b) = self.pos_of_utf16(range.start);
        let origin = self.text_at.get();
        let x = column(&self.lines[l], b) as f32 * self.char_w.get();
        let y = self.top_of(l).unwrap_or(origin.y.into());
        Some(Bounds::new(
            gpui::point(origin.x + px(x), px(y)),
            gpui::size(px(2.), px(LINE_H)),
        ))
    }

    fn character_index_for_point(
        &mut self,
        p: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        let at = self.pos_at(p);
        Some(self.utf16_of(at))
    }
}

impl Render for Editor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        // The font is monospaced: one character's width places the caret and the selection.
        let font_size = px(13.);
        let style = window.text_style();
        let mut font = style.font();
        font.family = MONO.into();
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
        let n = self.lines.len();
        // Filled again as the lines in view are drawn.
        self.drawn.borrow_mut().clear();
        let (text_at, rows) = (self.text_at.clone(), self.rows.clone());
        let bar = div()
            .flex()
            .flex_row()
            .items_center()
            .gap_1()
            .px_2()
            .h(px(34.))
            .border_b_1()
            .border_color(t.line)
            .bg(t.side)
            .child(icon_button(
                "editor-close",
                Icon::Back,
                "Back to the folder (Escape)",
                true,
                t,
                cx.listener(|this, _, _, cx| this.leave(cx)),
            ))
            .child(div().flex_1().truncate().child(format!(
                "{}{}",
                self.name,
                if self.dirty { " •" } else { "" }
            )))
            .when_some(self.note.clone(), |d, (words, bad)| {
                d.child(
                    div()
                        .text_xs()
                        .text_color(if bad { t.danger } else { t.muted })
                        .child(words),
                )
            })
            .child(icon_button(
                "editor-find",
                Icon::Search,
                "Find and replace",
                true,
                t,
                cx.listener(|this, _, w, cx| this.open_find(&Find, w, cx)),
            ))
            .child(word_button(
                "editor-save",
                Some(Icon::Save),
                "Save",
                self.dirty,
                t,
                cx.listener(|this, _, w, cx| this.save(&Save, w, cx)),
            ));
        let find_bar = self.find.as_ref().map(|(f, w, _)| {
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
                .child(div().flex_1().child(f.clone()))
                .child(
                    div()
                        .text_xs()
                        .text_color(t.muted)
                        .child(format!("{} found", self.hits.len())),
                )
                .child(div().flex_1().child(w.clone()))
                .child(word_button(
                    "replace-one",
                    None,
                    "Replace",
                    false,
                    t,
                    cx.listener(|this, _, _, cx| this.replace_one(cx)),
                ))
                .child(word_button(
                    "replace-all",
                    None,
                    "Replace all",
                    false,
                    t,
                    cx.listener(|this, _, _, cx| this.replace_all(cx)),
                ))
        });
        let body = div()
            .id("editor-body")
            .key_context(CONTEXT)
            .track_focus(&self.focus)
            .flex_1()
            .min_h_0()
            .relative()
            .font_family(MONO)
            .text_size(font_size)
            .bg(t.bg)
            .cursor_text()
            .on_mouse_down(MouseButton::Left, cx.listener(Self::mouse_down))
            .on_mouse_move(cx.listener(Self::mouse_move))
            .child(
                canvas(
                    move |b, _, _| {
                        text_at.set(gpui::point(b.origin.x + px(GUTTER), b.origin.y));
                        let h: f32 = b.size.height.into();
                        rows.set((h / LINE_H) as usize);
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
                gpui::uniform_list(
                    "editor-lines",
                    n,
                    cx.processor(|this, range: Range<usize>, _, cx| {
                        range.map(|i| this.row(i, cx)).collect::<Vec<_>>()
                    }),
                )
                .track_scroll(self.scroll.clone())
                .size_full(),
            );
        div()
            .key_context(CONTEXT)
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
            .on_action(cx.listener(Self::backspace))
            .on_action(cx.listener(Self::delete))
            .on_action(cx.listener(Self::newline))
            .on_action(cx.listener(Self::indent))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::cut))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::undo))
            .on_action(cx.listener(Self::redo))
            .on_action(cx.listener(Self::save))
            .on_action(cx.listener(Self::open_find))
            .on_action(cx.listener(Self::close))
            .size_full()
            .flex()
            .flex_col()
            .child(bar)
            .children(find_bar)
            .child(body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tabs_are_shown_as_spaces_to_the_next_stop() {
        let (s, map) = shown("\tab\tc");
        assert_eq!(s, "    ab  c");
        assert_eq!(map[1], 4);
        assert_eq!(map[4], 8);
        assert_eq!(column("\tab", 2), 5);
        assert_eq!(byte_at_column("\tab", 5), 2);
        assert_eq!(byte_at_column("abc", 9), 3);
    }
}
