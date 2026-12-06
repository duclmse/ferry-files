//! The command palette (⌘K; the Tauri app's `src/app/palette.rs`): every action for the active
//! pane and the window, and the places to go (favourites, the computer's folders and disks,
//! devices and servers, recent folders, sync pairs), found by typing a few letters. Typing `>`
//! first keeps to the actions; `:` finds files and folders on the computer in fsd's index, in
//! fsd's search syntax, a page at a time, with Match case, Whole word and Regular expression
//! (`ferry_core::fsd_query`), or the words inside files.

use crate::text_field::{FieldEvent, TextField};
use crate::theme::theme;
use crate::widgets::{toggle_button, word_button};
use ferry_core::find::FindOpts;
use gpui::{
    actions, div, prelude::*, px, uniform_list, Action, App, Context, Entity, EventEmitter,
    Focusable, KeyBinding, SharedString, Subscription, UniformListScrollHandle, Window,
};
use std::sync::Mutex;

const CONTEXT: &str = "Palette";
/// How many files fsd is asked for at a time.
const FIND_PAGE: u32 = 100;

/// The `:` options (Match case, Whole word, Regular expression; inside files), kept while the
/// app runs.
static OPTS: Mutex<(FindOpts, bool)> = Mutex::new((
    FindOpts {
        case: false,
        word: false,
        regex: false,
    },
    false,
));

actions!(palette, [PalUp, PalDown]);

