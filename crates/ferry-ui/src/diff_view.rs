//! Changes drawn line by line: a patch file in the preview, or a save of the editor's Timeline
//! against the text now. Unified (lines gone, then those added) or side by side, with the words
//! changed in a line marked; Previous and Next change (F7, ⇧F7) and, for a patch of several
//! files, a list of them, Previous and Next file (⌥↑, ⌥↓) and each file folded away by its
//! heading. The rows come from `ferry_core::diff`. Code is coloured as in the editor
//! (`paint`), Find (⌘F) searches every line (`find`), and a patch file is checked against the
//! folder it applies to, shown whole, and applied or taken out there (`source`).

mod find;
mod paint;
mod select;
mod source;

pub fn bind_keys(cx: &mut App) {
    find::bind_keys(cx);
    select::bind_keys(cx);
}

use crate::icons::Icon;
use crate::scrollbar::Scrollbars;
use crate::theme::{Theme, theme};
use crate::widgets::{icon, icon_button, icon_toggle};
use ferry_core::diff::patch::{FilePatch, Patch, Status};
use ferry_core::diff::sides::{self, Side};
use ferry_core::diff::{Diff, Kind, Row};
use gpui::{
    App, Context, EventEmitter, FocusHandle, Focusable, KeyDownEvent, ScrollStrategy, SharedString,
    UniformListScrollHandle, Window, div, prelude::*, px, uniform_list,
};
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::rc::Rc;

/// One file's changes, ready to draw: its rows, side by side too, the words changed in them,
/// and where each run of changes starts.
pub struct DocFile {
    pub name: String,
    pub status: Status,
    pub added: usize,
    pub gone: usize,
    rows: Vec<Row>,
    sides: Vec<Side>,
    words: HashMap<usize, Vec<Range<usize>>>,
    starts: HashSet<usize>,
    /// Each line's code colours, by row.
    syntax: HashMap<usize, Vec<(Range<usize>, u8)>>,
}

impl DocFile {
    fn of(name: String, status: Status, rows: Vec<Row>, added: usize, gone: usize) -> Self {
        DocFile {
            sides: sides::side_by_side(&rows),
            words: sides::changed_words(&rows),
            starts: sides::change_starts(&rows).into_iter().collect(),
            syntax: paint::syntax(&name, &rows),
            name,
            status,
            added,
            gone,
            rows,
        }
    }
}

/// What a diff view shows: the words before the changes (a commit's message) and the files.
/// Made away from the UI thread (`of_patch`, `of_diff`): marking words takes a while.
pub struct DiffDoc {
    intro: Vec<String>,
    files: Vec<DocFile>,
    /// Each file has a heading: a patch's do, a single comparison's doesn't.
    headings: bool,
}

impl DiffDoc {
    pub fn of_patch(p: Patch) -> Self {
        DiffDoc {
            intro: p.intro,
            files: p
                .files
                .into_iter()
                .map(|f: FilePatch| DocFile::of(f.name, f.status, f.rows, f.added, f.gone))
                .collect(),
            headings: true,
        }
    }

    fn of_files(intro: Vec<String>, files: Vec<DocFile>, headings: bool) -> Self {
        DiffDoc {
            intro,
            files,
            headings,
        }
    }

    pub fn of_diff(name: &str, d: Diff) -> Self {
        DiffDoc {
            intro: vec![],
            files: vec![DocFile::of(
                name.into(),
                Status::Changed,
                d.rows,
                d.added,
                d.gone,
            )],
            headings: false,
        }
    }

    pub fn added(&self) -> usize {
        self.files.iter().map(|f| f.added).sum()
    }
    pub fn gone(&self) -> usize {
        self.files.iter().map(|f| f.gone).sum()
    }
}

/// Each row's height.
const ROW: f32 = 20.;

/// A row of the list as drawn.
#[derive(Clone, Copy)]
enum Item {
    Intro(usize),
    File(usize),
    /// A file's row, unified.
    Row(usize, usize),
    /// A file's row side by side.
    Side(usize, Side),
}

pub enum DiffEvent {
    /// Unified or side by side was picked: kept with the settings.
    Prefs,
    /// Show as text was clicked (a patch file).
    AsText,
    /// Close was clicked.
    Close,
    /// A file the patch changes is to be opened: its path.
    Open(String),
    /// Files were changed (the patch put in or taken out).
    Changed,
}

