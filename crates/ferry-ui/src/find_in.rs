//! Find in folder: the lines under a folder of the computer's that have a text, grouped by file
//! as they're found. The search is ferry-core's (`find_in`), run off the UI thread; the window
//! opens the line asked for and hands over the tabs' texts not saved. With Replace shown, each
//! line is listed as it is and as it will be, to be ticked; the window asks and does the
//! replacing (`app/replace.rs`) with what `plan` hands it. PDFs, books, Word documents and
//! spreadsheets are searched only when asked for, and never replaced in.

use crate::icons::Icon;
use crate::scrollbar::WheelOnAxis;
use crate::text_field::{FieldEvent, TextField};
use crate::theme::{size, theme};
use crate::widgets::{
    Named as _, check_box, check_box_partly, icon, icon_button, toggle_button, word_button,
};
use ferry_core::find::FindOpts;
#[cfg(not(feature = "fsd"))]
use ferry_core::find_in;
use ferry_core::find_in::replace::Replace;
use ferry_core::find_in::{Ask, Done, Found, How, Place, Query, Unsaved};
use ferry_core::walk;
#[cfg(feature = "fsd")]
use fs_protocol::code::CodeState;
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
use std::time::{Duration, Instant};

actions!(
    find_in,
    [
        Up, Down, OpenPicked, Fold, Unfold, Back, Tick, MatchCase, WholeWord, Regex, KeepCase
    ]
);

/// The view, and its keys that work while no field has the keyboard.
const CONTEXT: &str = "FindInFolder";
const LIST: &str = "FindInFolder && !TextField";
/// How long typing rests before the folder is read.
const WAIT: Duration = Duration::from_millis(250);
/// A search that took this long offers to have the folder indexed.
#[cfg(feature = "fsd")]
const SLOW: Duration = Duration::from_secs(1);

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        crate::keys::key("up", Up, Some(CONTEXT), cx),
        crate::keys::key("down", Down, Some(CONTEXT), cx),
        crate::keys::key("enter", OpenPicked, Some(LIST), cx),
        crate::keys::key("left", Fold, Some(LIST), cx),
        crate::keys::key("right", Unfold, Some(LIST), cx),
        crate::keys::key("escape", Back, Some(LIST), cx),
        crate::keys::key("space", Tick, Some(LIST), cx),
        // As in the Editor's find bar.
        crate::keys::key("alt-secondary-c", MatchCase, Some(CONTEXT), cx),
        crate::keys::key("alt-secondary-w", WholeWord, Some(CONTEXT), cx),
        crate::keys::key("alt-secondary-r", Regex, Some(CONTEXT), cx),
        crate::keys::key("alt-secondary-p", KeepCase, Some(CONTEXT), cx),
    ]);
}

/// Where in a document a line was found, for its reader to find the same text and go there.
#[derive(Clone)]
pub struct Look {
    pub text: String,
    pub opts: FindOpts,
    pub place: Place,
    /// Which match there (`Found::before`).
    pub nth: usize,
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
    /// Opens the document `path` in the preview, at what was found.
    OpenDocument {
        path: String,
        look: Look,
    },
    /// Replace… was pressed: the window asks, then replaces what `plan` gives.
    Replace,
    /// "Index this folder" was pressed: have Ferry Service index the folder searched.
    #[cfg(feature = "fsd")]
    Index,
}

/// What Replace is asked to do: the lines ticked, as they were listed.
pub struct Plan {
    /// The folder searched, which the files' paths are from.
    pub root: String,
    pub ask: Ask,
    pub with: String,
    /// What's put in takes the case of each match.
    pub keep_case: bool,
    pub files: Vec<Found>,
    pub matches: usize,
    /// Lines listed and left unticked.
    pub unticked: usize,
    /// How the search ended; None when it was stopped before its end.
    pub done: Option<Done>,
}

