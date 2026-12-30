//! Find in folder: the lines under a folder of the computer's that have a text, grouped by file
//! as they're found. The search is ferry-core's (`find_in`), run off the UI thread; the window
//! opens the line asked for and hands over the tabs' texts not saved.

use crate::icons::Icon;
use crate::scrollbar::WheelOnAxis;
use crate::text_field::{FieldEvent, TextField};
use crate::theme::{size, theme};
use crate::widgets::{Named as _, icon, icon_button, toggle_button};
use ferry_core::find::FindOpts;
use ferry_core::find_in::{self, Ask, Done, Found, Query, Unsaved};
use ferry_core::walk;
use futures::StreamExt as _;
use futures::channel::mpsc;
use gpui::{
    App, Context, Entity, EventEmitter, FocusHandle, Focusable, HighlightStyle, ScrollStrategy,
    SharedString, StyledText, Subscription, Task, UniformListScrollHandle, Window, actions, div,
    prelude::*, px, uniform_list,
};
use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

actions!(find_in, [Up, Down, OpenPicked, Fold, Unfold, Back]);

/// The view, and its keys that work while no field has the keyboard.
const CONTEXT: &str = "FindInFolder";
const LIST: &str = "FindInFolder && !TextField";
/// How long typing rests before the folder is read.
const WAIT: Duration = Duration::from_millis(250);

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        crate::keys::key("up", Up, Some(CONTEXT), cx),
        crate::keys::key("down", Down, Some(CONTEXT), cx),
        crate::keys::key("enter", OpenPicked, Some(LIST), cx),
        crate::keys::key("left", Fold, Some(LIST), cx),
        crate::keys::key("right", Unfold, Some(LIST), cx),
        crate::keys::key("escape", Back, Some(LIST), cx),
    ]);
}

pub enum FindInEvent {
    Close,
    /// What's to be searched for changed: the window answers with [`FindInView::run`].
    Search,
    /// Opens `path` (an app path) with the bytes `cols` of line `line` (from 0) selected.
    Open {
        path: String,
        line: usize,
        cols: Range<usize>,
    },
}

/// A file's lines, and whether they're folded away.
struct Group {
    found: Found,
    closed: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Row {
    File(usize),
    Line(usize, usize),
}

pub struct FindInView {
    /// The folder searched.
    root: String,
    /// The pane's Show hidden files.
    hidden: bool,
    text: Entity<TextField>,
    include: Entity<TextField>,
    exclude: Entity<TextField>,
    opts: FindOpts,
    /// Files git ignores are searched too.
    ignored: bool,
    /// By path.
    groups: Vec<Group>,
    rows: Vec<Row>,
    /// The row moved to with the keys or clicked, by path and line number, so it stays that one
    /// as files come in above it. None: the first line.
    picked: Option<(String, Option<usize>)>,
    lines: usize,
    /// How the last search ended; None while there's none, or one under way.
    end: Option<Result<Done, String>>,
    /// Typing rests before this asks for a search.
    waiting: Option<Task<()>>,
    /// While a search runs: what stops it, and what takes its files. Dropped, nothing of it is
    /// shown any more.
    running: Option<(Arc<AtomicBool>, Task<()>)>,
    /// The search was stopped before its end.
    stopped: bool,
    focus: FocusHandle,
    scroll: UniformListScrollHandle,
    _subs: Vec<Subscription>,
}

impl EventEmitter<FindInEvent> for FindInView {}

impl Focusable for FindInView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Drop for FindInView {
    fn drop(&mut self) {
        if let Some((stop, _)) = &self.running {
            stop.store(true, Ordering::Relaxed);
        }
    }
}

/// What the walk lists: git's own rules, unless the files it ignores are asked for.
fn options(hidden: bool, ignored: bool) -> walk::Options {
    walk::Options {
        hidden,
        git_rules: !ignored,
        skip: if ignored { &[".git"] } else { walk::SKIPPED },
        max_files: walk::MOST_FILES,
        follow_links: false,
    }
}

impl FindInView {
    pub fn new(root: String, hidden: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let field = |hint: &str, cx: &mut Context<Self>| {
            cx.new(|cx| {
                let mut f = TextField::new("", 0..0, cx);
                f.set_hint(hint.to_string());
                f
            })
        };
        let text = field("Text to find", cx);
        let include = field("Only these names, e.g. *.rs, src", cx);
        let exclude = field("Leave out, e.g. *.lock, docs/*.md", cx);
        let subs = [&text, &include, &exclude]
            .map(|f| cx.subscribe_in(f, window, Self::field_event))
            .into();
        Self {
            root,
            hidden,
            text,
            include,
            exclude,
            opts: FindOpts::default(),
            ignored: false,
            groups: vec![],
            rows: vec![],
            picked: None,
            lines: 0,
            end: None,
            waiting: None,
            running: None,
            stopped: false,
            focus: cx.focus_handle(),
            scroll: UniformListScrollHandle::new(),
            _subs: subs,
        }
    }