pub struct DiffView {
    /// What's shown: the changes as given, or (a patch's) the files whole.
    doc: Rc<DiffDoc>,
    hunks: Rc<DiffDoc>,
    focus: FocusHandle,
    scroll: UniformListScrollHandle,
    /// Files folded away under their heading.
    folded: HashSet<usize>,
    /// The file list beside the changes, for a patch of several files.
    list_shown: bool,
    /// The rows as drawn, where each run of changes starts among them, and each file's heading.
    items: Rc<Vec<Item>>,
    changes: Vec<usize>,
    heads: Vec<usize>,
    /// The file Next or Previous file went to, and its heading's row.
    went: Option<(usize, usize)>,
    /// The change gone to last (an index in `changes`), for "3 of 12".
    at: Option<usize>,
    split: bool,
    /// Each line's item, by (file, row): where Find goes.
    row_item: HashMap<(usize, usize), usize>,
    find: find::Find,
    /// The keys go back to the view once drawn (the find bar closed).
    refocus: bool,
    source: Option<source::Source>,
    /// Buttons for Show as text (a patch file) and Close (two files compared).
    as_text: bool,
    closable: bool,
    /// The file chooser's list, open where it was clicked.
    file_menu: Option<gpui::Point<gpui::Pixels>>,
    /// The text selected, whether the mouse is selecting, and where each line is on screen.
    sel: Option<select::Sel>,
    selecting: bool,
    spots: select::Spots,
}

impl EventEmitter<DiffEvent> for DiffView {}

impl Focusable for DiffView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

/// A colour faint enough to lay text over.
fn tint(c: gpui::Rgba, a: f32) -> gpui::Rgba {
    gpui::Rgba { a, ..c }
}

/// A status as one letter and its colour.
fn badge(s: &Status, t: Theme) -> (&'static str, gpui::Rgba, String) {
    match s {
        Status::Changed => ("M", t.warn, "Changed".into()),
        Status::Added => ("A", t.ok, "Added".into()),
        Status::Deleted => ("D", t.danger, "Deleted".into()),
        Status::Renamed(from) => ("R", t.accent, format!("Renamed from {from}")),
        Status::Binary => ("B", t.muted, "A binary file".into()),
    }
}

impl DiffView {
    pub fn new(doc: DiffDoc, cx: &mut Context<Self>) -> Self {
        let split = crate::settings::prefs(cx).diff_split;
        let list_shown = doc.files.len() > 1;
        let doc = Rc::new(doc);
        let mut v = DiffView {
            hunks: doc.clone(),
            doc,
            focus: cx.focus_handle(),
            scroll: UniformListScrollHandle::new(),
            folded: HashSet::new(),
            list_shown,
            items: Rc::new(vec![]),
            changes: vec![],
            heads: vec![],
            went: None,
            at: None,
            split,
            row_item: HashMap::new(),
            find: find::Find::new(cx),
            refocus: false,
            source: None,
            as_text: false,
            closable: false,
            file_menu: None,
            sel: None,
            selecting: false,
            spots: Rc::default(),
        };
        v.lay_out();
        v
    }

    /// With a Show as text button.
    pub fn with_as_text(mut self) -> Self {
        self.as_text = true;
        self
    }

    /// With a Close button.
    pub fn closable(mut self) -> Self {
        self.closable = true;
        self
    }

    /// The rows as drawn, from the files, how they're shown, and which are folded.
    fn lay_out(&mut self) {
        let mut items = vec![];
        let (mut changes, mut heads) = (vec![], vec![]);
        let mut row_item = HashMap::new();
        items.extend((0..self.doc.intro.len()).map(Item::Intro));
        for (f, file) in self.doc.files.iter().enumerate() {
            if self.doc.headings {
                heads.push(items.len());
                items.push(Item::File(f));
            } else {
                heads.push(items.len());
            }
            if self.folded.contains(&f) {
                continue;
            }
            if self.split {
                for s in &file.sides {
                    let start = match *s {
                        Side::Pair(l, r) => {
                            [l, r].iter().flatten().any(|i| file.starts.contains(i))
                        }
                        Side::Across(_) => false,
                    };
                    // A run that's gone and added starts once, on its first row.
                    if start && !changes.last().is_some_and(|&c| c + 1 == items.len()) {
                        changes.push(items.len());
                    }
                    match *s {
                        Side::Pair(l, r) => {
                            for i in [l, r].into_iter().flatten() {
                                row_item.insert((f, i), items.len());
                            }
                        }
                        Side::Across(r) => {
                            row_item.insert((f, r), items.len());
                        }
                    }
                    items.push(Item::Side(f, *s));
                }
            } else {
                for i in 0..file.rows.len() {
                    if file.starts.contains(&i) {
                        changes.push(items.len());
                    }
                    row_item.insert((f, i), items.len());
                    items.push(Item::Row(f, i));
                }
            }
        }
        self.items = Rc::new(items);
        self.changes = changes;
        self.heads = heads;
        self.row_item = row_item;
        self.at = None;
        // The items are others now: a selection's places would be wrong.
        self.sel = None;
        self.selecting = false;
    }