pub fn bind_keys(cx: &mut App) {
    let c = Some(CONTEXT);
    cx.bind_keys([
        KeyBinding::new("up", PalUp, c),
        KeyBinding::new("down", PalDown, c),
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
}

pub struct PaletteView {
    field: Entity<TextField>,
    all: Vec<Choice>,
    /// Indexes into `all` (or `found`, while finding files) of what's shown.
    shown: Vec<usize>,
    /// What fsd found for `:`, and why there's nothing when it says.
    found: Vec<Choice>,
    finding: Option<String>,
    asked: u64,
    /// The query fsd was last sent, where its next page starts, and whether it's being asked for.
    sent: String,
    next: Option<u32>,
    more_busy: bool,
    opts: FindOpts,
    inside: bool,
    at: usize,
    scroll: UniformListScrollHandle,
    _sub: Subscription,
}

impl EventEmitter<PaletteEvent> for PaletteView {}

/// Whether `label` has each of the typed words in it, in any case.
fn fits(label: &str, words: &[String]) -> bool {
    let l = label.to_lowercase();
    words.iter().all(|w| l.contains(w.as_str()))
}

impl PaletteView {
    pub fn new(all: Vec<Choice>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let field = cx.new(|cx| {
            let mut f = TextField::new("", 0..0, cx);
            f.set_hint("Type a command or a place; > for commands only; : to find files with fsd");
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
            all,
            found: vec![],
            finding: None,
            asked: 0,
            sent: String::new(),
            next: None,
            more_busy: false,
            opts,
            inside,
            at: 0,
            scroll: UniformListScrollHandle::new(),
            _sub: sub,
        };
        this.filter("", cx);
        this
    }

    /// Starts with `text` typed, as ⇧⌘F starts with ":".
    pub fn start_with(&mut self, text: &str, cx: &mut Context<Self>) {
        self.field.update(cx, |f, cx| f.set_text(text, cx));
        self.filter(text, cx);
    }

    fn searching(&self, cx: &App) -> bool {
        self.field.read(cx).text().starts_with(':')
    }

    fn filter(&mut self, text: &str, cx: &mut Context<Self>) {
        self.at = 0;
        if let Some(q) = text.strip_prefix(':') {
            let q = if self.inside {
                ferry_core::fsd_query::content_query(q)
            } else {
                ferry_core::fsd_query::fsd_query(q, self.opts)
            };
            self.find(q, cx);
            return;
        }
        // Not finding any more: what an earlier `:` asked for is dropped, and its answer with it.
        self.asked += 1;
        self.finding = None;
        self.found.clear();
        self.next = None;
        self.more_busy = false;
        let (only_acts, rest) = match text.strip_prefix('>') {
            Some(r) => (true, r),
            None => (false, text),
        };
        let words: Vec<String> = rest.split_whitespace().map(str::to_lowercase).collect();
        self.shown = self
            .all
            .iter()
            .enumerate()
            .filter(|(_, c)| !only_acts || matches!(c.cmd, Cmd::Act(_)))
            .filter(|(_, c)| fits(&format!("{} {}", c.group, c.label), &words))
            .map(|(i, _)| i)
            .collect();
        self.scroll.scroll_to_item(0, gpui::ScrollStrategy::Top);
        cx.notify();
    }

    /// Asks fsd for `q`, in the background; only the newest answer is shown.
    fn find(&mut self, q: String, cx: &mut Context<Self>) {
        self.asked += 1;
        let asked = self.asked;
        self.found.clear();
        self.shown.clear();
        self.next = None;
        self.more_busy = false;
        self.sent = q.clone();
        if q.is_empty() {
            self.finding = Some("Type what to find, in fsd's search syntax.".into());
            cx.notify();
            return;
        }
        self.finding = Some("Finding…".into());
        cx.notify();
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
                        this.finding = found.is_empty().then(|| "Nothing found.".to_string());
                        this.found = found;
                        this.next = next;
                        this.shown = (0..this.found.len()).collect();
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
        let (Some(offset), false) = (self.next, self.more_busy) else {
            return;
        };
        self.more_busy = true;
        cx.notify();
        let (q, asked) = (self.sent.clone(), self.asked);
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

    /// Turns a `:` option on or off, and finds again.
    fn flip(&mut self, f: fn(&mut FindOpts, &mut bool), cx: &mut Context<Self>) {
        f(&mut self.opts, &mut self.inside);
        if let Ok(mut o) = OPTS.lock() {
            *o = (self.opts, self.inside);
        }
        let text = self.field.read(cx).text().to_string();
        self.filter(&text, cx);
    }

    fn choices(&self, cx: &App) -> &[Choice] {
        if self.searching(cx) {
            &self.found
        } else {
            &self.all
        }
    }

    fn run(&mut self, cx: &mut Context<Self>) {
        let Some(&i) = self.shown.get(self.at) else {
            return;
        };
        let searching = self.searching(cx);
        let list = if searching {
            &mut self.found
        } else {
            &mut self.all
        };
        if i >= list.len() {
            return;
        }
        let c = list.swap_remove(i);
        cx.emit(PaletteEvent::Run(c.cmd));
    }

    fn up(&mut self, _: &PalUp, _: &mut Window, cx: &mut Context<Self>) {
        self.at = self.at.saturating_sub(1);
        self.scroll
            .scroll_to_item(self.at, gpui::ScrollStrategy::Top);
        cx.notify();
    }

    fn down(&mut self, _: &PalDown, _: &mut Window, cx: &mut Context<Self>) {
        if self.at + 1 < self.shown.len() {
            self.at += 1;
        }
        self.scroll
            .scroll_to_item(self.at, gpui::ScrollStrategy::Top);
        cx.notify();
    }
}

/// A page of what fsd finds for `q`, from its `offset`th, and where the next one starts.
#[cfg(feature = "fsd")]
fn find(q: &str, offset: u32) -> Result<(Vec<Choice>, Option<u32>), String> {
    let found = ferry_core::fsd::find(q, offset, FIND_PAGE)?;
    let next = found.next;
    let choices = found
        .entries
        .into_iter()
        .map(|e| Choice {
            group: if e.dir { "Folder" } else { "File" },
            label: ferry_core::platform::shown(&e.path),
            keys: "",
            cmd: if e.dir {
                Cmd::Go("mac".into(), e.path)
            } else {
                Cmd::Show(e.path)
            },
        })
        .collect();
    Ok((choices, next))
}

#[cfg(not(feature = "fsd"))]
fn find(_: &str, _: u32) -> Result<(Vec<Choice>, Option<u32>), String> {
    let _ = FIND_PAGE;
    Err("This build can't search with fsd: build it with --features fsd.".into())
}

impl Render for PaletteView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let n = self.shown.len();
        let rows: Vec<(SharedString, SharedString, &'static str)> = {
            let list = self.choices(cx);
            self.shown
                .iter()
                .filter_map(|&i| list.get(i))
                .map(|c| (c.group.into(), c.label.clone().into(), c.keys))
                .collect()
        };
        let at = self.at;
        let searching = self.searching(cx);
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
        let opts_row = searching.then(|| {
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap_1()
                .px_1()
                .child(opt(
                    "pal-case",
                    "Aa",
                    "Match case",
                    o.case && !inside,
                    |o, _| o.case = !o.case,
                    cx,
                ))
                .child(opt(
                    "pal-word",
                    "ab",
                    "Match whole word",
                    o.word && !inside,
                    |o, _| o.word = !o.word,
                    cx,
                ))
                .child(opt(
                    "pal-regex",
                    ".*",
                    "Use regular expression",
                    o.regex && !inside,
                    |o, _| o.regex = !o.regex,
                    cx,
                ))
                .child(opt(
                    "pal-inside",
                    "≡",
                    "Find the words inside files instead of in names",
                    inside,
                    |_, i| *i = !*i,
                    cx,
                ))
                .child(div().flex_1())
                .when(self.next.is_some(), |d| {
                    d.child(word_button(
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
                })
        });
        div()
            .key_context(CONTEXT)
            .on_action(cx.listener(Self::up))
            .on_action(cx.listener(Self::down))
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
            .child(self.field.clone())
            .children(opts_row)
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
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
