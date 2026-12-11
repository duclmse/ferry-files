//! The command palette (⇧⌘P): every action for the active pane and the window, and the places to go
//! (favourites, the computer's folders and disks, devices and servers, recent folders, sync pairs),
//! found by typing a few letters. Typing `>` first keeps to the actions. When nothing matches
//! what's typed (or it starts with `:`), it finds files and folders on the computer in fsd's index
//! instead, in fsd's search syntax, a page at a time, with Match case, Whole word and Regular
//! expression (`ferry_core::fsd_query`), or the words inside files; the button at the box's right
//! end shows them in a new tab.

use crate::icons::Icon;
use crate::text_field::{FieldEvent, TextField};
use crate::theme::theme;
use crate::widgets::{icon_button, toggle_button, word_button};
use ferry_core::device::{Device, Entry};
use ferry_core::find::FindOpts;
use gpui::{
    actions, div, prelude::*, px, uniform_list, Action, App, Context, Entity, EventEmitter,
    Focusable, KeyBinding, SharedString, Subscription, UniformListScrollHandle, Window,
};
use std::sync::Mutex;

const CONTEXT: &str = "Palette";
/// How many files fsd is asked for at a time.
const FIND_PAGE: u32 = 100;

/// The file search's options (Match case, Whole word, Regular expression; inside files), kept
/// while the app runs.
static OPTS: Mutex<(FindOpts, bool)> = Mutex::new((
    FindOpts {
        case: false,
        word: false,
        regex: false,
    },
    false,
));

actions!(palette, [PalUp, PalDown, PalOpenTab, PalComplete]);

pub fn bind_keys(cx: &mut App) {
    let c = Some(CONTEXT);
    cx.bind_keys([
        KeyBinding::new("up", PalUp, c),
        KeyBinding::new("down", PalDown, c),
        KeyBinding::new("secondary-enter", PalOpenTab, c),
        KeyBinding::new("tab", PalComplete, c),
    ]);
}

/// What a choice does.
pub enum Cmd {
    /// An action, sent to the active pane (and from there to the window).
    Act(Box<dyn Action>),
    /// Show this folder on this device in the active pane.
    Go(String, String),
    /// Show this file of the computer's, selected, in its folder.
    #[cfg_attr(not(feature = "fsd"), allow(dead_code))]
    Show(String),
    /// Open this file on this device in the active pane (quick open).
    Open(String, Entry),
}

pub struct Choice {
    pub group: &'static str,
    pub label: String,
    pub keys: &'static str,
    pub cmd: Cmd,
}

pub enum PaletteEvent {
    Close,
    Run(Cmd),
    /// Show what fsd found in a tab of its own: its query, what's found so far, and whether
    /// that's all of it.
    #[cfg_attr(not(feature = "fsd"), allow(dead_code))]
    OpenTab {
        query: String,
        found: Vec<Entry>,
        complete: bool,
    },
}

pub struct PaletteView {
    field: Entity<TextField>,
    all: Vec<Choice>,
    /// Indexes into `all` (or `found`, while finding files) of what's shown.
    shown: Vec<usize>,
    /// While finding files, the commands and places that match too, listed above them.
    cmds: Vec<usize>,
    /// The query fsd was last sent, while files are shown in place of the commands.
    files: Option<String>,
    /// What fsd found, and why there's nothing when it says.
    found: Vec<Entry>,
    finding: Option<String>,
    asked: u64,
    /// Where fsd's next page starts, and whether it's being asked for.
    next: Option<u32>,
    more_busy: bool,
    opts: FindOpts,
    inside: bool,
    at: usize,
    scroll: UniformListScrollHandle,
    /// Quick open: the files of a folder, by name, in place of the commands; whether they're
    /// still being read.
    quick: Option<bool>,
    /// What the word being typed can become in fsd's syntax (`size:`, `dm:lastweek`): Tab puts
    /// the first in, a click any.
    hints: Option<ferry_core::fsd_query::Completion>,
    _sub: Subscription,
}

/// Folders quick open doesn't go into: what tools make, big, and not looked in by name.
const SKIPPED: &[&str] = &[
    ".git",
    "node_modules",
    "target",
    ".build",
    "__pycache__",
    ".venv",
];
/// How many files and folders quick open reads at most, so a big folder (a disk's top) stays
/// quick.
const QUICK_FILES: usize = 20_000;
const QUICK_DIRS: usize = 2_000;