    pub fn root(&self) -> &str {
        &self.root
    }

    /// Gives the keyboard to the text looked for, selected, so typing replaces it.
    pub fn focus_text(&self, window: &mut Window, cx: &mut App) {
        window.focus(&self.text.focus_handle(cx), cx);
        self.text.update(cx, |f, cx| f.choose_all(cx));
    }

    fn field_event(
        &mut self,
        _: &Entity<TextField>,
        ev: &FieldEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match ev {
            FieldEvent::Changed(_) => self.changed(cx),
            FieldEvent::Submit(_) => self.submit(cx),
            FieldEvent::Cancel => self.back(cx),
        }
    }

    /// What's asked for now.
    fn ask(&self, cx: &App) -> Ask {
        let text = |f: &Entity<TextField>| f.read(cx).text().to_string();
        Ask {
            text: text(&self.text),
            opts: self.opts,
            include: text(&self.include),
            exclude: text(&self.exclude),
        }
    }

    /// Stops the search under way, or waiting to start: nothing more of it is shown.
    fn stop(&mut self) {
        self.waiting = None;
        if let Some((stop, _)) = self.running.take() {
            stop.store(true, Ordering::Relaxed);
            self.stopped = true;
        }
    }

    fn clear(&mut self) {
        self.stop();
        self.groups.clear();
        self.rows.clear();
        self.picked = None;
        self.lines = 0;
        self.end = None;
        self.stopped = false;
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
    }