    fn set_split(&mut self, split: bool, cx: &mut Context<Self>) {
        if self.split == split {
            return;
        }
        // The file at the top stays there.
        let file = self.file_at(self.top());
        self.split = split;
        self.lay_out();
        if let Some(&h) = file.and_then(|f| self.heads.get(f)) {
            self.scroll.scroll_to_item_strict(h, ScrollStrategy::Top);
        }
        let mut p = crate::settings::prefs(cx);
        p.diff_split = split;
        cx.set_global(p);
        cx.emit(DiffEvent::Prefs);
        cx.notify();
    }

    /// The row at the top of the list (rows are all `ROW` high).
    fn top(&self) -> usize {
        let y = -self.scroll.0.borrow().base_handle.offset().y;
        (y / px(ROW)).max(0.) as usize
    }

    /// The file the item `i` belongs to.
    fn file_at(&self, i: usize) -> Option<usize> {
        match self.items.get(i)? {
            Item::Intro(_) => (!self.doc.files.is_empty()).then_some(0),
            Item::File(f) | Item::Row(f, _) | Item::Side(f, _) => Some(*f),
        }
    }

    /// Goes to the next (or, with `back`, the previous) run of changes.
    fn step_change(&mut self, back: bool, cx: &mut Context<Self>) {
        if self.changes.is_empty() {
            return;
        }
        let top = self.top();
        let next = match (self.at, back) {
            (Some(a), false) => (a + 1).min(self.changes.len() - 1),
            (Some(a), true) => a.saturating_sub(1),
            (None, false) => self
                .changes
                .iter()
                .position(|&c| c >= top)
                .unwrap_or(self.changes.len() - 1),
            (None, true) => self.changes.iter().rposition(|&c| c < top).unwrap_or(0),
        };
        self.at = Some(next);
        self.scroll
            .scroll_to_item(self.changes[next], ScrollStrategy::Center);
        cx.notify();
    }

    /// Goes to the next (or previous) file's heading.
    fn step_file(&mut self, back: bool, cx: &mut Context<Self>) {
        let top = self.top();
        // The last files can't come to the top (the list ends first): the one gone to is
        // counted from, while the list hasn't moved since.
        let now = match self.went {
            Some((f, h)) if top <= h && self.file_at(top).is_some_and(|t| t <= f) => Some(f),
            _ => self.file_at(top),
        };
        let Some(now) = now else {
            return;
        };
        let to = if back {
            now.saturating_sub(1)
        } else {
            (now + 1).min(self.heads.len().saturating_sub(1))
        };
        self.go_file(to, cx);
    }

    fn go_file(&mut self, f: usize, cx: &mut Context<Self>) {
        if let Some(&h) = self.heads.get(f) {
            // Strict: a heading already in view is brought to the top too.
            self.scroll.scroll_to_item_strict(h, ScrollStrategy::Top);
            self.at = None;
            self.went = Some((f, h));
            cx.notify();
        }
    }

    fn toggle_fold(&mut self, f: usize, cx: &mut Context<Self>) {
        if !self.folded.remove(&f) {
            self.folded.insert(f);
        }
        self.lay_out();
        if let Some(&h) = self.heads.get(f) {
            self.scroll.scroll_to_item(h, ScrollStrategy::Top);
        }
        cx.notify();
    }

    /// The heading kept over the top of the list: the file whose lines are there, when its own
    /// heading has scrolled out of view.
    fn sticky(&self) -> Option<usize> {
        let top = self.top();
        let f = self.file_at(top)?;
        (*self.heads.get(f)? < top).then_some(f)
    }

    fn fold_all(&mut self, fold: bool, cx: &mut Context<Self>) {
        self.folded = if fold {
            (0..self.doc.files.len()).collect()
        } else {
            HashSet::new()
        };
        self.lay_out();
        cx.notify();
    }