/// The files in `root` and the folders in it, for quick open, the nearest first; and whether
/// that's all of them.
pub fn files_under(dev: &Device, root: &str, hidden: bool) -> (Vec<Entry>, bool) {
    let mut out = vec![];
    let mut dirs = std::collections::VecDeque::from([root.to_string()]);
    let mut read = 0;
    while let Some(dir) = dirs.pop_front() {
        if read >= QUICK_DIRS || out.len() >= QUICK_FILES {
            return (out, false);
        }
        read += 1;
        for e in crate::folder::read_with(dev, &dir, hidden).unwrap_or_default() {
            if e.dir {
                if !SKIPPED.contains(&e.name.as_str()) {
                    dirs.push_back(e.path);
                }
            } else {
                out.push(e);
            }
        }
    }
    (out, true)
}

/// How well `path` (in lowercase) fits the words typed, the best first: each in its name,
/// each in its path, or each in its path with letters between; None when not at all.
fn quick_rank(path: &str, words: &[String]) -> Option<u8> {
    let name = path.rsplit('/').next().unwrap_or(path);
    if words.iter().all(|w| name.contains(w.as_str())) {
        return Some(0);
    }
    if words.iter().all(|w| path.contains(w.as_str())) {
        return Some(1);
    }
    let spread = |w: &str| {
        let mut rest = path.chars();
        w.chars().all(|c| rest.any(|p| p == c))
    };
    words.iter().all(|w| spread(w)).then_some(2)
}

impl EventEmitter<PaletteEvent> for PaletteView {}

/// Whether `label` has each of the typed words in it, in any case.
fn fits(label: &str, words: &[String]) -> bool {
    let l = label.to_lowercase();
    words.iter().all(|w| l.contains(w.as_str()))
}

/// What's typed, read: the commands' words (and whether only actions), or the files to find.
#[derive(Debug, PartialEq)]
enum Typed<'a> {
    Commands { only_acts: bool, words: Vec<String> },
    Files(&'a str),
}

fn read_typed(text: &str) -> Typed<'_> {
    if let Some(q) = text.strip_prefix(':') {
        return Typed::Files(q.trim());
    }
    let (only_acts, rest) = match text.strip_prefix('>') {
        Some(r) => (true, r),
        None => (false, text),
    };
    Typed::Commands {
        only_acts,
        words: rest.split_whitespace().map(str::to_lowercase).collect(),
    }
}

impl PaletteView {
    pub fn new(all: Vec<Choice>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let field = cx.new(|cx| {
            let mut f = TextField::new("", 0..0, cx);
            f.set_hint("A command, a place or files to find; > for commands only, : for files");
            f.set_bare();
            f
        });
        let sub = cx.subscribe(&field, |this, _, ev: &FieldEvent, cx| match ev {
            FieldEvent::Changed(t) => this.filter(t, cx),
            FieldEvent::Submit(_) => this.run(cx),
            FieldEvent::Cancel => cx.emit(PaletteEvent::Close),
        });
        window.focus(&field.read(cx).focus_handle(cx));
        let (opts, inside) = OPTS.lock().map(|o| *o).unwrap_or_default();
        let mut this = PaletteView {
            field,
            shown: (0..all.len()).collect(),
            cmds: vec![],
            all,
            files: None,
            found: vec![],
            finding: None,
            asked: 0,
            next: None,
            more_busy: false,
            opts,
            inside,
            at: 0,
            scroll: UniformListScrollHandle::new(),
            quick: None,
            hints: None,
            _sub: sub,
        };
        this.filter("", cx);
        this
    }

    /// Quick open: the palette finding a file of a folder by its name, `hint` saying which
    /// folder. Its files come with [`set_quick`](Self::set_quick).
    pub fn quick(hint: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut this = Self::new(vec![], window, cx);
        this.field.update(cx, |f, _| f.set_hint(&hint));
        this.quick = Some(true);
        this.finding = Some("Reading the folder…".into());
        this
    }