    /// Something typed changed: the old results go, and a search starts once typing rests.
    fn changed(&mut self, cx: &mut Context<Self>) {
        self.clear();
        if !self.text.read(cx).text().is_empty() {
            self.waiting = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(WAIT).await;
                let _ = this.update(cx, |this, cx| this.search_now(cx));
            }));
        }
        cx.notify();
    }

    /// Asks for a search at once (an option changed, or Enter).
    fn search_now(&mut self, cx: &mut Context<Self>) {
        self.clear();
        if !self.text.read(cx).text().is_empty() {
            cx.emit(FindInEvent::Search);
        }
        cx.notify();
    }

    /// Enter in a field: opens the line picked, or searches if what's shown isn't for this.
    fn submit(&mut self, cx: &mut Context<Self>) {
        let searched = self.waiting.is_none() && (self.running.is_some() || self.end.is_some());
        match self.current() {
            Some(at) if searched => self.open_row(at, cx),
            _ => self.search_now(cx),
        }
    }

    /// Esc: stops the search under way, else closes.
    fn back(&mut self, cx: &mut Context<Self>) {
        if self.running.is_some() || self.waiting.is_some() {
            self.stop();
            self.stopped = true;
            cx.notify();
        } else {
            cx.emit(FindInEvent::Close);
        }
    }

    /// Searches the folder for what's asked, `unsaved` searched in place of those files (by
    /// their paths from [`root`](Self::root)).
    pub fn run(&mut self, unsaved: HashMap<String, Unsaved>, cx: &mut Context<Self>) {
        self.clear();
        let ask = self.ask(cx);
        if ask.text.is_empty() {
            return;
        }
        let query = match Query::new(&ask) {
            Ok(q) => q,
            Err(e) => {
                self.end = Some(Err(e));
                cx.notify();
                return;
            }
        };
        let stop = Arc::new(AtomicBool::new(false));
        let (root, how) = (self.root.clone(), options(self.hidden, self.ignored));
        let (tx, mut rx) = mpsc::unbounded();
        let stopped = stop.clone();
        cx.background_executor()
            .spawn(async move {
                let send = tx.clone();
                let done = find_in::in_folder(&root, how, &unsaved, &query, &stopped, &|found| {
                    let _ = send.unbounded_send(Step::File(found));
                });
                let _ = tx.unbounded_send(Step::End(done));
            })
            .detach();
        let listen = cx.spawn(async move |this, cx| {
            while let Some(step) = rx.next().await {
                let mut steps = vec![step];
                while let Ok(step) = rx.try_recv() {
                    steps.push(step);
                }
                if this.update(cx, |this, cx| this.took(steps, cx)).is_err() {
                    break;
                }
            }
        });
        self.running = Some((stop, listen));
        cx.notify();
    }

    fn took(&mut self, steps: Vec<Step>, cx: &mut Context<Self>) {
        let mut end = None;
        for step in steps {
            match step {
                Step::File(found) => {
                    self.lines += found.lines.len();
                    let at = self.groups.partition_point(|g| g.found.path < found.path);
                    let group = Group {
                        found,
                        closed: false,
                    };
                    self.groups.insert(at, group);
                }
                Step::End(done) => end = Some(done),
            }
        }
        self.list_rows();
        if end.is_some() {
            self.end = end;
            self.running = None;
        }
        cx.notify();
    }

    fn list_rows(&mut self) {
        self.rows.clear();
        for (g, group) in self.groups.iter().enumerate() {
            self.rows.push(Row::File(g));
            if !group.closed {
                self.rows
                    .extend((0..group.found.lines.len()).map(|l| Row::Line(g, l)));
            }
        }
    }

    fn key_of(&self, row: Row) -> (String, Option<usize>) {
        match row {
            Row::File(g) => (self.groups[g].found.path.clone(), None),
            Row::Line(g, l) => {
                let found = &self.groups[g].found;
                (found.path.clone(), Some(found.lines[l].number))
            }
        }
    }

    /// Where the row picked is in the list: the first line's till one is picked.
    fn current(&self) -> Option<usize> {
        match &self.picked {
            Some((path, line)) => {
                let g = self
                    .groups
                    .binary_search_by(|g| g.found.path.as_str().cmp(path))
                    .ok()?;
                let row = match line {
                    Some(n) => Row::Line(
                        g,
                        self.groups[g]
                            .found
                            .lines
                            .binary_search_by_key(n, |l| l.number)
                            .ok()?,
                    ),
                    None => Row::File(g),
                };
                self.rows.iter().position(|r| *r == row)
            }
            None => self.rows.iter().position(|r| matches!(r, Row::Line(..))),
        }
    }

    fn pick(&mut self, at: usize, cx: &mut Context<Self>) {
        if let Some(&row) = self.rows.get(at) {
            self.picked = Some(self.key_of(row));
            cx.notify();
        }
    }

    fn step(&mut self, back: bool, cx: &mut Context<Self>) {
        let n = self.rows.len();
        if n == 0 {
            return;
        }
        let to = match self.current() {
            Some(at) if back => at.saturating_sub(1),
            Some(at) => (at + 1).min(n - 1),
            None => 0,
        };
        self.pick(to, cx);
        self.scroll.scroll_to_item(to, ScrollStrategy::Nearest);
    }

    /// Opens a line, or folds and unfolds a file's.
    fn open_row(&mut self, at: usize, cx: &mut Context<Self>) {
        match self.rows.get(at) {
            Some(&Row::File(g)) => self.fold(g, !self.groups[g].closed, cx),
            Some(&Row::Line(g, l)) => {
                let found = &self.groups[g].found;
                let line = &found.lines[l];
                let path = format!("{}/{}", self.root.trim_end_matches('/'), found.path);
                cx.emit(FindInEvent::Open {
                    path,
                    line: line.number,
                    cols: line.matches.first().map_or(0..0, |m| m.cols.clone()),
                });
            }
            None => {}
        }
    }

    /// Folds file `g`'s lines away, or shows them; a line picked there gives way to the file.
    fn fold(&mut self, g: usize, closed: bool, cx: &mut Context<Self>) {
        let Some(group) = self.groups.get_mut(g) else {
            return;
        };
        group.closed = closed;
        let path = group.found.path.clone();
        if closed {
            self.picked = Some((path, None));
        }
        self.list_rows();
        cx.notify();
    }

    fn fold_current(&mut self, closed: bool, cx: &mut Context<Self>) {
        let Some(&row) = self.current().and_then(|at| self.rows.get(at)) else {
            return;
        };
        let (Row::File(g) | Row::Line(g, _)) = row;
        self.fold(g, closed, cx);
    }

    /// The state line: what was found, and what wasn't looked in.
    fn state(&self) -> (String, bool) {
        let found = || {
            format!(
                "{} in {}",
                count(self.lines, "line"),
                count(self.groups.len(), "file")
            )
        };
        match &self.end {
            Some(Err(e)) => (e.clone(), true),
            Some(Ok(done)) => {
                let mut s = match self.lines {
                    0 => format!("No matches in {}.", count(done.files, "file")),
                    _ => format!("{}, of {} searched.", found(), count(done.files, "file")),
                };
                if done.full {
                    s = format!("Stopped at {}: there are more. Narrow the search.", found());
                }
                if done.limited {
                    s.push_str(" The folder has too many files to search them all.");
                }
                let skipped: Vec<String> = [
                    (done.big, "over 2 MB"),
                    (done.binary, "binary"),
                    (done.unreadable, "not readable"),
                    (done.cloud, "still in the cloud"),
                ]
                .into_iter()
                .filter(|(n, _)| *n > 0)
                .map(|(n, why)| format!("{} {why}", grouped(n)))
                .collect();
                if !skipped.is_empty() {
                    s.push_str(&format!(" Skipped: {}.", skipped.join(", ")));
                }
                if done.unread_folders > 0 {
                    s.push_str(&format!(
                        " {} couldn't be read.",
                        count(done.unread_folders, "folder")
                    ));
                }
                (s, false)
            }
            None if self.running.is_some() => match self.lines {
                0 => ("Searching…".into(), false),
                _ => (format!("Searching… {}", found()), false),
            },
            None if self.stopped => (format!("Stopped. {}.", found()), false),
            None => (String::new(), false),
        }
    }

    fn file_row(&self, at: usize, g: usize, on: bool, cx: &mut Context<Self>) -> gpui::AnyElement {
        let t = theme(cx);
        let group = &self.groups[g];
        let path = &group.found.path;
        let (dir, name) = path.rsplit_once('/').unwrap_or(("", path));
        let n = group.found.lines.len();
        let open = !group.closed;
        let unsaved = if group.found.unsaved {
            ", not saved"
        } else {
            ""
        };
        row(at, on, t)
            .named(
                gpui::Role::ListBoxOption,
                format!("{path}, {}{unsaved}", count(n, "line")),
            )
            .aria_expanded(open)
            .gap_1p5()
            .child(icon(if open { Icon::Down } else { Icon::Right }, t.muted))
            .child(
                div()
                    .flex_none()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(shown_name(name)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_xs()
                    .text_color(t.muted)
                    .child(shown_name(dir)),
            )
            .child(
                div()
                    .flex_none()
                    .text_xs()
                    .text_color(t.muted)
                    .child(format!("{}{unsaved}", grouped(n))),
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                window.focus(&this.focus, cx);
                this.pick(at, cx);
                this.open_row(at, cx);
            }))
            .into_any_element()
    }

    fn line_row(
        &self,
        at: usize,
        (g, l): (usize, usize),
        on: bool,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let t = theme(cx);
        let found = &self.groups[g].found;
        let line = &found.lines[l];
        let mark = HighlightStyle {
            background_color: Some(t.text_sel.into()),
            ..Default::default()
        };
        row(at, on, t)
            .named(
                gpui::Role::ListBoxOption,
                format!("{}, line {}: {}", found.path, line.number + 1, line.shown),
            )
            .aria_selected(on)
            .gap_2()
            .child(
                div()
                    .w(px(56.))
                    .flex_none()
                    .text_right()
                    .text_xs()
                    .text_color(t.subtle)
                    .child(format!("{}", line.number + 1)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_family(crate::theme::code_font(cx))
                    .child(
                        StyledText::new(line.shown.clone())
                            .with_highlights(line.marks.iter().map(|r| (r.clone(), mark))),
                    ),
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                window.focus(&this.focus, cx);
                this.pick(at, cx);
                this.open_row(at, cx);
            }))
            .into_any_element()
    }
}