    fn key(&mut self, ev: &KeyDownEvent, cx: &mut Context<Self>) {
        let k = &ev.keystroke;
        let m = &k.modifiers;
        match k.key.as_str() {
            "f7" => self.step_change(m.shift, cx),
            "down" if m.alt => self.step_file(false, cx),
            "up" if m.alt => self.step_file(true, cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    fn bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let files = self.doc.files.len();
        let (added, gone) = (self.doc.added(), self.doc.gone());
        let changes = self.changes.len();
        let place = match self.at {
            Some(a) => format!("Change {} of {changes}", a + 1),
            None if changes == 0 => "No changes".into(),
            None => format!("{changes} change{}", if changes == 1 { "" } else { "s" }),
        };
        let mode = |id: &'static str, i: Icon, label: &'static str, on: bool, split: bool| {
            icon_toggle(
                id,
                i,
                label,
                on,
                t,
                cx.listener(move |this, _, _, cx| this.set_split(split, cx)),
            )
        };
        div()
            .flex_none()
            .flex()
            .flex_row()
            .items_center()
            .gap_1()
            .px_2()
            .h(px(34.))
            .border_b_1()
            .border_color(t.line)
            .when(files > 1, |d| {
                d.child(icon_toggle(
                    "diff-list",
                    Icon::Sidebar,
                    "Show the files",
                    self.list_shown,
                    t,
                    cx.listener(|this, _, _, cx| {
                        this.list_shown = !this.list_shown;
                        cx.notify();
                    }),
                ))
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_xs()
                    .text_color(t.muted)
                    .child(if files > 1 || self.doc.headings {
                        format!(
                            "{files} file{}  +{added}  −{gone}  ·  {place}",
                            if files == 1 { "" } else { "s" }
                        )
                    } else {
                        format!("+{added}  −{gone}  ·  {place}")
                    }),
            )
            .child(icon_button(
                "diff-prev",
                Icon::Up,
                "Previous change (⇧F7)",
                changes > 0,
                t,
                cx.listener(|this, _, _, cx| this.step_change(true, cx)),
            ))
            .child(icon_button(
                "diff-next",
                Icon::Down,
                "Next change (F7)",
                changes > 0,
                t,
                cx.listener(|this, _, _, cx| this.step_change(false, cx)),
            ))
            .when(files > 1, |d| {
                d.child(icon_button(
                    "diff-prev-file",
                    Icon::ToPrevPart,
                    "Previous file (⌥↑)",
                    true,
                    t,
                    cx.listener(|this, _, _, cx| this.step_file(true, cx)),
                ))
                .child(icon_button(
                    "diff-next-file",
                    Icon::ToNextPart,
                    "Next file (⌥↓)",
                    true,
                    t,
                    cx.listener(|this, _, _, cx| this.step_file(false, cx)),
                ))
                .child(icon_button(
                    "diff-fold",
                    Icon::Down,
                    if self.folded.len() == files {
                        "Unfold every file"
                    } else {
                        "Fold every file"
                    },
                    true,
                    t,
                    cx.listener(move |this, _, _, cx| {
                        let all = this.folded.len() == files;
                        this.fold_all(!all, cx)
                    }),
                ))
            })
            .child(div().w(px(6.)))
            .child(mode(
                "diff-unified",
                Icon::List,
                "Unified",
                !self.split,
                false,
            ))
            .child(mode(
                "diff-split",
                Icon::Split,
                "Side by side",
                self.split,
                true,
            ))
            .child(icon_toggle(
                "diff-find",
                Icon::Search,
                "Find (⌘F)",
                self.find.on,
                t,
                cx.listener(|this, _, window, cx| {
                    if this.find.on {
                        this.close_find(cx);
                    } else {
                        this.open_find(&find::FindInDiff, window, cx);
                    }
                }),
            ))
            .when(self.as_text, |d| {
                d.child(icon_button(
                    "diff-as-text",
                    Icon::FileText,
                    "Show as text",
                    true,
                    t,
                    cx.listener(|_, _, _, cx| cx.emit(DiffEvent::AsText)),
                ))
            })
            .when(self.closable, |d| {
                d.child(icon_button(
                    "diff-close",
                    Icon::Close,
                    "Close the comparison",
                    true,
                    t,
                    cx.listener(|_, _, _, cx| cx.emit(DiffEvent::Close)),
                ))
            })
    }

    /// The list of files beside the changes.
    fn file_list(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        // Rows are all as high, so only those in view are built: a line for the folder when any
        // file is in one.
        let folders = self.doc.files.iter().any(|f| f.name.contains('/'));
        let high = if folders { 2.9 } else { 1.7 };
        uniform_list(
            "diff-files",
            self.doc.files.len(),
            cx.processor(move |this, range: Range<usize>, _, cx| {
                let now = this.file_at(this.top());
                range
                    .filter_map(|f| this.file_row(f, now == Some(f), high, cx))
                    .collect()
            }),
        )
        .w(px(220.))
        .flex_none()
        .border_r_1()
        .border_color(t.line)
        .bg(t.side)
        .p_1()
        .scrollbars()
    }

    /// File `f`'s row in the list, `high` rems high; `now`: it's the one at the top.
    fn file_row(
        &self,
        f: usize,
        now: bool,
        high: f32,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let t = theme(cx);
        let file = self.doc.files.get(f)?;
        let (letter, colour, what) = badge(&file.status, t);
        let (dir, base) = match file.name.rsplit_once('/') {
            Some((d, b)) => (d.to_string(), b.to_string()),
            None => (String::new(), file.name.clone()),
        };
        let state = self
            .source
            .as_ref()
            .and_then(|s| s.states.as_ref()?.get(f))
            .map(|s| source::state_mark(s, t));
        let tip: SharedString = match &state {
            Some((_, _, how)) => format!("{}\n{what}\n{how}", file.name),
            None => format!("{}\n{what}", file.name),
        }
        .into();
        let row = div()
            .id(("diff-file", f))
            .debug_selector(move || format!("diff-file-{f}"))
            .w_full()
            .h(gpui::rems(high))
            .px_2()
            .rounded(crate::theme::size::r6())
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .text_sm()
            .cursor_pointer()
            .when(now, |d| d.bg(t.selected))
            .hover(|s| s.bg(t.hover))
            .tooltip(move |_, cx| crate::widgets::Tip::view(tip.clone(), cx))
            .on_click(cx.listener(move |this, _, _, cx| this.go_file(f, cx)))
            .child(div().w(px(12.)).text_xs().text_color(colour).child(letter))
            .when_some(state, |d, (mark, c, _)| {
                d.child(div().w(px(12.)).text_xs().text_color(c).child(mark))
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(div().truncate().child(base))
                    .when(!dir.is_empty(), |d| {
                        d.child(div().truncate().text_xs().text_color(t.subtle).child(dir))
                    }),
            )
            .child(
                div()
                    .flex_none()
                    .text_xs()
                    .flex()
                    .gap_1()
                    .when(file.added > 0, |d| {
                        d.child(div().text_color(t.ok).child(format!("+{}", file.added)))
                    })
                    .when(file.gone > 0, |d| {
                        d.child(div().text_color(t.danger).child(format!("−{}", file.gone)))
                    }),
            );
        Some(row.into_any_element())
    }
}

/// A line's number column.
fn number(n: Option<usize>, w: gpui::Pixels, t: Theme) -> gpui::Div {
    div()
        .w(w)
        .flex_none()
        .pr_2()
        .text_right()
        .text_color(t.subtle)
        .child(n.map(|n| n.to_string()).unwrap_or_default())
}

/// What a file's lines are drawn with.
struct Draw<'a> {
    file: &'a DocFile,
    f: usize,
    hits: &'a [find::Hit],
    cur: Option<usize>,
    num_w: gpui::Pixels,
    t: Theme,
    sel: Option<select::Sel>,
    spots: &'a select::Spots,
}

/// `text` drawn, with where it is on screen kept for the mouse (item `i`, `side`).
fn spot(
    text: gpui::StyledText,
    i: usize,
    side: select::SideNo,
    spots: &select::Spots,
) -> gpui::AnyElement {
    let layout = text.layout().clone();
    let spots = spots.clone();
    div()
        .relative()
        .cursor_text()
        .child(text)
        .child(
            gpui::canvas(
                move |b, _, _| {
                    spots.borrow_mut().insert((i, side), (b, layout));
                },
                |_, _, _, _| {},
            )
            .absolute()
            .size_full(),
        )
        .into_any_element()
}

impl Draw<'_> {
    /// Row `r`'s text (item `i`'s, on `side`), coloured, its changed words marked in `strong`,
    /// its matches and what's selected marked.
    fn text(
        &self,
        r: usize,
        text: &str,
        strong: gpui::Rgba,
        i: usize,
        side: select::SideNo,
    ) -> gpui::AnyElement {
        let (first, on) = find::Find::on_row(self.hits, self.f, r);
        let found: Vec<(Range<usize>, bool)> = on
            .iter()
            .enumerate()
            .map(|(k, h)| (h.2.clone(), self.cur == Some(first + k)))
            .collect();
        let chosen = self.sel.and_then(|s| s.range(i, side, text.len()));
        let styled = paint::styled(
            text,
            paint::Looks {
                syntax: self.file.syntax.get(&r).map(Vec::as_slice),
                words: self.file.words.get(&r).map(Vec::as_slice),
                found: &found,
                strong,
                chosen,
            },
            &self.t,
        );
        spot(styled, i, side, self.spots)
    }
}

/// A line's sign, background and the colour its changed words are marked in.
fn look(kind: &Kind, t: Theme) -> (&'static str, Option<gpui::Rgba>, gpui::Rgba) {
    match kind {
        Kind::Same => (" ", None, t.hover),
        Kind::Gone => ("−", Some(tint(t.danger, 0.12)), tint(t.danger, 0.35)),
        Kind::Added => ("+", Some(tint(t.ok, 0.12)), tint(t.ok, 0.35)),
    }
}

/// One side's line: its number, its sign and its text, in its colour.
fn half(d: &Draw, row: Option<usize>, old_side: bool, i: usize) -> gpui::Div {
    let t = d.t;
    let base = div()
        .flex_1()
        .min_w_0()
        .h_full()
        .flex()
        .flex_row()
        .items_center()
        .font_family(crate::theme::MONO);
    let (
        Some(r),
        Some(Row::Line {
            kind,
            old,
            new,
            text,
        }),
    ) = (row, row.and_then(|i| d.file.rows.get(i)))
    else {
        return base.bg(t.side);
    };
    let (sign, bg, strong) = look(kind, t);
    let n = if old_side { *old } else { *new };
    base.when_some(bg, |d, bg| d.bg(bg))
        .child(number(n, d.num_w, t))
        .child(div().w(px(14.)).flex_none().text_color(t.muted).child(sign))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .child(d.text(r, text, strong, i, if old_side { 0 } else { 1 })),
        )
}

impl Render for DiffView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if std::mem::take(&mut self.refocus) {
            window.focus(&self.focus, cx);
        }
        let t = theme(cx);
        let hits = self.find.hits.clone();
        let cur_hit = self.find.cur;
        let (sel, spots) = (self.sel, self.spots.clone());
        spots.borrow_mut().clear();
        let states: Option<Vec<ferry_core::diff::apply::State>> =
            self.source.as_ref().and_then(|s| s.states.clone());
        let openable: Vec<bool> = (0..self.doc.files.len())
            .map(|f| self.source.as_ref().and_then(|s| s.path_of(f)).is_some())
            .collect();
        let items = self.items.clone();
        let doc = self.doc.clone();
        let files_n = doc.files.len();
        let current = self.at.and_then(|a| self.changes.get(a).copied());
        let folded = self.folded.clone();
        // Wide enough for the biggest line number.
        let digits = doc
            .files
            .iter()
            .flat_map(|f| f.rows.iter())
            .filter_map(|r| match r {
                Row::Line { old, new, .. } => (*old).max(*new),
                _ => None,
            })
            .max()
            .unwrap_or(1)
            .to_string()
            .len();
        let num_w = px(12. + 8. * digits as f32);
        let list = uniform_list(
            "diff-rows",
            items.len(),
            cx.processor(move |_, range: Range<usize>, _, cx| {
                let t = theme(cx);
                let draw = |f: usize| Draw {
                    file: &doc.files[f],
                    f,
                    hits: &hits,
                    cur: cur_hit,
                    num_w,
                    t,
                    sel,
                    spots: &spots,
                };
                range
                    .map(|i| {
                        let row = div()
                            .id(("diff-row", i))
                            .h(px(ROW))
                            .w_full()
                            .flex()
                            .flex_row()
                            .items_center()
                            .text_sm()
                            // The change gone to with Next or Previous.
                            .when(current == Some(i), |d| {
                                d.border_l_2().border_color(t.accent)
                            });
                        match items[i] {
                            Item::Intro(n) => {
                                let text = &doc.intro[n];
                                let chosen = sel.and_then(|s| s.range(i, 0, text.len()));
                                let styled = paint::styled(
                                    text,
                                    paint::Looks {
                                        syntax: None,
                                        words: None,
                                        found: &[],
                                        strong: t.hover,
                                        chosen,
                                    },
                                    &t,
                                );
                                row.px_3()
                                    .font_family(crate::theme::MONO)
                                    .text_color(t.muted)
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .child(spot(styled, i, 0, &spots)),
                                    )
                            }
                            Item::File(f) => file_head(
                                row,
                                f,
                                &doc.files[f],
                                !folded.contains(&f),
                                states.as_ref().and_then(|v| v.get(f)),
                                openable.get(f).copied().unwrap_or(false),
                                t,
                                cx,
                            ),
                            Item::Row(f, r) | Item::Side(f, Side::Across(r)) => {
                                let file = &doc.files[f];
                                match &file.rows[r] {
                                    Row::Line { .. } => unified(&draw(f), r, i)
                                        .when(current == Some(i), |d| {
                                            d.border_l_2().border_color(t.accent)
                                        }),
                                    Row::Hunk(h) => row
                                        .px_3()
                                        .bg(tint(t.accent, 0.08))
                                        .font_family(crate::theme::MONO)
                                        .text_color(t.muted)
                                        .child(h.clone()),
                                    Row::Folded(n) => {
                                        row.px_3().bg(t.side).text_xs().text_color(t.subtle).child(
                                            format!(
                                                "⋯ {n} line{} the same",
                                                if *n == 1 { "" } else { "s" }
                                            ),
                                        )
                                    }
                                    Row::Note(w) => row
                                        .px_3()
                                        .text_xs()
                                        .italic()
                                        .text_color(t.muted)
                                        .child(w.clone()),
                                }
                            }
                            Item::Side(f, Side::Pair(l, r)) => {
                                let d = draw(f);
                                row.child(half(&d, l, true, i))
                                    .child(div().w(px(1.)).h_full().bg(t.line))
                                    .child(half(&d, r, false, i))
                            }
                        }
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(&self.scroll)
        .flex_1();
        // The view's own handle, so Next change and the file at the top follow the list (a
        // bar made without it would track the list with one of its own).
        let list = crate::scrollbar::uniform(list, Some(&self.scroll));
        let sticky = self.sticky();
        let sticky_state = sticky.and_then(|f| {
            self.source
                .as_ref()
                .and_then(|s| s.states.as_ref())
                .and_then(|v| v.get(f).cloned())
        });
        let sticky_open =
            sticky.is_some_and(|f| self.source.as_ref().and_then(|s| s.path_of(f)).is_some());
        div()
            .id("diff-view")
            .key_context(find::CONTEXT)
            .track_focus(&self.focus)
            .on_action(cx.listener(Self::open_find))
            .on_action(cx.listener(Self::find_next))
            .on_action(cx.listener(Self::find_previous))
            .on_action(cx.listener(Self::close_find_key))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::select_all))
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| this.key(ev, cx)))
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|this, _, window, cx| window.focus(&this.focus, cx)),
            )
            .size_full()
            .min_h_0()
            .flex()
            .flex_col()
            .bg(t.bg)
            .child(self.bar(cx))
            .children(self.source_bar(cx))
            .children(self.file_menu.map(|at| {
                let names: Vec<SharedString> = self
                    .doc
                    .files
                    .iter()
                    .map(|f| f.name.clone().into())
                    .collect();
                let now = self.file_at(self.top()).unwrap_or(0);
                let (me, me2) = (cx.entity().downgrade(), cx.entity().downgrade());
                crate::widgets::dropdown(
                    "diff-file-menu",
                    at,
                    names,
                    now,
                    t,
                    3,
                    move |f, _, cx| {
                        let _ = me.update(cx, |this, cx| this.go_file(f, cx));
                    },
                    move |_, cx| {
                        let _ = me2.update(cx, |this, cx| {
                            this.file_menu = None;
                            cx.notify();
                        });
                    },
                )
            }))
            .children(self.find_bar(cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_row()
                    .when(self.list_shown && files_n > 1, |d| {
                        d.child(self.file_list(cx))
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .on_mouse_down(
                                gpui::MouseButton::Left,
                                cx.listener(|this, ev: &gpui::MouseDownEvent, _, cx| {
                                    this.press(ev.position, ev.modifiers.shift, cx)
                                }),
                            )
                            .on_mouse_move(cx.listener(|this, ev: &gpui::MouseMoveEvent, _, cx| {
                                this.drag(ev.position, cx)
                            }))
                            .on_mouse_up(
                                gpui::MouseButton::Left,
                                cx.listener(|this, _, _, cx| this.release(cx)),
                            )
                            .on_mouse_up_out(
                                gpui::MouseButton::Left,
                                cx.listener(|this, _, _, cx| this.release(cx)),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_h_0()
                                    .relative()
                                    .flex()
                                    .flex_col()
                                    .child(list)
                                    // The heading of the file being read, kept over the top.
                                    .children(sticky.map(|f| {
                                        div()
                                            .absolute()
                                            .top_0()
                                            .left_0()
                                            .right_0()
                                            .shadow_sm()
                                            .child(file_head(
                                                div()
                                                    .id("diff-sticky")
                                                    .w_full()
                                                    .flex()
                                                    .flex_row()
                                                    .items_center()
                                                    .text_sm(),
                                                f,
                                                &self.doc.files[f],
                                                !self.folded.contains(&f),
                                                sticky_state.as_ref(),
                                                sticky_open,
                                                t,
                                                cx,
                                            ))
                                    })),
                            ),
                    ),
            )
    }
}

