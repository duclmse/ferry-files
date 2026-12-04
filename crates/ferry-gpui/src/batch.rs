//! Renaming several items at once (the Tauri app's `src/app/batch.rs`; F2 with more than one
//! picked): find and replace, a name pattern with numbering and dates, and case. The preview shows
//! each new name and anything wrong with it before anything is renamed. The rules are
//! ferry-core's (`rename`).

use crate::icons::Icon;
use crate::scrollbar::Scrollbars;
use crate::text_field::{FieldEvent, TextField};
use crate::theme::theme;
use crate::widgets::{check_box, icon, icon_button, word_button};
use ferry_core::device::{dirname, Device, Entry};
use ferry_core::rename::{self, Row, Rule, CASES};
use ferry_core::undo::Undo;
use gpui::{
    div, prelude::*, px, uniform_list, Context, Entity, EventEmitter, Focusable, SharedString,
    Subscription, Window,
};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

pub enum BatchEvent {
    Close,
    /// Renamed: panes showing `dir` on `src` list it again, and this can be undone.
    Done {
        src: String,
        dir: String,
        what: String,
        undo: Option<Undo>,
        error: Option<String>,
    },
}

pub struct BatchView {
    src: String,
    dev: Arc<Device>,
    items: Vec<Entry>,
    /// By folder, the lower-cased names of what else is there.
    taken: HashMap<String, HashSet<String>>,
    find: Entity<TextField>,
    with: Entity<TextField>,
    template: Entity<TextField>,
    start: Entity<TextField>,
    rule: Rule,
    rows: Result<Vec<Row>, String>,
    busy: bool,
    /// Give the keyboard to Find when next drawn.
    focus_first: bool,
    _subs: Vec<Subscription>,
}

impl EventEmitter<BatchEvent> for BatchView {}

impl BatchView {
    /// For `items` (all in folders on `src`), with `names` the names in their folder.
    pub fn new(
        src: String,
        dev: Arc<Device>,
        items: Vec<Entry>,
        names: Vec<String>,
        cx: &mut Context<Self>,
    ) -> Self {
        let field = |text: &str, hint: &'static str, cx: &mut Context<Self>| {
            cx.new(|cx| {
                let mut f = TextField::new(text, 0..text.len(), cx);
                f.set_hint(hint);
                f
            })
        };
        let find = field("", "Find", cx);
        let with = field("", "Replace with", cx);
        let template = field("{name}", "New name: {name}, {n}, {n:3}, {date}", cx);
        let start = field("1", "First number", cx);
        let subs = [&find, &with, &template, &start]
            .into_iter()
            .map(|f| {
                cx.subscribe(f, |this, _, ev: &FieldEvent, cx| match ev {
                    FieldEvent::Changed(_) => this.again(cx),
                    FieldEvent::Submit(_) => this.run(cx),
                    FieldEvent::Cancel => cx.emit(BatchEvent::Close),
                })
            })
            .collect();
        let mut taken: HashMap<String, HashSet<String>> = HashMap::new();
        let picked: HashSet<&str> = items.iter().map(|e| e.name.as_str()).collect();
        if let Some(dir) = items.first().map(|e| dirname(&e.path)) {
            taken.insert(
                dir,
                names
                    .iter()
                    .filter(|n| !picked.contains(n.as_str()))
                    .map(|n| n.to_lowercase())
                    .collect(),
            );
        }
        let mut this = BatchView {
            src,
            dev,
            items,
            taken,
            find,
            with,
            template,
            start,
            rule: Rule {
                template: "{name}".into(),
                start: 1,
                ..Default::default()
            },
            rows: Ok(vec![]),
            busy: false,
            focus_first: true,
            _subs: subs,
        };
        this.again(cx);
        this
    }

    /// The new names again, from what's typed.
    /// Starts with `words` in Find (the filter's, for ⌘R).
    pub fn find_words(&mut self, words: &str, cx: &mut Context<Self>) {
        if !words.is_empty() {
            self.find.update(cx, |f, cx| f.set_text(words, cx));
            self.again(cx);
        }
    }

    fn again(&mut self, cx: &mut Context<Self>) {
        self.rule.find = self.find.read(cx).text().to_string();
        self.rule.replace = self.with.read(cx).text().to_string();
        self.rule.template = self.template.read(cx).text().to_string();
        self.rule.start = self.start.read(cx).text().trim().parse().unwrap_or(1);
        self.rows = rename::plan(&self.items, &self.rule, &self.taken);
        cx.notify();
    }

    fn flip(&mut self, f: fn(&mut Rule), cx: &mut Context<Self>) {
        f(&mut self.rule);
        self.again(cx);
    }

    fn ready(&self) -> bool {
        matches!(&self.rows, Ok(rows) if rows.iter().all(|r| r.problem.is_none())
            && rows.iter().any(|r| r.new != r.entry.name))
    }

    fn run(&mut self, cx: &mut Context<Self>) {
        if !self.ready() || self.busy {
            return;
        }
        let Ok(rows) = &self.rows else { return };
        let items: Vec<(String, String)> = rows
            .iter()
            .filter(|r| r.new != r.entry.name)
            .map(|r| (r.entry.path.clone(), r.new.clone()))
            .collect();
        let dir = items.first().map(|i| dirname(&i.0)).unwrap_or_default();
        self.busy = true;
        cx.notify();
        let dev = self.dev.clone();
        let src = self.src.clone();
        cx.spawn(async move |this, cx| {
            let (done, error) = cx
                .background_executor()
                .spawn(async move { rename::rename_all(&dev, items) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                let n = done.len();
                let undo = (n > 0).then(|| Undo::Renames {
                    src: src.clone(),
                    items: done,
                });
                cx.emit(BatchEvent::Done {
                    src,
                    dir,
                    what: format!("Renamed {n} item{}", if n == 1 { "" } else { "s" }),
                    undo,
                    error,
                });
            });
        })
        .detach();
    }
}

