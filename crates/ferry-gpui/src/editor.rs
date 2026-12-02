//! The text editor (the Tauri app's `src/app/editor.rs`): a text file on any device, edited in a
//! pane, with code in colour (ferry-core's `preview::highlight`), line numbers, find and replace,
//! undo, and Save, which writes through `Device::write` with the version the file was opened at,
//! so a file changed meanwhile on the device isn't written over, and the old one is backed up.

use crate::icons::Icon;
use crate::text_field::{FieldEvent, TextField};
use crate::theme::{theme, MONO};
use crate::widgets::{icon_button, toggle_button, word_button};
use ferry_core::device::{DevError, Device};
use ferry_core::find::FindOpts;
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

mod edits;
mod file;
mod find;
mod mouse;
mod moves;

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
        FindCase,
        FindWord,
        FindRegex,
        FindKeepCase,
        FindPrev,
        Close,
        WordLeft,
        WordRight
    ]
);

const CONTEXT: &str = "Editor";
/// The find bar, where the find options' keys work too.
const FIND_CONTEXT: &str = "EditorFind";
/// At most this many matches are found and marked.
const FIND_MAX: usize = 10_000;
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
    for c in [Some(CONTEXT), Some(FIND_CONTEXT)] {
        cx.bind_keys([
            KeyBinding::new("alt-secondary-c", FindCase, c),
            KeyBinding::new("alt-secondary-w", FindWord, c),
            KeyBinding::new("alt-secondary-r", FindRegex, c),
            KeyBinding::new("alt-secondary-p", FindKeepCase, c),
        ]);
    }
    cx.bind_keys([KeyBinding::new("shift-enter", FindPrev, Some(FIND_CONTEXT))]);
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
    /// Lines end in CRLF in the file (they're LF here); it had both endings.
    crlf: bool,
    mixed: bool,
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
    /// Where what's found is: from, to (at most `FIND_MAX`).
    hits: Vec<(Pos, Pos)>,
    find_opts: FindOpts,
    /// Replace keeps each match's case (Foo becomes Bar, FOO becomes BAR).
    keep_case: bool,
    /// What's wrong with the regular expression typed.
    find_err: Option<String>,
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

/// Source files' languages, by name, then by extension (the Tauri app's `util.rs`), for the
/// status bar.
const CODE_NAMES: &[(&str, &str)] = &[
    ("makefile", "Makefile"),
    ("gnumakefile", "Makefile"),
    ("dockerfile", "Dockerfile"),
    ("containerfile", "Dockerfile"),
    ("cmakelists.txt", "CMake"),
    ("gemfile", "Ruby"),
    ("rakefile", "Ruby"),
    ("podfile", "Ruby"),
    ("vagrantfile", "Ruby"),
    ("justfile", "Makefile"),
];
const CODE_EXTS: &[(&[&str], &str)] = &[
    (&["rs"], "Rust"),
    (&["c", "h"], "C"),
    (&["cpp", "cc", "cxx", "hpp", "hh", "hxx", "ino"], "C++"),
    (&["m", "mm"], "Objective-C"),
    (&["cs"], "C#"),
    (&["go"], "Go"),
    (&["swift"], "Swift"),
    (&["java"], "Java"),
    (&["kt", "kts"], "Kotlin"),
    (&["scala", "sc"], "Scala"),
    (&["groovy", "gradle"], "Groovy"),
    (&["dart"], "Dart"),
    (&["js", "mjs", "cjs", "jsx"], "JavaScript"),
    (&["ts", "mts", "cts", "tsx"], "TypeScript"),
    (&["vue", "svelte"], "Component"),
    (&["py", "pyw", "pyi"], "Python"),
    (&["rb", "rake", "gemspec"], "Ruby"),
    (&["php"], "PHP"),
    (&["pl", "pm"], "Perl"),
    (&["lua"], "Lua"),
    (&["r"], "R"),
    (&["jl"], "Julia"),
    (&["hs"], "Haskell"),
    (&["ml", "mli"], "OCaml"),
    (&["fs", "fsx"], "F#"),
    (&["ex", "exs"], "Elixir"),
    (&["erl", "hrl"], "Erlang"),
    (&["clj", "cljs", "edn"], "Clojure"),
    (&["lisp", "el", "scm"], "Lisp"),
    (&["zig"], "Zig"),
    (&["nim"], "Nim"),
    (&["d"], "D"),
    (&["pas"], "Pascal"),
    (&["sh", "bash", "zsh", "fish", "command"], "Shell"),
    (&["ps1", "psm1"], "PowerShell"),
    (&["bat", "cmd"], "Batch"),
    (&["sql"], "SQL"),
    (&["html", "htm", "xhtml"], "HTML"),
    (&["css", "scss", "sass", "less"], "CSS"),
    (&["json", "jsonc", "json5"], "JSON"),
    (&["xml", "plist", "xsd", "xsl"], "XML"),
    (&["yaml", "yml"], "YAML"),
    (&["toml"], "TOML"),
    (&["tex", "sty", "bib"], "LaTeX"),
    (&["diff", "patch"], "Diff"),
    (&["proto"], "Protobuf"),
    (&["graphql", "gql"], "GraphQL"),
    (&["tf"], "Terraform"),
    (&["cmake"], "CMake"),
    (&["mk"], "Makefile"),
];