/// File `f`'s heading on `row`: its fold arrow, how it changed, its name, how it stands in the
/// folder checked against, a button opening it, and its lines added and gone. A click folds it.
#[allow(clippy::too_many_arguments)]
fn file_head(
    row: gpui::Stateful<gpui::Div>,
    f: usize,
    file: &DocFile,
    open: bool,
    state: Option<&ferry_core::diff::apply::State>,
    openable: bool,
    t: Theme,
    cx: &mut Context<DiffView>,
) -> gpui::Stateful<gpui::Div> {
    let (letter, colour, what) = badge(&file.status, t);
    row.h(px(ROW))
        .px_2()
        .gap_2()
        .bg(t.side)
        .border_t_1()
        .border_color(t.line)
        .cursor_pointer()
        .on_click(cx.listener(move |this, _, _, cx| this.toggle_fold(f, cx)))
        // The arrow points down while the file is open, as a folder's does in a tree.
        .child({
            let arrow = crate::widgets::sized_icon(Icon::Right, 14., t.muted);
            if open {
                arrow
                    .with_transformation(gpui::Transformation::rotate(gpui::percentage(0.25)))
                    .into_any_element()
            } else {
                arrow.into_any_element()
            }
        })
        .child(div().text_xs().text_color(colour).child(letter))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .child(file.name.clone()),
        )
        .when_some(state, |d, s| {
            let (mark, c, how) = source::state_mark(s, t);
            d.child(div().text_xs().text_color(c).child(format!("{mark} {how}")))
        })
        .when(openable, |d| {
            d.child(icon_button(
                ("diff-open", f),
                Icon::OpenOut,
                "Open the file",
                true,
                t,
                cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    let path = this.source.as_ref().and_then(|s| s.path_of(f));
                    if let Some(p) = path {
                        cx.emit(DiffEvent::Open(p));
                    }
                }),
            ))
        })
        .when(!matches!(file.status, Status::Changed), |d| {
            d.child(div().text_xs().text_color(t.muted).child(what))
        })
        .child(
            div()
                .text_xs()
                .text_color(t.ok)
                .child(format!("+{}", file.added)),
        )
        .child(
            div()
                .text_xs()
                .text_color(t.danger)
                .child(format!("−{}", file.gone)),
        )
}

