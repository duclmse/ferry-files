//! Renaming several items at once (F2 with more than one picked): finds and replaces, one after
//! another, a name pattern with numbering and dates, and case. The preview shows each new name and
//! anything wrong with it before anything is renamed. The rules are ferry-core's (`rename`).

use crate::icons::Icon;
use crate::scrollbar::Scrollbars;
use crate::split::{self, From, Part};
use crate::text_field::{FieldEvent, TextField};
use crate::theme::theme;
use crate::widgets::{
    check_box, field_box, icon, icon_button, search_box, toggle_button, word_button,
};
use ferry_core::device::{Device, Entry, dirname};
use ferry_core::rename::{self, CASES, Row, Rule, Swap};
use ferry_core::undo::Undo;
use gpui::{
    Context, Entity, EventEmitter, Focusable, SharedString, Subscription, Window, div, prelude::*,
    px, uniform_list,
};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// The room between a name and its new one, for the arrow.
const ARROW_W: f32 = 28.;

/// The names as they are, beside the new ones: their share of the width.
const NOW: Part = Part {
    key: "batch-now",
    from: From::Share,
    min: 120.,
    rest: 0.,
};

pub enum BatchEvent {
    Close,
    /// Renamed on `src`: panes showing them list them again, and this can be undone.
    Done {
        src: String,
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
    /// The find and replace lines; their options are `rule.swaps`, in the same order.
    swaps: Vec<SwapFields>,
    template: Entity<TextField>,
    start: Entity<TextField>,
    rule: Rule,
    rows: Result<Vec<Row>, String>,
    busy: bool,
    /// List only the items the rename changes (and those whose new name can't be used).
    changed_only: bool,
    /// Give the keyboard to Find when next drawn.
    focus_first: bool,
    _subs: Vec<Subscription>,
}

/// One find and replace line's fields.
struct SwapFields {
    find: Entity<TextField>,
    with: Entity<TextField>,
    _subs: [Subscription; 2],
}

/// A field of the dialog; a bare one is drawn in a box with its options.
fn field(
    text: &str,
    hint: &'static str,
    bare: bool,
    cx: &mut Context<BatchView>,
) -> Entity<TextField> {
    cx.new(|cx| {
        let mut f = TextField::new(text, 0..text.len(), cx);
        f.set_hint(hint);
        if bare {
            f.set_bare();
        }
        f
    })
}

fn watch(f: &Entity<TextField>, cx: &mut Context<BatchView>) -> Subscription {
    cx.subscribe(f, |this, _, ev: &FieldEvent, cx| match ev {
        FieldEvent::Changed(_) => this.again(cx),
        FieldEvent::Submit(_) => this.run(cx),
        FieldEvent::Cancel => cx.emit(BatchEvent::Close),
    })
}

fn swap_fields(cx: &mut Context<BatchView>) -> SwapFields {
    let find = field("", "Find", true, cx);
    let with = field("", "Replace with", true, cx);
    let _subs = [watch(&find, cx), watch(&with, cx)];
    SwapFields { find, with, _subs }
}

impl EventEmitter<BatchEvent> for BatchView {}

impl BatchView {
    /// For `items` (all on `src`, in the folder `at` or in folders under it), with `names` the
    /// names in `at`.
    pub fn new(
        src: String,
        dev: Arc<Device>,
        items: Vec<Entry>,
        at: &str,
        names: Vec<String>,
        cx: &mut Context<Self>,
    ) -> Self {
        let swaps = vec![swap_fields(cx)];
        let template = field("{name}", "New name: {name}, {n}, {n:3}, {date}", true, cx);
        let start = field("1", "First number", false, cx);
        let subs = vec![watch(&template, cx), watch(&start, cx)];
        let picked: HashSet<&str> = items
            .iter()
            .filter(|e| dirname(&e.path) == at)
            .map(|e| e.name.as_str())
            .collect();
        let others: HashSet<String> = names
            .iter()
            .filter(|n| !picked.contains(n.as_str()))
            .map(|n| n.to_lowercase())
            .collect();
        let taken = HashMap::from([(at.to_string(), others)]);
        let mut this = BatchView {
            src,
            dev,
            items,
            taken,
            swaps,
            template,
            start,
            rule: Rule {
                swaps: vec![Swap::default()],
                template: "{name}".into(),
                start: 1,
                ..Default::default()
            },
            rows: Ok(vec![]),
            busy: false,
            changed_only: false,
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
            if let Some(s) = self.swaps.first() {
                s.find.update(cx, |f, cx| f.set_text(words, cx));
            }
            self.again(cx);
        }
    }

    fn again(&mut self, cx: &mut Context<Self>) {
        for (f, s) in self.swaps.iter().zip(&mut self.rule.swaps) {
            s.find = f.find.read(cx).text().to_string();
            s.replace = f.with.read(cx).text().to_string();
        }
        self.rule.template = self.template.read(cx).text().to_string();
        self.rule.start = self.start.read(cx).text().trim().parse().unwrap_or(1);
        self.rows = rename::plan(&self.items, &self.rule, &self.taken);
        cx.notify();
    }