/// The language of a source file, by its name or extension.
pub fn language(name: &str) -> Option<&'static str> {
    let lower = name.to_lowercase();
    if let Some((_, l)) = CODE_NAMES.iter().find(|(n, _)| *n == lower) {
        return Some(l);
    }
    // "Dockerfile.dev", "app.Dockerfile"
    if lower.starts_with("dockerfile.") || lower.ends_with(".dockerfile") {
        return Some("Dockerfile");
    }
    let x = lower.rsplit_once('.').map(|(_, e)| e).unwrap_or_default();
    CODE_EXTS
        .iter()
        .find(|(xs, _)| xs.contains(&x))
        .map(|(_, l)| *l)
}

/// The text with every line ending as LF, whether CRLF was the more common ending, and whether
/// the text had both. Saving puts the more common one back on every line.
pub fn to_lf(t: String) -> (String, bool, bool) {
    if !t.contains('\r') {
        return (t, false, false);
    }
    let crlf = t.matches("\r\n").count();
    let lf = t.matches('\n').count() - crlf;
    (
        t.replace("\r\n", "\n").replace('\r', "\n"),
        crlf > lf,
        crlf > 0 && lf > 0,
    )
}

/// (lines, characters) in a selection; (0, 0) when it's empty. A last line break doesn't start a
/// line of its own.
pub fn selected(s: &str) -> (usize, usize) {
    if s.is_empty() {
        return (0, 0);
    }
    let breaks = s.matches('\n').count();
    (
        breaks + 1 - usize::from(s.ends_with('\n')),
        s.chars().count(),
    )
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
        let (text, crlf, mixed) = to_lf(text);
        let lines: Vec<String> = text.split('\n').map(|l| l.to_string()).collect();
        let mut this = Editor {
            focus: cx.focus_handle(),
            dev,
            key,
            path,
            name,
            version,
            crlf,
            mixed,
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
            find_opts: FindOpts::default(),
            keep_case: false,
            find_err: None,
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
    /// Whether there are changes not saved.
    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    /// Saves as ⌘S does: into the book, for a chapter (`save_to`).
    pub fn keep(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.save(&Save, window, cx);
    }

    /// Puts changes not saved where `save_to` keeps them (a chapter into its book), quietly:
    /// before the chapter shown changes. Err says why they couldn't be.
    pub fn commit(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        let Some(f) = self.save_to.as_ref().filter(|_| self.dirty) else {
            return Ok(());
        };
        f(&self.saved_text())?;
        self.dirty = false;
        cx.notify();
        Ok(())
    }

    pub fn save_to(&mut self, f: impl Fn(&str) -> Result<(), String> + 'static) {
        self.save_to = Some(Box::new(f));
    }

    fn text(&self) -> String {
        self.lines.join("\n")
    }

    /// The text as it's saved: with the file's line endings.
    fn saved_text(&self) -> String {
        self.lines.join(if self.crlf { "\r\n" } else { "\n" })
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

    fn reveal(&self) {
        self.scroll
            .scroll_to_item(self.cursor.0, ScrollStrategy::Center);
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
            .filter(|((l0, _), (l1, _))| *l0 <= i && i <= *l1)
            .map(|((l0, b0), (l1, b1))| {
                let a = if *l0 == i { x_of(*b0) } else { 0.0 };
                let b = if *l1 == i {
                    x_of(*b1)
                } else {
                    x_of(line.len()) + cw
                };
                (a, b, gpui::rgba(0xffd40055))
            })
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
            .when(current, |d| d.bg(t.hover))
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
                    .text_color(if current { t.muted } else { t.subtle })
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
            let o = self.find_opts;
            let k = crate::pane::keys;
            let opt = |id: &'static str,
                       glyph: &'static str,
                       label: &'static str,
                       on: bool,
                       flip: fn(&mut FindOpts, &mut bool)| {
                toggle_button(
                    id,
                    glyph,
                    label,
                    on,
                    t,
                    cx.listener(move |this, _, _, cx| this.set_find_opt(flip, cx)),
                )
            };
            let count = match &self.find_err {
                Some(e) => div()
                    .text_xs()
                    .text_color(t.danger)
                    .max_w(px(260.))
                    .truncate()
                    .child(format!("Not a pattern: {e}")),
                None => div()
                    .text_xs()
                    .text_color(t.muted)
                    .flex_none()
                    .child(self.hit_count()),
            };
            div()
                .key_context(FIND_CONTEXT)
                .flex()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap_1()
                .px_2()
                .py_1()
                .border_b_1()
                .border_color(t.line)
                .child(div().flex_1().min_w(px(160.)).child(f.clone()))
                .child(opt(
                    "find-case",
                    "Aa",
                    k("Match case (⌥⌘C)", "Match case (Ctrl+Alt+C)"),
                    o.case,
                    |o, _| o.case = !o.case,
                ))
                .child(opt(
                    "find-word",
                    "ab",
                    k("Match whole word (⌥⌘W)", "Match whole word (Ctrl+Alt+W)"),
                    o.word,
                    |o, _| o.word = !o.word,
                ))
                .child(opt(
                    "find-regex",
                    ".*",
                    k(
                        "Use regular expression (⌥⌘R)",
                        "Use regular expression (Ctrl+Alt+R)",
                    ),
                    o.regex,
                    |o, _| o.regex = !o.regex,
                ))
                .child(count)
                .child(icon_button(
                    "find-prev",
                    Icon::Prev,
                    "Previous match (⇧Enter)",
                    !self.hits.is_empty(),
                    t,
                    cx.listener(|this, _, _, cx| this.prev_hit(cx)),
                ))
                .child(icon_button(
                    "find-next",
                    Icon::Next,
                    "Next match (Enter)",
                    !self.hits.is_empty(),
                    t,
                    cx.listener(|this, _, _, cx| this.next_hit(cx)),
                ))
                .child(div().flex_1().min_w(px(160.)).child(w.clone()))
                .child(opt(
                    "find-keep",
                    "AB",
                    k(
                        "Preserve case: Foo becomes Bar, FOO becomes BAR (⌥⌘P)",
                        "Preserve case: Foo becomes Bar, FOO becomes BAR (Ctrl+Alt+P)",
                    ),
                    self.keep_case,
                    |_, k| *k = !*k,
                ))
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
            .child(bar)
            .children(find_bar)
            .child(body)
            .child(self.status_bar(cx))
    }
}

impl Editor {
    /// Under the text: what happened last (or whether it's saved), what's selected, where the
    /// caret is, the line endings, the encoding and the language.
    fn status_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let (words, bad) = match &self.note {
            Some((w, bad)) => (w.clone(), *bad),
            None if self.dirty => ("Unsaved changes".to_string(), false),
            None => ("Saved".to_string(), false),
        };
        let (l, b) = self.cursor;
        let col = self
            .lines
            .get(l)
            .map_or(0, |s| s[..b.min(s.len())].chars().count());
        let picked = self.selected_text().map_or((0, 0), |s| selected(&s));
        let bom = self
            .lines
            .first()
            .is_some_and(|s| s.starts_with('\u{feff}'));
        let seg = |text: String, tip: Option<&'static str>, id: &'static str| {
            div()
                .id(id)
                .text_color(t.muted)
                .child(text)
                .when_some(tip, |d, tip| {
                    d.tooltip(move |_, cx| crate::widgets::Tip::view(tip.into(), cx))
                })
        };
        div()
            .flex_none()
            .flex()
            .flex_row()
            .items_center()
            .gap_3()
            .px_3()
            .h(px(24.))
            .border_t_1()
            .border_color(t.line)
            .text_xs()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(if bad { t.danger } else { t.muted })
                    .child(words),
            )
            .when(
                self.lines.iter().map(|l| l.len() + 1).sum::<usize>() > COLOUR_MAX,
                |d| {
                    d.child(seg(
                        "Plain: big file".into(),
                        Some("Colours are off for text over 1 MB"),
                        "ed-plain",
                    ))
                },
            )
            .when(picked.0 > 0, |d| {
                let (pl, pc) = picked;
                d.child(seg(
                    format!(
                        "{pl} {}, {pc} {} selected",
                        if pl == 1 { "line" } else { "lines" },
                        if pc == 1 { "character" } else { "characters" },
                    ),
                    None,
                    "ed-picked",
                ))
            })
            .child(seg(
                format!("{}:{}", l + 1, col + 1),
                Some("Line:column"),
                "ed-caret",
            ))
            .child(seg(
                if self.crlf { "CRLF" } else { "LF" }.into(),
                Some(if self.mixed {
                    "Line endings. The file had both LF and CRLF: it's saved with one."
                } else {
                    "Line endings"
                }),
                "ed-endings",
            ))
            .child(seg(
                if bom { "UTF-8 with BOM" } else { "UTF-8" }.into(),
                None,
                "ed-encoding",
            ))
            .child(seg(
                language(&self.name).unwrap_or("Text").into(),
                None,
                "ed-language",
            ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_endings_selections_and_languages() {
        assert_eq!(to_lf("a\nb".into()), ("a\nb".into(), false, false));
        assert_eq!(to_lf("a\r\nb\r\n".into()), ("a\nb\n".into(), true, false));
        assert_eq!(
            to_lf("a\r\nb\nc\r\n".into()),
            ("a\nb\nc\n".into(), true, true)
        );
        assert_eq!(selected(""), (0, 0));
        assert_eq!(selected("ab\ncd\n"), (2, 6));
        assert_eq!(selected("é"), (1, 1));
        assert_eq!(language("main.RS"), Some("Rust"));
        assert_eq!(language("Dockerfile.dev"), Some("Dockerfile"));
        assert_eq!(language("notes.txt"), None);
    }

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