/// A file's lines, and whether they're folded away.
struct Group {
    found: Found,
    closed: bool,
    /// For each line: whether Replace changes it. Never a document's.
    ticked: Vec<bool>,
}

#[derive(Clone, Copy, PartialEq)]
enum Row {
    File(usize),
    Line(usize, usize),
    /// That line as Replace would leave it, under it.
    After(usize, usize),
}

pub struct FindInView {
    /// The folder searched.
    root: String,
    /// The pane's Show hidden files.
    hidden: bool,
    text: Entity<TextField>,
    include: Entity<TextField>,
    exclude: Entity<TextField>,
    with: Entity<TextField>,
    /// Replace's field and ticks are shown.
    replace_on: bool,
    /// Replace keeps the case of each match.
    keep_case: bool,
    /// What the files listed were searched for.
    searched: Option<Ask>,
    /// `searched` and what's typed in `with`, while Replace is shown.
    replacer: Option<Replace>,
    /// A replacement is running: not another one meanwhile.
    busy: bool,
    opts: FindOpts,
    /// Files git or an `.ignore` file leaves out are searched too.
    ignored: bool,
    /// Documents are searched too.
    documents: bool,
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
    /// The last search was slow and the folder isn't indexed: offer to.
    #[cfg(feature = "fsd")]
    offer: bool,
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

/// What the walk lists: by git's rules and `.ignore` files, unless what they leave out is asked for.
fn options(hidden: bool, ignored: bool) -> walk::Options {
    walk::Options {
        hidden,
        ignore_rules: !ignored,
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
                f.set_bare();
                f.set_hint(hint.to_string());
                f
            })
        };
        let text = field("Text to find", cx);
        let include = field("Only these names, e.g. *.rs, src", cx);
        let exclude = field("Leave out, e.g. *.lock, docs/*.md", cx);
        let with = field("Replace with", cx);
        let subs = [&text, &include, &exclude, &with]
            .map(|f| cx.subscribe_in(f, window, Self::field_event))
            .into();
        Self {
            root,
            hidden,
            text,
            include,
            exclude,
            with,
            replace_on: false,
            keep_case: false,
            searched: None,
            replacer: None,
            busy: false,
            opts: FindOpts::default(),
            ignored: false,
            documents: false,
            groups: vec![],
            rows: vec![],
            picked: None,
            lines: 0,
            end: None,
            waiting: None,
            running: None,
            stopped: false,
            #[cfg(feature = "fsd")]
            offer: false,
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
        f: &Entity<TextField>,
        ev: &FieldEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // What takes the matches' place changes what's shown, not what's searched for.
        if *f == self.with {
            match ev {
                FieldEvent::Changed(_) => self.preview(cx),
                FieldEvent::Submit(_) => self.ask_replace(cx),
                FieldEvent::Cancel => self.back(cx),
            }
            return;
        }
        match ev {
            FieldEvent::Changed(_) => self.changed(cx),
            FieldEvent::Submit(_) => self.submit(cx),
            FieldEvent::Cancel => self.back(cx),
        }
    }

    /// Makes what the lines will be shown by, and lists them under the lines they are.
    fn preview(&mut self, cx: &mut Context<Self>) {
        let with = self.with.read(cx).text().to_string();
        self.replacer = self
            .searched
            .as_ref()
            .filter(|_| self.replace_on)
            .and_then(|ask| Replace::new(ask, &with).ok())
            .map(|r| r.keeping_case(self.keep_case));
        self.list_rows();
        cx.notify();
    }

    /// How the search ended, when Replace may be asked: None while it runs.
    fn ended(&self) -> Option<Option<Done>> {
        match &self.end {
            Some(Ok(done)) => Some(Some(*done)),
            None if self.stopped && self.running.is_none() && self.waiting.is_none() => Some(None),
            _ => None,
        }
    }

    /// The matches ticked, and in how many files: what Replace… would change now. None while
    /// the search runs, or with nothing ticked.
    fn to_replace(&self) -> Option<(usize, usize)> {
        self.ended()?;
        self.replacer.as_ref()?;
        let (mut matches, mut files) = (0, 0);
        for group in &self.groups {
            let of_file: usize = group
                .found
                .lines
                .iter()
                .zip(&group.ticked)
                .filter(|(_, on)| **on)
                .map(|(l, _)| l.matches.len())
                .sum();
            matches += of_file;
            files += usize::from(of_file > 0);
        }
        (files > 0).then_some((matches, files))
    }

    /// `to_replace` in full, for the window to do.
    pub fn plan(&self, cx: &App) -> Option<Plan> {
        let (matches, _) = self.to_replace()?;
        let (mut files, mut unticked) = (vec![], 0);
        for group in self.groups.iter().filter(|g| !g.found.document) {
            let found = &group.found;
            let lines: Vec<_> = found
                .lines
                .iter()
                .zip(&group.ticked)
                .filter(|(_, on)| **on)
                .map(|(l, _)| l.clone())
                .collect();
            unticked += found.lines.len() - lines.len();
            if !lines.is_empty() {
                files.push(Found {
                    path: found.path.clone(),
                    encoding: found.encoding,
                    stamp: found.stamp,
                    unsaved: found.unsaved,
                    document: false,
                    lines,
                });
            }
        }
        Some(Plan {
            root: self.root.clone(),
            ask: self.searched.clone()?,
            with: self.with.read(cx).text().to_string(),
            keep_case: self.keep_case,
            files,
            matches,
            unticked,
            done: self.ended()?,
        })
    }

    fn ask_replace(&mut self, cx: &mut Context<Self>) {
        if !self.busy && self.to_replace().is_some() {
            cx.emit(FindInEvent::Replace);
        }
    }

    /// Turns an option of the search on or off, and searches again.
    fn flip(&mut self, flip: fn(&mut FindOpts), cx: &mut Context<Self>) {
        flip(&mut self.opts);
        self.search_now(cx);
    }

    fn flip_keep_case(&mut self, cx: &mut Context<Self>) {
        if self.replace_on {
            self.keep_case = !self.keep_case;
            self.preview(cx);
        }
    }

    pub fn focus_list(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
    }

    /// Whether a replacement is running, during which no other is started.
    pub fn set_busy(&mut self, busy: bool, cx: &mut Context<Self>) {
        self.busy = busy;
        cx.notify();
    }

    /// Searches again if something is searched for: the files have changed.
    pub fn again(&mut self, cx: &mut Context<Self>) {
        self.search_now(cx);
    }

    /// Ticks or unticks line `l` of file `g`, or with no line all of them: all ticked, unless
    /// they all are.
    fn tick(&mut self, g: usize, l: Option<usize>, cx: &mut Context<Self>) {
        let Some(group) = self.groups.get_mut(g).filter(|g| !g.found.document) else {
            return;
        };
        match l {
            Some(l) => group.ticked[l] = !group.ticked[l],
            None => {
                let on = !group.ticked.iter().all(|&on| on);
                group.ticked.fill(on);
            }
        }
        cx.notify();
    }

    fn tick_current(&mut self, cx: &mut Context<Self>) {
        if !self.replace_on {
            return;
        }
        match self.current().and_then(|at| self.rows.get(at).copied()) {
            Some(Row::File(g)) => self.tick(g, None, cx),
            Some(Row::Line(g, l) | Row::After(g, l)) => self.tick(g, Some(l), cx),
            None => {}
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
            documents: self.documents,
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
        #[cfg(feature = "fsd")]
        {
            self.offer = false;
        }
        self.searched = None;
        self.replacer = None;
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
        self.searched = Some(ask);
        self.preview(cx);
        let stop = Arc::new(AtomicBool::new(false));
        let (root, how) = (self.root.clone(), options(self.hidden, self.ignored));
        let (tx, mut rx) = mpsc::unbounded();
        let stopped = stop.clone();
        #[cfg(feature = "fsd")]
        let api = crate::code_index::api(cx);
        cx.background_executor()
            .spawn(async move {
                let send = tx.clone();
                let emit = |found| {
                    let _ = send.unbounded_send(Step::File(found));
                };
                let started = Instant::now();
                #[cfg(feature = "fsd")]
                let done = api.search(&root, how, &unsaved, &query, &stopped, &emit);
                #[cfg(not(feature = "fsd"))]
                let done = find_in::in_folder(&root, how, &unsaved, &query, &stopped, &emit);
                let _ = tx.unbounded_send(Step::End(done, started.elapsed()));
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
                        ticked: vec![!found.document; found.lines.len()],
                        found,
                        closed: false,
                    };
                    self.groups.insert(at, group);
                }
                Step::End(done, took) => end = Some((done, took)),
            }
        }
        self.list_rows();
        if let Some((done, _took)) = end {
            #[cfg(feature = "fsd")]
            self.may_offer(&done, _took, cx);
            self.end = Some(done);
            self.running = None;
        }
        cx.notify();
    }

    /// After a slow search that read a folder nothing indexes, asks whether it could be.
    #[cfg(feature = "fsd")]
    fn may_offer(&mut self, done: &Result<Done, String>, took: Duration, cx: &mut Context<Self>) {
        let not_indexed = How::Read(CodeState::NotIndexed);
        if took < SLOW || !matches!(done, Ok(d) if d.how == not_indexed) {
            return;
        }
        let api = crate::code_index::api(cx);
        let root = self.root.clone();
        cx.spawn(async move |this, cx| {
            let of = cx.background_executor().spawn(async move { api.of(&root) });
            let of = of.await;
            let _ = this.update(cx, |this, cx| {
                // Another search may be under way by now.
                if matches!(&this.end, Some(Ok(d)) if d.how == not_indexed) {
                    this.offer = of.is_some_and(|of| of.folder.is_none());
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Takes the offer away: it was taken up.
    #[cfg(feature = "fsd")]
    pub fn offered(&mut self, cx: &mut Context<Self>) {
        self.offer = false;
        cx.notify();
    }

    /// Where the files came from, under the state line: nothing where no index was asked.
    fn how_line(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let Some(Ok(done)) = &self.end else {
            return None;
        };
        let words = match done.how {
            How::Indexed => "Indexed",
            How::Read(_) => "Reading files",
            How::Unasked | How::NoAnswer => return None,
        };
        let t = theme(cx);
        #[cfg(feature = "fsd")]
        let button = self.offer.then(|| {
            word_button(
                "findin-index",
                Some(Icon::Database),
                "Index this folder",
                false,
                t,
                cx.listener(|_, _, _, cx| cx.emit(FindInEvent::Index)),
            )
            .into_any_element()
        });
        #[cfg(not(feature = "fsd"))]
        let button: Option<gpui::AnyElement> = None;
        Some(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .id("findin-how")
                        .role(gpui::Role::Status)
                        .aria_label(words)
                        .text_xs()
                        .text_color(t.muted)
                        .child(words),
                )
                .children(button)
                .into_any_element(),
        )
    }

    fn list_rows(&mut self) {
        self.rows.clear();
        let after = self.replacer.is_some();
        for (g, group) in self.groups.iter().enumerate() {
            self.rows.push(Row::File(g));
            if !group.closed {
                for l in 0..group.found.lines.len() {
                    self.rows.push(Row::Line(g, l));
                    if after && !group.found.document {
                        self.rows.push(Row::After(g, l));
                    }
                }
            }
        }
    }

    fn key_of(&self, row: Row) -> (String, Option<usize>) {
        match row {
            Row::File(g) => (self.groups[g].found.path.clone(), None),
            Row::Line(g, l) | Row::After(g, l) => {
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
        // What a line becomes is part of it, not a row to stop at.
        let stops = |at: &usize| !matches!(self.rows[*at], Row::After(..));
        let to = match self.current() {
            Some(at) if back => (0..at).rev().find(stops).unwrap_or(at),
            Some(at) => (at + 1..n).find(stops).unwrap_or(at),
            None => 0,
        };
        self.pick(to, cx);
        self.scroll.scroll_to_item(to, ScrollStrategy::Nearest);
    }

    /// Opens a line, or folds and unfolds a file's.
    fn open_row(&mut self, at: usize, cx: &mut Context<Self>) {
        match self.rows.get(at) {
            Some(&Row::File(g)) => self.fold(g, !self.groups[g].closed, cx),
            Some(&Row::Line(g, l) | &Row::After(g, l)) => {
                let found = &self.groups[g].found;
                let line = &found.lines[l];
                let path = format!("{}/{}", self.root.trim_end_matches('/'), found.path);
                if let (Some(place), Some(ask)) = (&line.place, &self.searched) {
                    let look = Look {
                        text: ask.text.clone(),
                        opts: ask.opts,
                        place: place.clone(),
                        nth: found.before(l),
                    };
                    cx.emit(FindInEvent::OpenDocument { path, look });
                    return;
                }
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
        let (Row::File(g) | Row::Line(g, _) | Row::After(g, _)) = row;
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
                // With the index, only the files that could match were read.
                if done.how == How::Indexed {
                    s = match self.lines {
                        0 => "No matches.".into(),
                        _ => format!("{}.", found()),
                    };
                }
                if done.full {
                    s = format!("Stopped at {}: there are more. Narrow the search.", found());
                    if self.replace_on {
                        s.push_str(" Replace changes only those listed.");
                    }
                }
                if self.replace_on && self.groups.iter().any(|g| g.found.document) {
                    s.push_str(" Documents are only searched, not changed.");
                }
                if done.limited {
                    s.push_str(" The folder has too many files to search them all.");
                }
                let big = if self.documents {
                    "too big"
                } else {
                    "over 2 MB"
                };
                let skipped: Vec<String> = [
                    (done.big, big),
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
                if done.partly > 0 {
                    let of = count(done.partly, "document");
                    s.push_str(&format!(" {of} searched only in part."));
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
            .when(self.replace_on && group.found.document, |d| {
                d.child(no_tick())
            })
            .when(self.replace_on && !group.found.document, |d| {
                let all = group.ticked.iter().all(|&on| on);
                let some = group.ticked.iter().any(|&on| on);
                d.child(
                    div()
                        .id(("found-file-tick", at))
                        .debug_selector(move || format!("found-tick-{at}"))
                        .check_named(format!("Replace in {path}"), all)
                        .flex_none()
                        .child(if some && !all {
                            check_box_partly(t).into_any_element()
                        } else {
                            check_box(all, t).into_any_element()
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.tick(g, None, cx);
                        })),
                )
            })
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
        // Replacing: what goes is struck through, as what comes is marked below it.
        let mark = if self.replacer.is_some() && !found.document {
            gone(t)
        } else {
            marked(t)
        };
        let ticked = self.groups[g].ticked[l];
        let (number, words) = match &line.place {
            Some(place) => (place.short(), place.words()),
            None => {
                let n = line.number + 1;
                (n.to_string(), format!("line {n}"))
            }
        };
        let part = line.place.as_ref().and_then(Place::name);
        let part = part.filter(|name| !name.is_empty()).map(shown_name);
        row(at, on, t)
            .named(
                gpui::Role::ListBoxOption,
                format!("{}, {words}: {}", found.path, line.shown),
            )
            .aria_selected(on)
            .gap_2()
            .when(self.replace_on && found.document, |d| d.child(no_tick()))
            .when(self.replace_on && !found.document, |d| {
                d.child(
                    div()
                        .id(("found-line-tick", at))
                        .debug_selector(move || format!("found-tick-{at}"))
                        .check_named(
                            format!("Replace in {}, line {}", found.path, line.number + 1),
                            ticked,
                        )
                        .flex_none()
                        .child(check_box(ticked, t))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.tick(g, Some(l), cx);
                        })),
                )
            })
            .child(
                div()
                    .w(px(56.))
                    .flex_none()
                    .text_right()
                    .text_xs()
                    .text_color(t.subtle)
                    .child(number),
            )
            .children(part.map(|name| {
                div()
                    .flex_none()
                    .max_w(px(160.))
                    .truncate()
                    .text_xs()
                    .text_color(t.muted)
                    .child(name)
            }))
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

impl FindInView {
    /// Line `l` of file `g` as Replace would leave it, under the line as it is.
    fn after_row(
        &self,
        at: usize,
        (g, l): (usize, usize),
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let t = theme(cx);
        let found = &self.groups[g].found;
        let line = &found.lines[l];
        let ticked = self.groups[g].ticked[l];
        let (text, marks) = match &self.replacer {
            Some(r) if ticked => r.preview(line),
            _ => ("Left as it is".to_string(), vec![]),
        };
        let words = format!("{}, line {} becomes: {text}", found.path, line.number + 1);
        row(at, false, t)
            .named(gpui::Role::ListBoxOption, words)
            .gap_2()
            // Under the line's text: past the tick box and the number.
            .child(div().w(px(16.)).flex_none())
            .child(
                div()
                    .w(px(56.))
                    .flex_none()
                    .text_right()
                    .text_xs()
                    .text_color(t.subtle)
                    .child("→"),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_family(crate::theme::code_font(cx))
                    .when(!ticked, |d| d.text_color(t.subtle))
                    .child(
                        StyledText::new(text)
                            .with_highlights(marks.into_iter().map(|r| (r, marked(t)))),
                    ),
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                window.focus(&this.focus, cx);
                this.open_row(at, cx);
            }))
            .into_any_element()
    }
}

fn marked(t: crate::theme::Theme) -> HighlightStyle {
    HighlightStyle {
        background_color: Some(t.text_sel.into()),
        ..Default::default()
    }
}

fn gone(t: crate::theme::Theme) -> HighlightStyle {
    let mut back = t.danger;
    back.a = 0.25;
    HighlightStyle {
        background_color: Some(back.into()),
        strikethrough: Some(gpui::StrikethroughStyle {
            thickness: px(1.),
            color: Some(t.danger.into()),
        }),
        ..Default::default()
    }
}

/// What the search sends.
enum Step {
    File(Found),
    End(Result<Done, String>, Duration),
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

/// Room as wide as a tick box, in a row that has none.
fn no_tick() -> gpui::Div {
    div().w(px(16.)).flex_none()
}

/// A name can have a new line in it: shown as spaces.
fn shown_name(name: &str) -> String {
    name.replace(char::is_control, " ")
}

/// `n` with its thousands apart.
pub(crate) fn grouped(n: usize) -> String {
    crate::pane::grouped(n as u64)
}

pub(crate) fn matches(n: usize) -> String {
    let es = if n == 1 { "" } else { "es" };
    format!("{} match{es}", grouped(n))
}

pub(crate) fn count(n: usize, what: &str) -> String {
    let s = if n == 1 { "" } else { "s" };
    format!("{} {what}{s}", grouped(n))
}

impl Render for FindInView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let k = crate::pane::keys;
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
                cx.listener(move |this, _, _, cx| this.flip(flip, cx)),
            )
            .into_any_element()
        };
        let case = option(
            "findin-case",
            "Aa",
            k("Match case (⌥⌘C)", "Match case (Ctrl+Alt+C)"),
            self.opts.case,
            |o| o.case = !o.case,
            cx,
        );
        let word = option(
            "findin-word",
            "ab",
            k("Match whole word (⌥⌘W)", "Match whole word (Ctrl+Alt+W)"),
            self.opts.word,
            |o| o.word = !o.word,
            cx,
        );
        let regex = option(
            "findin-regex",
            ".*",
            k(
                "Use regular expression (⌥⌘R)",
                "Use regular expression (Ctrl+Alt+R)",
            ),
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
        let replace_on = self.replace_on;
        let mut fields = vec![self.text.clone()];
        fields.extend(replace_on.then(|| self.with.clone()));
        fields.extend([self.include.clone(), self.exclude.clone()]);
        let show_replace = toggle_button(
            "findin-replace",
            "⇄",
            "Replace",
            replace_on,
            t,
            cx.listener(|this, _, window, cx| {
                this.replace_on = !this.replace_on;
                if this.replace_on {
                    window.focus(&this.with.focus_handle(cx), cx);
                } else {
                    this.focus_text(window, cx);
                }
                this.preview(cx);
            }),
        );
        let replace_row = replace_on.then(|| {
            let ticked = self.to_replace().filter(|_| !self.busy);
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap_1p5()
                .child(boxed(&self.with, "Replace with", window, cx))
                .child(toggle_button(
                    "findin-keep",
                    "AB",
                    k(
                        "Preserve case: Foo becomes Bar, FOO becomes BAR (⌥⌘P)",
                        "Preserve case: Foo becomes Bar, FOO becomes BAR (Ctrl+Alt+P)",
                    ),
                    self.keep_case,
                    t,
                    cx.listener(|this, _, _, cx| this.flip_keep_case(cx)),
                ))
                .when_some(ticked, |d, (n, files)| {
                    let label = format!("Replace {} in {}…", matches(n), count(files, "file"));
                    d.child(word_button(
                        "findin-do-replace",
                        None,
                        label,
                        false,
                        t,
                        cx.listener(|this, _, _, cx| this.ask_replace(cx)),
                    ))
                })
        });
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
        // What else is searched, besides the project's own text files.
        let more = |id: &'static str, words: &'static str, on: bool| {
            div()
                .id(id)
                .debug_selector(move || id.into())
                .toggle_named(words, on)
                .flex_none()
                .h(px(size::CTL_SM))
                .px_2()
                .flex()
                .items_center()
                .rounded(size::r6())
                .border_1()
                .border_color(if on { t.accent } else { t.line_strong })
                .when(on, |d| d.bg(t.selected))
                .text_xs()
                .cursor_pointer()
                .child(words)
        };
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
                        .child(regex)
                        .child(
                            div()
                                .debug_selector(|| "findin-replace".into())
                                .child(show_replace),
                        ),
                )
                .children(replace_row)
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
                            more("findin-ignored", "Include ignored files", self.ignored).on_click(
                                cx.listener(|this, _, _, cx| {
                                    this.ignored = !this.ignored;
                                    this.search_now(cx);
                                }),
                            ),
                        )
                        .child(
                            more("findin-documents", "Include documents", self.documents)
                                .tooltip(|_, cx| {
                                    crate::widgets::Tip::view(
                                        "Look in PDF, EPUB, Word and Excel files too: slower"
                                            .into(),
                                        cx,
                                    )
                                })
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.documents = !this.documents;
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
            .on_action(cx.listener(|this, _: &Tick, _, cx| this.tick_current(cx)))
            .on_action(
                cx.listener(|this, _: &MatchCase, _, cx| this.flip(|o| o.case = !o.case, cx)),
            )
            .on_action(
                cx.listener(|this, _: &WholeWord, _, cx| this.flip(|o| o.word = !o.word, cx)),
            )
            .on_action(cx.listener(|this, _: &Regex, _, cx| this.flip(|o| o.regex = !o.regex, cx)))
            .on_action(cx.listener(|this, _: &KeepCase, _, cx| this.flip_keep_case(cx)))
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
                    )
                    .children(self.how_line(cx)),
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
                                            Row::After(g, l) => this.after_row(i, (g, l), cx),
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
