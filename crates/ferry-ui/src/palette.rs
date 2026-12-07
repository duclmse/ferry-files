//! The command palette (⌘K; the Tauri app's `src/app/palette.rs`): every action for the active
//! pane and the window, and the places to go (favourites, the computer's folders and disks,
//! devices and servers, recent folders, sync pairs), found by typing a few letters. Typing `>`
//! first keeps to the actions. When nothing matches what's typed (or it starts with `:`), it finds
//! files and folders on the computer in fsd's index instead, in fsd's search syntax, a page at a
//! time, with Match case, Whole word and Regular expression (`ferry_core::fsd_query`), or the words
//! inside files; the button at the box's right end shows them in a new tab.

use crate::icons::Icon;
use crate::text_field::{FieldEvent, TextField};
use crate::theme::theme;
use crate::widgets::{icon, icon_button, toggle_button, word_button};
use ferry_core::device::Entry;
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
    _sub: Subscription,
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
            _sub: sub,
        };
        this.filter("", cx);
        this
    }

    fn filter(&mut self, text: &str, cx: &mut Context<Self>) {
        self.at = 0;
        let q = match read_typed(text) {
            Typed::Files(q) => q,
            Typed::Commands { only_acts, words } => {
                let shown: Vec<usize> = self
                    .all
                    .iter()
                    .enumerate()
                    .filter(|(_, c)| !only_acts || matches!(c.cmd, Cmd::Act(_)))
                    .filter(|(_, c)| fits(&format!("{} {}", c.group, c.label), &words))
                    .map(|(i, _)| i)
                    .collect();
                // Nothing to run: what's typed is looked for among the computer's files.
                if shown.is_empty() && !words.is_empty() && !only_acts && cfg!(feature = "fsd") {
                    text.trim()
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
            return;
        }
        self.asked += 1;
        let asked = self.asked;
        self.found.clear();
        self.shown.clear();
        self.next = None;
        self.more_busy = false;
        self.files = Some(q.clone());
        self.finding = (!q.is_empty()).then(|| "Finding…".into());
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
                        this.finding = found.is_empty().then(|| "Nothing found.".to_string());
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
        let Some(&i) = self.shown.get(self.at) else {
            return;
        };
        if self.files.is_some() {
            let Some(e) = self.found.get(i) else {
                return;
            };
            cx.emit(PaletteEvent::Run(if e.dir {
                Cmd::Go("mac".into(), e.path.clone())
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

    /// The rows shown: group, label and keys.
    fn rows(&self) -> Vec<(SharedString, SharedString, &'static str)> {
        if self.files.is_some() {
            self.shown
                .iter()
                .filter_map(|&i| self.found.get(i))
                .map(|e| {
                    let group = if e.dir { "Folder" } else { "File" };
                    (
                        group.into(),
                        ferry_core::platform::shown(&e.path).into(),
                        "",
                    )
                })
                .collect()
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
        let n = self.shown.len();
        let rows = self.rows();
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
        let edge = if self.field.read(cx).focused(window) {
            t.accent
        } else {
            t.line_strong
        };
        // The field, with the file search's options inside its box.
        let field_box = div()
            .flex()
            .flex_row()
            .items_center()
            .flex_none()
            .h(px(crate::theme::size::CTL_MD))
            .pl_2()
            .pr_1()
            .gap_0p5()
            .bg(t.bg)
            .border_1()
            .border_color(edge)
            .rounded(crate::theme::size::r8())
            .child(icon(Icon::Search, t.muted))
            .child(div().flex_1().min_w_0().child(self.field.clone()))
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
                Icon::PopOut,
                "Open what's found in a new tab",
                has_found,
                t,
                cx.listener(|this, _, _, cx| this.open_tab(cx)),
            ));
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
            .child(field_box)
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