/// What the search sends.
enum Step {
    File(Found),
    End(Result<Done, String>),
}

fn row(at: usize, on: bool, t: crate::theme::Theme) -> gpui::Stateful<gpui::Div> {
    div()
        .id(("found-row", at))
        .w_full()
        .h(px(size::row()))
        .px_3()
        .flex()
        .flex_row()
        .items_center()
        .when(on, |d| d.bg(t.selected))
        .when(!on, |d| d.hover(|s| s.bg(t.hover)))
}

/// A name can have a new line in it: shown as spaces.
fn shown_name(name: &str) -> String {
    name.replace(char::is_control, " ")
}

/// `n` with its thousands apart.
fn grouped(n: usize) -> String {
    crate::pane::grouped(n as u64)
}

fn count(n: usize, what: &str) -> String {
    let s = if n == 1 { "" } else { "s" };
    format!("{} {what}{s}", grouped(n))
}

impl Render for FindInView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let option = |id: &'static str,
                      glyph: &'static str,
                      label: &'static str,
                      on: bool,
                      flip: fn(&mut FindOpts),
                      cx: &mut Context<Self>| {
            toggle_button(
                id,
                glyph,
                label,
                on,
                t,
                cx.listener(move |this, _, _, cx| {
                    flip(&mut this.opts);
                    this.search_now(cx);
                }),
            )
            .into_any_element()
        };
        let case = option(
            "findin-case",
            "Aa",
            "Match case",
            self.opts.case,
            |o| o.case = !o.case,
            cx,
        );
        let word = option(
            "findin-word",
            "ab",
            "Match whole word",
            self.opts.word,
            |o| o.word = !o.word,
            cx,
        );
        let regex = option(
            "findin-regex",
            ".*",
            "Use regular expression",
            self.opts.regex,
            |o| o.regex = !o.regex,
            cx,
        );
        let boxed = |f: &Entity<TextField>, words: &'static str, window: &Window, cx: &App| {
            div()
                .id(words)
                .role(gpui::Role::Group)
                .aria_label(words)
                .flex_1()
                .min_w_0()
                .child(crate::widgets::field_box(f, window, cx))
        };
        let (state, bad) = self.state();
        let n = self.rows.len();
        let fields = vec![
            self.text.clone(),
            self.include.clone(),
            self.exclude.clone(),
        ];
        let top = div()
            .flex_none()
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .child(icon(Icon::Search, t.muted))
            .child(
                div()
                    .flex_none()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child("Find in folder"),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(t.muted)
                    .child(ferry_core::platform::shown_on("pc", &self.root)),
            )
            .child(icon_button(
                "findin-close",
                Icon::Close,
                "Close",
                true,
                t,
                cx.listener(|_, _, _, cx| cx.emit(FindInEvent::Close)),
            ));
        let ignored = self.ignored;
        let ask = crate::text_field::tab_between(
            div()
                .flex_none()
                .flex()
                .flex_col()
                .gap_1p5()
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_1()
                        .child(boxed(&self.text, "Find", window, cx))
                        .child(case)
                        .child(word)
                        .child(regex),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .gap_1p5()
                        .child(boxed(&self.include, "Names to look in", window, cx))
                        .child(boxed(&self.exclude, "Names to leave out", window, cx))
                        .child(
                            div()
                                .id("findin-ignored")
                                .toggle_named("Include ignored files", ignored)
                                .flex_none()
                                .h(px(size::CTL_SM))
                                .px_2()
                                .flex()
                                .items_center()
                                .rounded(size::r6())
                                .border_1()
                                .border_color(if ignored { t.accent } else { t.line_strong })
                                .when(ignored, |d| d.bg(t.selected))
                                .text_xs()
                                .cursor_pointer()
                                .child("Include ignored files")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.ignored = !this.ignored;
                                    this.search_now(cx);
                                })),
                        ),
                ),
            fields,
        );
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(t.bg)
            .key_context(CONTEXT)
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &Up, _, cx| this.step(true, cx)))
            .on_action(cx.listener(|this, _: &Down, _, cx| this.step(false, cx)))
            .on_action(cx.listener(|this, _: &OpenPicked, _, cx| {
                if let Some(at) = this.current() {
                    this.open_row(at, cx)
                }
            }))
            .on_action(cx.listener(|this, _: &Fold, _, cx| this.fold_current(true, cx)))
            .on_action(cx.listener(|this, _: &Unfold, _, cx| this.fold_current(false, cx)))
            .on_action(cx.listener(|this, _: &Back, _, cx| this.back(cx)))
            .child(
                div()
                    .flex_none()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .p_2()
                    .border_b_1()
                    .border_color(t.line)
                    .child(top)
                    .child(ask)
                    .child(
                        div()
                            .id("findin-state")
                            .when(!state.is_empty(), |d| {
                                d.named(gpui::Role::Status, state.clone())
                            })
                            .text_xs()
                            .text_color(if bad { t.danger } else { t.muted })
                            .child(SharedString::from(state)),
                    ),
            )
            .child(
                div()
                    .id("findin-matches")
                    .named(gpui::Role::ListBox, "Matches")
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .child(crate::scrollbar::uniform(
                        uniform_list(
                            "findin-rows",
                            n,
                            cx.processor(|this, range: Range<usize>, _, cx| {
                                let current = this.current();
                                range
                                    .filter_map(|i| {
                                        let on = current == Some(i);
                                        Some(match *this.rows.get(i)? {
                                            Row::File(g) => this.file_row(i, g, on, cx),
                                            Row::Line(g, l) => this.line_row(i, (g, l), on, cx),
                                        })
                                    })
                                    .collect::<Vec<_>>()
                            }),
                        )
                        .track_scroll(&self.scroll)
                        .flex_1()
                        .wheel_on_axis(),
                        Some(&self.scroll),
                    )),
            )
    }
}