    /// Quick open's files, read; `all` false when there were more than it reads.
    pub fn set_quick(&mut self, files: Vec<Choice>, all: bool, cx: &mut Context<Self>) {
        self.all = files;
        self.quick = Some(false);
        let text = self.field.read(cx).text().to_string();
        self.filter(&text, cx);
        if !all && self.finding.is_none() {
            self.finding = Some(format!(
                "Only the first {} files are looked through.",
                self.all.len()
            ));
        }
    }

    fn filter_quick(&mut self, text: &str, cx: &mut Context<Self>) {
        let words: Vec<String> = text.split_whitespace().map(str::to_lowercase).collect();
        let mut ranked: Vec<(u8, usize, usize)> = self
            .all
            .iter()
            .enumerate()
            .filter_map(|(i, c)| {
                let label = c.label.to_lowercase();
                quick_rank(&label, &words).map(|r| (r, label.len(), i))
            })
            .collect();
        ranked.sort_unstable();
        self.shown = ranked.into_iter().map(|(_, _, i)| i).collect();
        self.finding = match self.quick {
            Some(true) => Some("Reading the folder…".into()),
            _ if self.shown.is_empty() && !words.is_empty() => Some("Nothing matches.".into()),
            _ if self.all.is_empty() => Some("No files here.".into()),
            _ => None,
        };
        self.scroll.scroll_to_item(0, gpui::ScrollStrategy::Top);
        cx.notify();
    }

    fn filter(&mut self, text: &str, cx: &mut Context<Self>) {
        self.at = 0;
        // Only where fsd is asked: not quick open, actions only (>), or words inside files.
        self.hints = (cfg!(feature = "fsd")
            && self.quick.is_none()
            && !self.inside
            && !text.starts_with('>'))
        .then(|| ferry_core::fsd_query::complete(text))
        .flatten();
        if self.quick.is_some() {
            return self.filter_quick(text, cx);
        }
        let q = match read_typed(text) {
            Typed::Files(q) => {
                self.cmds.clear();
                q
            }
            Typed::Commands { only_acts, words } => {
                let shown: Vec<usize> = self
                    .all
                    .iter()
                    .enumerate()
                    .filter(|(_, c)| !only_acts || matches!(c.cmd, Cmd::Act(_)))
                    .filter(|(_, c)| fits(&format!("{} {}", c.group, c.label), &words))
                    .map(|(i, _)| i)
                    .collect();
                // What's typed is looked for among the computer's files too, listed under the
                // commands that match, so what's found can open in a tab of its own. A letter
                // or two that a command has is only the commands.
                let typed = text.trim();
                let files = !words.is_empty()
                    && !only_acts
                    && cfg!(feature = "fsd")
                    && (shown.is_empty() || typed.chars().count() >= 3);
                if files {
                    self.cmds = shown;
                    typed
                } else {
                    self.show_commands(shown, words.is_empty(), cx);
                    return;
                }
            }
        };
        let q = if self.inside {
            ferry_core::fsd_query::content_query(q)
        } else {
            ferry_core::fsd_query::fsd_query(q, self.opts)
        };
        self.find(q, cx);
    }

    /// Shows the commands and places at `shown`; what fsd was asked for is dropped, and its
    /// answer with it.
    fn show_commands(&mut self, shown: Vec<usize>, blank: bool, cx: &mut Context<Self>) {
        self.asked += 1;
        self.files = None;
        self.cmds.clear();
        self.found.clear();
        self.next = None;
        self.more_busy = false;
        self.finding = (shown.is_empty() && !blank).then(|| "Nothing matches.".into());
        self.shown = shown;
        self.scroll.scroll_to_item(0, gpui::ScrollStrategy::Top);
        cx.notify();
    }