/// A line unified: its old and new numbers, its sign and its text.
fn unified(d: &Draw, r: usize, i: usize) -> gpui::Stateful<gpui::Div> {
    let t = d.t;
    let Row::Line {
        kind,
        old,
        new,
        text,
    } = &d.file.rows[r]
    else {
        return div().id(("diff-row", i));
    };
    let (sign, bg, strong) = look(kind, t);
    div()
        .id(("diff-row", i))
        .h(px(ROW))
        .w_full()
        .flex()
        .flex_row()
        .items_center()
        .font_family(crate::theme::MONO)
        .text_sm()
        .when_some(bg, |d, bg| d.bg(bg))
        .child(number(*old, d.num_w, t))
        .child(number(*new, d.num_w, t))
        .child(div().w(px(14.)).flex_none().text_color(t.muted).child(sign))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .child(d.text(r, text, strong, i, 0)),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Only the files in view are built, all as high; a click goes to the file's changes.
    #[gpui::test]
    fn a_long_file_list_builds_the_rows_in_view(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            cx.set_global(crate::theme::Theme::new(
                gpui::WindowAppearance::Light,
                Default::default(),
            ));
            cx.set_global(crate::settings::Prefs::default());
        });
        let files = (0..2000)
            .map(|i| {
                // The first has no folder: its row is as high as the others.
                let name = if i == 0 {
                    "a.txt".into()
                } else {
                    format!("folder/{i}.txt")
                };
                DocFile::of(name, Status::Changed, vec![], 1, 0)
            })
            .collect();
        let doc = DiffDoc::of_files(vec![], files, true);
        let (v, cx) = cx.add_window_view(|_, cx| DiffView::new(doc, cx));
        cx.simulate_resize(gpui::size(px(900.), px(600.)));
        cx.run_until_parked();
        let first = cx.debug_bounds("diff-file-0").unwrap();
        let next = cx.debug_bounds("diff-file-1").unwrap();
        assert_eq!(first.size, next.size);
        assert_eq!(first.bottom(), next.top());
        assert_eq!(first.size.width, px(211.));
        assert!(cx.debug_bounds("diff-file-30").is_none());
        cx.simulate_event(gpui::ScrollEvent {
            position: first.center(),
            delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.), -first.size.height * 1000.)),
            ..Default::default()
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("diff-file-0").is_none());
        let row = cx.debug_bounds("diff-file-1003").unwrap();
        cx.simulate_click(row.center(), gpui::Modifiers::default());
        cx.run_until_parked();
        let at = v.read_with(cx, |v, _| (v.went.map(|w| w.0), v.file_at(v.top())));
        assert_eq!(at, (Some(1003), Some(1003)));
    }
}