    /// Turns an option of the `i`th find and replace on or off.
    fn flip(&mut self, i: usize, f: fn(&mut Swap), cx: &mut Context<Self>) {
        if let Some(s) = self.rule.swaps.get_mut(i) {
            f(s);
        }
        self.again(cx);
    }

    /// A new find and replace line after the `i`th, with the keyboard in its Find.
    fn add_swap(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let at = (i + 1).min(self.swaps.len());
        let fields = swap_fields(cx);
        window.focus(&fields.find.focus_handle(cx), cx);
        self.swaps.insert(at, fields);
        self.rule.swaps.insert(at, Swap::default());
        self.again(cx);
    }

    /// Takes the `i`th find and replace line away (not the last one left).
    fn remove_swap(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.swaps.len() < 2 || i >= self.swaps.len() {
            return;
        }
        self.swaps.remove(i);
        self.rule.swaps.remove(i);
        let next = &self.swaps[i.min(self.swaps.len() - 1)];
        window.focus(&next.find.focus_handle(cx), cx);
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
        let me = cx.entity().downgrade();
        let places = [(self.dev.clone(), items[0].0.clone())];
        let go = move |cx: &mut gpui::App| {
            let _ = me.update(cx, |this, cx| this.run(cx));
        };
        if crate::ask::signed::first(&places, cx, go) {
            return;
        }
        self.busy = true;
        cx.notify();
        let dev = self.dev.clone();
        let src = self.src.clone();
        // Videos playing them let go first, and play on at their new names.
        let mut held = false;
        for (path, _) in &items {
            held |= crate::player::let_go_of(&dev, path, cx);
        }
        let olds: Vec<String> = items.iter().map(|(p, _)| p.clone()).collect();
        let followed = dev.clone();
        cx.spawn(async move |this, cx| {
            let (done, error) = cx
                .background_executor()
                .spawn(async move {
                    crate::player::settle(held);
                    rename::rename_all(&dev, items)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                // Each followed once: a player that went on already isn't moved again by a name
                // another item had.
                crate::player::follow_all(&followed, &done, cx);
                for old in &olds {
                    crate::player::follow(&followed, old, old, cx);
                }
                this.busy = false;
                let n = done.len();
                let undo = (n > 0).then(|| Undo::Renames {
                    src: src.clone(),
                    items: done,
                });
                cx.emit(BatchEvent::Done {
                    src,
                    what: format!("Renamed {n} item{}", if n == 1 { "" } else { "s" }),
                    undo,
                    error,
                });
            });
        })
        .detach();
    }
}

/// Whether the rename does something to `r`'s item: a new name, or one that can't be used.
fn applies(r: &Row) -> bool {
    r.new != r.entry.name || r.problem.is_some()
}

impl Render for BatchView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        if std::mem::take(&mut self.focus_first)
            && let Some(s) = self.swaps.first()
        {
            window.focus(&s.find.focus_handle(cx), cx);
        }
        // An option, in the box of the field it goes with.
        let toggle = |id: &'static str,
                      i: usize,
                      glyph: &'static str,
                      label: &'static str,
                      on: bool,
                      f: fn(&mut Swap)| {
            toggle_button(
                (id, i),
                glyph,
                label,
                on,
                t,
                cx.listener(move |this, _, _, cx| this.flip(i, f, cx)),
            )
        };
        let several = self.swaps.len() > 1;
        let lines: Vec<_> = self
            .swaps
            .iter()
            .zip(&self.rule.swaps)
            .enumerate()
            .map(|(i, (f, r))| {
                let find_box = search_box(&f.find, false, window, cx)
                    .flex_1()
                    .child(toggle("b-case", i, "Aa", "Match case", r.match_case, |r| {
                        r.match_case = !r.match_case
                    }))
                    .child(toggle(
                        "b-word",
                        i,
                        "ab",
                        "Match whole word",
                        r.whole_word,
                        |r| r.whole_word = !r.whole_word,
                    ))
                    .child(toggle(
                        "b-pattern",
                        i,
                        ".*",
                        "Use regular expression",
                        r.pattern,
                        |r| r.pattern = !r.pattern,
                    ));
                let with_box = field_box(&f.with, window, cx).flex_1().child(toggle(
                    "b-keep",
                    i,
                    "AB",
                    "Keep the case",
                    r.keep_case,
                    |r| r.keep_case = !r.keep_case,
                ));
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(find_box)
                    .child(with_box)
                    .child(icon_button(
                        ("b-add", i),
                        Icon::Plus,
                        "Add a find and replace after this one",
                        true,
                        t,
                        cx.listener(move |this, _, w, cx| this.add_swap(i, w, cx)),
                    ))
                    .child(icon_button(
                        ("b-remove", i),
                        Icon::Close,
                        "Remove this find and replace",
                        several,
                        t,
                        cx.listener(move |this, _, w, cx| this.remove_swap(i, w, cx)),
                    ))
            })
            .collect();
        // The case the names end up in: none chosen keeps it as it is.
        let case = self.rule.case;
        let template_box = field_box(&self.template, window, cx).flex_1().children(
            [(1usize, "abc"), (2, "ABC"), (3, "Abc")].map(|(k, glyph)| {
                toggle_button(
                    ("b-recase", k),
                    glyph,
                    format!("Make it {}", CASES[k]),
                    case == k,
                    t,
                    cx.listener(move |this, _, _, cx| {
                        this.rule.case = if this.rule.case == k { 0 } else { k };
                        this.again(cx);
                    }),
                )
            }),
        );
        let mut tab_order: Vec<Entity<TextField>> = self
            .swaps
            .iter()
            .flat_map(|s| [s.find.clone(), s.with.clone()])
            .collect();
        tab_order.extend([self.template.clone(), self.start.clone()]);
        let (rows, problem): (Vec<Row>, Option<String>) = match &self.rows {
            Ok(r) => (r.clone(), None),
            Err(e) => (vec![], Some(e.clone())),
        };
        let bad = rows.iter().filter(|r| r.problem.is_some()).count();
        let n = rows.len();
        let changing = rows.iter().filter(|r| applies(r)).count();
        let rows = if self.changed_only {
            rows.into_iter().filter(applies).collect()
        } else {
            rows
        };
        let shown = rows.len();
        let changed_only = self.changed_only;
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
                crate::text_field::tab_between(div(), tab_order)
                    .p_4()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .children(lines)
                    .child(
                        div().flex().flex_row().gap_2().child(template_box).child(
                            div()
                                .w(px(110.))
                                .flex()
                                .flex_col()
                                .child(self.start.clone()),
                        ),
                    )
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
                            })
                            .child(div().flex_1())
                            .child(
                                div()
                                    .id("batch-changed-only")
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap_2()
                                    .px_1()
                                    .rounded(crate::theme::size::r4())
                                    .cursor_pointer()
                                    .hover(|s| s.bg(t.hover))
                                    .child(check_box(changed_only, t))
                                    .child(format!("Only those that change ({changing} of {n})"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.changed_only = !this.changed_only;
                                        cx.notify();
                                    })),
                            ),
                    ),
            )
            .child(
                div()
                    .flex_none()
                    .px_4()
                    .border_b_1()
                    .border_color(t.line)
                    .child(
                        div()
                            .w_full()
                            .h(px(24.))
                            .flex()
                            .flex_row()
                            .items_center()
                            .text_xs()
                            .text_color(t.muted)
                            .child(
                                div()
                                    .flex_none()
                                    .w(gpui::relative(split::size(NOW.key, 0.5, cx)))
                                    .truncate()
                                    .child("Name now"),
                            )
                            .child(
                                split::edge(&NOW)
                                    .w(px(ARROW_W))
                                    .flex()
                                    .justify_center()
                                    .child(div().w(px(1.)).h_full().bg(t.line)),
                            )
                            .child(div().flex_1().min_w_0().truncate().child("New name"))
                            .on_drag_move(split::follow(NOW))
                            .on_drop(split::done),
                    ),
            )
            .child(
                uniform_list(
                    "batch-rows",
                    shown,
                    cx.processor(move |_, range: std::ops::Range<usize>, _, cx| {
                        let t = theme(cx);
                        let now = split::size(NOW.key, 0.5, cx);
                        range
                            .map(|i| {
                                let r = &rows[i];
                                let same = r.new == r.entry.name;
                                div()
                                    .w_full()
                                    .h(px(26.))
                                    .px_4()
                                    .hover(|s| s.bg(t.hover))
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .border_b_1()
                                    .border_color(t.line)
                                    .child(
                                        div()
                                            .flex_none()
                                            .w(gpui::relative(now))
                                            .truncate()
                                            .text_color(t.muted)
                                            .child(SharedString::from(r.entry.name.clone())),
                                    )
                                    .child(
                                        div()
                                            .flex_none()
                                            .w(px(ARROW_W))
                                            .flex()
                                            .justify_center()
                                            .child("→"),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .when(same, |d| d.text_color(t.muted))
                                            .child(SharedString::from(r.new.clone())),
                                    )
                                    .when_some(r.problem.clone(), |d, p| {
                                        d.child(
                                            div().ml_2().text_xs().text_color(t.danger).child(p),
                                        )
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_items_a_rename_changes_apply() {
        let entry = |name: &str| Entry {
            name: name.into(),
            path: format!("/d/{name}"),
            ..Default::default()
        };
        let rule = Rule {
            swaps: vec![Swap {
                find: "a".into(),
                replace: "b".into(),
                ..Default::default()
            }],
            template: "{name}".into(),
            start: 1,
            ..Default::default()
        };
        let taken = HashMap::from([("/d".to_string(), HashSet::from(["b2.txt".to_string()]))]);
        let items = [entry("a1.txt"), entry("c.txt"), entry("a2.txt")];
        let rows = rename::plan(&items, &rule, &taken).unwrap();
        let applying: Vec<&str> = rows
            .iter()
            .filter(|r| applies(r))
            .map(|r| r.entry.name.as_str())
            .collect();
        // c.txt stays as it is; a2.txt's new name is taken, which it lists.
        assert_eq!(applying, ["a1.txt", "a2.txt"]);
    }
}