    /// Asks fsd for `q`, in the background; only the newest answer is shown.
    fn find(&mut self, q: String, cx: &mut Context<Self>) {
        if self.files.as_ref() == Some(&q) && self.finding.is_none() {
            cx.notify();
            return;
        }
        self.asked += 1;
        let asked = self.asked;
        self.found.clear();
        self.shown.clear();
        self.next = None;
        self.more_busy = false;
        self.files = Some(q.clone());
        self.finding = (!q.is_empty() && self.cmds.is_empty()).then(|| "Finding…".into());
        cx.notify();
        if q.is_empty() {
            return;
        }
        cx.spawn(async move |this, cx| {
            let got = cx
                .background_executor()
                .spawn(async move { find(&q, 0) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.asked != asked {
                    return;
                }
                match got {
                    Ok((found, next)) => {
                        // Commands listed, an empty find says nothing.
                        this.finding = (found.is_empty() && this.cmds.is_empty())
                            .then(|| "Nothing found.".to_string());
                        this.found = found;
                        this.next = next;
                        this.shown = (0..this.found.len()).collect();
                        this.scroll.scroll_to_item(0, gpui::ScrollStrategy::Top);
                    }
                    Err(e) => this.finding = Some(e),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The next page of what fsd found, after what's shown.
    fn more(&mut self, cx: &mut Context<Self>) {
        let (Some(offset), false, Some(q)) = (self.next, self.more_busy, self.files.clone()) else {
            return;
        };
        self.more_busy = true;
        cx.notify();
        let asked = self.asked;
        cx.spawn(async move |this, cx| {
            let got = cx
                .background_executor()
                .spawn(async move { find(&q, offset) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.asked != asked {
                    return;
                }
                this.more_busy = false;
                match got {
                    Ok((found, next)) => {
                        this.found.extend(found);
                        this.next = next;
                        this.shown = (0..this.found.len()).collect();
                    }
                    Err(e) => {
                        this.next = None;
                        this.finding = Some(e);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// What's found so far, in a tab of its own.
    fn open_tab(&mut self, cx: &mut Context<Self>) {
        let (Some(query), false) = (self.files.clone(), self.found.is_empty()) else {
            return;
        };
        cx.emit(PaletteEvent::OpenTab {
            query,
            found: std::mem::take(&mut self.found),
            complete: self.next.is_none(),
        });
    }

    /// Turns a file search option on or off, and finds again.
    fn flip(&mut self, f: fn(&mut FindOpts, &mut bool), cx: &mut Context<Self>) {
        f(&mut self.opts, &mut self.inside);
        if let Ok(mut o) = OPTS.lock() {
            *o = (self.opts, self.inside);
        }
        // Asked again even when the query reads the same.
        self.files = None;
        let text = self.field.read(cx).text().to_string();
        self.filter(&text, cx);
    }

    fn run(&mut self, cx: &mut Context<Self>) {
        // The commands listed above what's found come first.
        let c = self.cmds.len();
        if self.at < c && self.files.is_some() {
            let i = self.cmds[self.at];
            if i < self.all.len() {
                let c = self.all.swap_remove(i);
                cx.emit(PaletteEvent::Run(c.cmd));
            }
            return;
        }
        let Some(&i) = self
            .shown
            .get(self.at - if self.files.is_some() { c } else { 0 })
        else {
            return;
        };
        if self.files.is_some() {
            let Some(e) = self.found.get(i) else {
                return;
            };
            cx.emit(PaletteEvent::Run(if e.dir {
                Cmd::Go("pc".into(), e.path.clone())
            } else {
                Cmd::Show(e.path.clone())
            }));
            return;
        }
        if i >= self.all.len() {
            return;
        }
        let c = self.all.swap_remove(i);
        cx.emit(PaletteEvent::Run(c.cmd));
    }

    /// Puts hint `i` in place of the word being typed.
    fn take_hint(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(c) = self.hints.clone() else {
            return;
        };
        let Some(h) = c.hints.get(i) else {
            return;
        };
        let text = self.field.read(cx).text().to_string();
        let done = ferry_core::fsd_query::apply_hint(&text, &c, h);
        self.field.update(cx, |f, cx| f.set_text(&done, cx));
        window.focus(&self.field.read(cx).focus_handle(cx));
        self.filter(&done, cx);
    }

    fn complete(&mut self, _: &PalComplete, window: &mut Window, cx: &mut Context<Self>) {
        if self.hints.is_some() {
            self.take_hint(0, window, cx);
        } else {
            cx.propagate();
        }
    }

    fn up(&mut self, _: &PalUp, _: &mut Window, cx: &mut Context<Self>) {
        self.at = self.at.saturating_sub(1);
        self.scroll
            .scroll_to_item(self.at, gpui::ScrollStrategy::Top);
        cx.notify();
    }

    fn down(&mut self, _: &PalDown, _: &mut Window, cx: &mut Context<Self>) {
        if self.at + 1 < self.rows().len() {
            self.at += 1;
        }
        self.scroll
            .scroll_to_item(self.at, gpui::ScrollStrategy::Top);
        cx.notify();
    }

    /// The rows shown: group, label and keys.
    fn rows(&self) -> Vec<(SharedString, SharedString, &'static str)> {
        if self.files.is_some() {
            let cmds = self
                .cmds
                .iter()
                .filter_map(|&i| self.all.get(i))
                .map(|c| (c.group.into(), c.label.clone().into(), c.keys));
            let files = self
                .shown
                .iter()
                .filter_map(|&i| self.found.get(i))
                .map(|e| {
                    let group = if e.dir { "Folder" } else { "File" };
                    (
                        group.into(),
                        ferry_core::platform::shown(&e.path).into(),
                        "",
                    )
                });
            cmds.chain(files).collect()
        } else {
            self.shown
                .iter()
                .filter_map(|&i| self.all.get(i))
                .map(|c| (c.group.into(), c.label.clone().into(), c.keys))
                .collect()
        }
    }
}

/// A page of what fsd finds for `q`, from its `offset`th, and where the next one starts.
#[cfg(feature = "fsd")]
fn find(q: &str, offset: u32) -> Result<(Vec<Entry>, Option<u32>), String> {
    let found = ferry_core::fsd::find(q, offset, FIND_PAGE)?;
    Ok((found.entries, found.next))
}

#[cfg(not(feature = "fsd"))]
fn find(_: &str, _: u32) -> Result<(Vec<Entry>, Option<u32>), String> {
    let _ = FIND_PAGE;
    Err("This build can't search with Ferry Service: build it with --features fsd.".into())
}

impl Render for PaletteView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let rows = self.rows();
        let n = rows.len();
        let at = self.at;
        let (o, inside) = (self.opts, self.inside);
        let opt = |id: &'static str,
                   glyph: &'static str,
                   label: &'static str,
                   on: bool,
                   f: fn(&mut FindOpts, &mut bool),
                   cx: &mut Context<Self>| {
            toggle_button(
                id,
                glyph,
                label,
                on,
                t,
                cx.listener(move |this, _, _, cx| this.flip(f, cx)),
            )
            .into_any_element()
        };
        let has_found = self.files.is_some() && !self.found.is_empty();
        // The field, with the file search's options inside its box; quick open has none.
        let field_box = crate::widgets::search_box(&self.field, false, window, cx).flex_none();
        let field_box = if self.quick.is_some() {
            field_box
        } else {
            field_box
                .child(opt(
                    "pal-inside",
                    "≡",
                    "Find the words inside files instead of in names",
                    inside,
                    |_, i| *i = !*i,
                    cx,
                ))
                .child(opt(
                    "pal-case",
                    "Aa",
                    "Match case, finding files",
                    o.case && !inside,
                    |o, _| o.case = !o.case,
                    cx,
                ))
                .child(opt(
                    "pal-word",
                    "ab",
                    "Match whole word, finding files",
                    o.word && !inside,
                    |o, _| o.word = !o.word,
                    cx,
                ))
                .child(opt(
                    "pal-regex",
                    ".*",
                    "Use regular expression, finding files",
                    o.regex && !inside,
                    |o, _| o.regex = !o.regex,
                    cx,
                ))
                .child(div().w_px().h(px(16.)).mx_0p5().bg(t.line))
                .child(icon_button(
                    "pal-tab",
                    Icon::NewTab,
                    "Open in new tab",
                    has_found,
                    t,
                    cx.listener(|this, _, _, cx| this.open_tab(cx)),
                ))
        };
        // Below what fsd found: the rest of it.
        let files_row = (self.files.is_some() && self.next.is_some()).then(|| {
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap_1()
                .px_1()
                .child(div().flex_1())
                .child(word_button(
                    "pal-more",
                    None,
                    if self.more_busy {
                        "Finding more…".to_string()
                    } else {
                        format!("Show {FIND_PAGE} more")
                    },
                    false,
                    t,
                    cx.listener(|this, _, _, cx| this.more(cx)),
                ))
        });
        // Under the field: what the word being typed can become, the first taken with Tab.
        let hints_row = self.hints.as_ref().map(|c| {
            let first = c.hints[0].about;
            div()
                .px_1()
                .flex()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap_1()
                .children(c.hints.iter().take(12).enumerate().map(|(i, h)| {
                    let about: SharedString = h.about.into();
                    div()
                        .id(("pal-hint", i))
                        .px_1p5()
                        .py_0p5()
                        .rounded(crate::theme::size::r6())
                        .border_1()
                        .border_color(if i == 0 { t.accent } else { t.line_strong })
                        .when(i == 0, |d| d.bg(t.selected))
                        .hover(|d| d.bg(t.hover))
                        .cursor_pointer()
                        .text_xs()
                        .font_family(crate::theme::MONO)
                        .child(h.word.clone())
                        .tooltip(move |_, cx| crate::widgets::Tip::view(about.clone(), cx))
                        .on_click(
                            cx.listener(move |this, _, window, cx| this.take_hint(i, window, cx)),
                        )
                }))
                .child(
                    div()
                        .text_xs()
                        .text_color(t.subtle)
                        .child(format!("Tab: {first}")),
                )
        });
        div()
            .key_context(CONTEXT)
            .on_action(cx.listener(Self::complete))
            .on_action(cx.listener(Self::up))
            .on_action(cx.listener(Self::down))
            .on_action(cx.listener(|this, _: &PalOpenTab, _, cx| this.open_tab(cx)))
            .w(px(620.))
            .max_w_full()
            .h(px(440.))
            .flex()
            .flex_col()
            .bg(t.overlay)
            .rounded(crate::theme::size::r12())
            .shadow(t.dialog())
            .p_2()
            .gap_2()
            .child(field_box)
            .children(hints_row)
            .when_some(self.finding.clone(), |d, w| {
                d.child(div().px_2().text_color(t.muted).child(w))
            })
            .child(crate::scrollbar::uniform(
                uniform_list(
                    "palette",
                    n,
                    cx.processor(move |_, range: std::ops::Range<usize>, _, cx| {
                        let t = theme(cx);
                        range
                            .map(|i| {
                                let (group, label, keys) = rows[i].clone();
                                div()
                                    .id(("pal", i))
                                    .w_full()
                                    .h(px(crate::theme::size::CTL_MD))
                                    .px_2()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap_2()
                                    .rounded(crate::theme::size::r8())
                                    .when(i == at, |d| d.bg(t.selected))
                                    .when(i != at, |d| d.hover(|s| s.bg(t.hover)))
                                    .child(
                                        div()
                                            .w(px(80.))
                                            .flex_none()
                                            .text_xs()
                                            .text_color(t.subtle)
                                            .child(group),
                                    )
                                    .child(div().flex_1().min_w_0().truncate().child(label))
                                    .child(div().text_xs().text_color(t.subtle).child(keys))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.at = i;
                                        this.run(cx)
                                    }))
                            })
                            .collect::<Vec<_>>()
                    }),
                )
                .track_scroll(self.scroll.clone())
                .flex_1(),
                Some(&self.scroll),
            ))
            .children(files_row)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quick_open_ranks_names_then_paths_then_spread_letters() {
        let w = |s: &str| {
            s.split_whitespace()
                .map(str::to_lowercase)
                .collect::<Vec<_>>()
        };
        assert_eq!(quick_rank("src/pane/code.rs", &w("code")), Some(0));
        assert_eq!(quick_rank("src/pane/code.rs", &w("pane code")), Some(1));
        assert_eq!(quick_rank("src/pane/code.rs", &w("pncd")), Some(2));
        assert_eq!(quick_rank("src/pane/code.rs", &w("xyz")), None);
    }

    #[test]
    fn every_word_typed_is_in_it() {
        let w = |s: &str| {
            s.split_whitespace()
                .map(str::to_lowercase)
                .collect::<Vec<_>>()
        };
        assert!(fits("Here New folder…", &w("new fol")));
        assert!(fits("Favourite Photos on PC", &w("pho")));
        assert!(!fits("Here Rename…", &w("new")));
    }

    #[test]
    fn a_colon_finds_files_and_a_chevron_keeps_to_actions() {
        assert_eq!(read_typed(": ext:pdf "), Typed::Files("ext:pdf"));
        assert_eq!(
            read_typed(">new  Fol"),
            Typed::Commands {
                only_acts: true,
                words: vec!["new".into(), "fol".into()]
            }
        );
        assert_eq!(
            read_typed(""),
            Typed::Commands {
                only_acts: false,
                words: vec![]
            }
        );
    }
}