impl Render for BatchView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        if std::mem::take(&mut self.focus_first) {
            window.focus(&self.find.focus_handle(cx));
        }
        let toggle = |id: &'static str, on: bool, words: &'static str, f: fn(&mut Rule)| {
            div()
                .id(id)
                .flex()
                .flex_row()
                .items_center()
                .gap_1()
                .child(check_box(on, t))
                .child(words)
                .on_click(cx.listener(move |this, _, _, cx| this.flip(f, cx)))
        };
        let r = &self.rule;
        let toggles = div()
            .flex()
            .flex_row()
            .flex_wrap()
            .gap_3()
            .child(toggle(
                "b-pattern",
                r.pattern,
                "Pattern (regular expression)",
                |r| r.pattern = !r.pattern,
            ))
            .child(toggle("b-case", r.match_case, "Match case", |r| {
                r.match_case = !r.match_case
            }))
            .child(toggle("b-word", r.whole_word, "Whole words", |r| {
                r.whole_word = !r.whole_word
            }))
            .child(toggle("b-keep", r.keep_case, "Keep the case", |r| {
                r.keep_case = !r.keep_case
            }));
        let cases = div()
            .flex()
            .flex_row()
            .gap_1()
            .children(CASES.iter().enumerate().map(|(i, words)| {
                let on = self.rule.case == i;
                div()
                    .id(("b-recase", i))
                    .px_2()
                    .h(px(24.))
                    .flex()
                    .items_center()
                    .rounded(crate::theme::size::r6())
                    .border_1()
                    .border_color(if on { t.accent } else { t.line_strong })
                    .when(on, |d| d.bg(t.selected))
                    .child(*words)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.rule.case = i;
                        this.again(cx);
                    }))
            }));
        let field = |f: &Entity<TextField>| div().flex_1().flex().flex_col().child(f.clone());
        let (rows, problem): (Vec<Row>, Option<String>) = match &self.rows {
            Ok(r) => (r.clone(), None),
            Err(e) => (vec![], Some(e.clone())),
        };
        let bad = rows.iter().filter(|r| r.problem.is_some()).count();
        let n = rows.len();
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(t.bg)
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .h(px(40.))
                    .border_b_1()
                    .border_color(t.line)
                    .child(icon(Icon::Rename, t.muted))
                    .child(div().text_base().child(format!("Rename {n} items")))
                    .child(div().flex_1())
                    .child(icon_button(
                        "batch-close",
                        Icon::Close,
                        "Close",
                        true,
                        t,
                        cx.listener(|_, _, _, cx| cx.emit(BatchEvent::Close)),
                    )),
            )
            .child(
                crate::text_field::tab_between(
                    div(),
                    vec![
                        self.find.clone(),
                        self.with.clone(),
                        self.template.clone(),
                        self.start.clone(),
                    ],
                )
                .p_4()
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .gap_2()
                        .child(field(&self.find))
                        .child(field(&self.with)),
                )
                .child(toggles)
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .gap_2()
                        .child(field(&self.template))
                        .child(
                            div()
                                .w(px(110.))
                                .flex()
                                .flex_col()
                                .child(self.start.clone()),
                        ),
                )
                .child(cases)
                .when_some(problem, |d, p| d.child(div().text_color(t.danger).child(p)))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .child(word_button(
                            "batch-run",
                            Some(Icon::Rename),
                            if self.busy { "Renaming…" } else { "Rename" },
                            self.ready(),
                            t,
                            cx.listener(|this, _, _, cx| this.run(cx)),
                        ))
                        .when(bad > 0, |d| {
                            d.child(div().text_color(t.danger).child(format!(
                                "{bad} new name{} can't be used: see below.",
                                if bad == 1 { "" } else { "s" }
                            )))
                        }),
                ),
            )
            .child(
                uniform_list(
                    "batch-rows",
                    n,
                    cx.processor(move |_, range: std::ops::Range<usize>, _, cx| {
                        let t = theme(cx);
                        range
                            .map(|i| {
                                let r = &rows[i];
                                let same = r.new == r.entry.name;
                                div()
                                    .w_full()
                                    .h(px(26.))
                                    .px_4()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap_2()
                                    .border_b_1()
                                    .border_color(t.line)
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .text_color(t.muted)
                                            .child(SharedString::from(r.entry.name.clone())),
                                    )
                                    .child("→")
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .when(same, |d| d.text_color(t.muted))
                                            .child(SharedString::from(r.new.clone())),
                                    )
                                    .when_some(r.problem.clone(), |d, p| {
                                        d.child(div().text_xs().text_color(t.danger).child(p))
                                    })
                            })
                            .collect::<Vec<_>>()
                    }),
                )
                .flex_1()
                .scrollbars(),
            )
    }
}
