//! Search (the activity bar's magnifier): files and folders anywhere on the computer, from fsd's
//! index, in fsd's search syntax (`ext:pdf`, `size:>10mb`, `dm:thisweek`, `path:`, `|`, `!`…).
//! It's shown in the sidebar's place; a result shows in the active pane, and Open in a new tab
//! puts them all in a tab of their own.

use crate::scrollbar::Scrollbars;
use std::sync::Arc;

use crate::icons::Icon;
use crate::text_field::{FieldEvent, TextField};
use crate::theme::theme;
use crate::widgets::{icon, icon_button};
use ferry_core::device::{dirname, Entry};
use gpui::{
    div, prelude::*, px, uniform_list, Context, Entity, EventEmitter, Focusable, SharedString,
    Subscription, Window,
};

/// Files fsd is asked for at a time.
const PAGE: u32 = 200;

pub enum SearchEvent {
    Close,
    /// Show this file of the computer's (selected, in its folder), or this folder.
    Show {
        path: String,
        dir: bool,
    },
    /// Open what was found in a new tab: the search, the results, and whether they're all.
    OpenTab {
        query: String,
        found: Vec<Entry>,
        complete: bool,
    },
}

pub struct SearchView {
    field: Entity<TextField>,
    query: String,
    /// Shared with the list being drawn, so a render doesn't copy it.
    found: Arc<Vec<Entry>>,
    /// Where fsd's next page starts; None when there's no more.
    next: Option<u32>,
    note: Option<(String, bool)>,
    asked: u64,
    busy: bool,
    focus_first: bool,
    _sub: Subscription,
}

impl EventEmitter<SearchEvent> for SearchView {}

impl SearchView {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let field = cx.new(|cx| {
            let mut f = TextField::new("", 0..0, cx);
            f.set_hint("Find on this computer with fsd: words in the name, ext:pdf, size:>10mb…");
            f
        });
        let sub = cx.subscribe(&field, |this, _, ev: &FieldEvent, cx| match ev {
            FieldEvent::Changed(t) | FieldEvent::Submit(t) => {
                let t = t.trim().to_string();
                this.find(t, cx)
            }
            FieldEvent::Cancel => cx.emit(SearchEvent::Close),
        });
        SearchView {
            field,
            query: String::new(),
            found: Arc::new(vec![]),
            next: None,
            note: None,
            asked: 0,
            busy: false,
            focus_first: true,
            _sub: sub,
        }
    }

    /// Asks fsd for `q` from the start; only the newest answer is shown.
    fn find(&mut self, q: String, cx: &mut Context<Self>) {
        if q == self.query && !self.found.is_empty() {
            return;
        }
        self.query = q.clone();
        self.found = Arc::new(vec![]);
        self.next = None;
        self.note = None;
        if q.is_empty() {
            // Whatever was asked before is dropped when it comes in, and isn't waited for.
            self.asked += 1;
            self.busy = false;
            cx.notify();
            return;
        }
        self.page(0, cx);
    }

    fn page(&mut self, offset: u32, cx: &mut Context<Self>) {
        self.asked += 1;
        let asked = self.asked;
        self.busy = true;
        cx.notify();
        let q = self.query.clone();
        cx.spawn(async move |this, cx| {
            let got = cx
                .background_executor()
                .spawn(async move { find(&q, offset) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.asked != asked {
                    return;
                }
                this.busy = false;
                match got {
                    Ok((entries, next)) => {
                        Arc::make_mut(&mut this.found).extend(entries);
                        this.next = next;
                        if this.found.is_empty() {
                            this.note = Some(("Nothing found.".into(), false));
                        }
                    }
                    Err(e) => this.note = Some((e, true)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Gives the keyboard to the search box when next drawn.
    pub fn focus_field(&mut self, cx: &mut Context<Self>) {
        self.focus_first = true;
        cx.notify();
    }

    fn more(&mut self, cx: &mut Context<Self>) {
        if let (Some(at), false) = (self.next, self.busy) {
            self.page(at, cx);
        }
    }
}

#[cfg(feature = "fsd")]
pub(crate) fn find(q: &str, offset: u32) -> Result<(Vec<Entry>, Option<u32>), String> {
    let f = ferry_core::fsd::find(q, offset, PAGE)?;
    Ok((f.entries, f.next))
}

#[cfg(not(feature = "fsd"))]
pub(crate) fn find(_: &str, _: u32) -> Result<(Vec<Entry>, Option<u32>), String> {
    let _ = PAGE;
    Err("This build can't search with fsd: build it with --features fsd.".into())
}

impl Render for SearchView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        if std::mem::take(&mut self.focus_first) {
            window.focus(&self.field.focus_handle(cx));
        }
        let found = Arc::clone(&self.found);
        let n = found.len();
        let count = match (n, self.next.is_some(), self.busy) {
            (_, _, true) => "Finding…".to_string(),
            (0, _, false) => String::new(),
            (n, true, false) => format!("The first {n} found"),
            (n, false, false) => format!("{n} found"),
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(t.side)
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .h(px(36.))
                    .child(div().flex_1().text_xs().text_color(t.muted).child("SEARCH"))
                    .child(icon_button(
                        "search-close",
                        Icon::Close,
                        "Close the search: the folders again",
                        true,
                        t,
                        cx.listener(|_, _, _, cx| cx.emit(SearchEvent::Close)),
                    )),
            )
            .child(div().px_2().flex().flex_col().child(self.field.clone()))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .py_1()
                    .border_b_1()
                    .border_color(t.line)
                    .child(div().flex_1().text_xs().text_color(t.muted).child(count))
                    .child(icon_button(
                        "search-tab",
                        Icon::Plus,
                        "Open in a new tab",
                        true,
                        t,
                        cx.listener(|this, _, _, cx| {
                            if !this.found.is_empty() {
                                cx.emit(SearchEvent::OpenTab {
                                    query: this.query.clone(),
                                    found: this.found.to_vec(),
                                    complete: this.next.is_none(),
                                })
                            }
                        }),
                    )),
            )
            .child(
                uniform_list(
                    "search-found",
                    n,
                    cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                        let t = theme(cx);
                        if range.end + 20 >= n {
                            this.more(cx);
                        }
                        range
                            .map(|i| {
                                let e = &found[i];
                                let (path, dir) = (e.path.clone(), e.dir);
                                div()
                                    .id(("found", i))
                                    .w_full()
                                    .h(px(40.))
                                    .px_2()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap_2()
                                    .hover(|s| s.bg(t.hover))
                                    .child(icon(
                                        if dir { Icon::Folder } else { Icon::File },
                                        if dir { t.accent } else { t.muted },
                                    ))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .flex()
                                            .flex_col()
                                            .child(
                                                div()
                                                    .truncate()
                                                    .child(SharedString::from(e.name.clone())),
                                            )
                                            .child(
                                                div()
                                                    .truncate()
                                                    .text_xs()
                                                    .text_color(t.muted)
                                                    .child(SharedString::from(
                                                        ferry_core::platform::shown(&dirname(
                                                            &e.path,
                                                        )),
                                                    )),
                                            ),
                                    )
                                    .on_click(cx.listener(move |_, _, _, cx| {
                                        cx.emit(SearchEvent::Show {
                                            path: path.clone(),
                                            dir,
                                        })
                                    }))
                            })
                            .collect::<Vec<_>>()
                    }),
                )
                .flex_1()
                .scrollbars(),
            )
            // Notices are at the bottom.
            .when_some(self.note.clone(), |d, (w, bad)| {
                d.child(
                    div()
                        .px_3()
                        .py_1()
                        .text_xs()
                        .text_color(if bad { t.danger } else { t.muted })
                        .child(w),
                )
            })
    }
}
