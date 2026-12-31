//! The Editor view's Timeline, as VS Code's: under the tree, the saves kept in the local history
//! (`ferry_core::local_history`) of the file shown, newest first. One clicked is compared with
//! the editor's text in place of the editor (`ferry_core::diff`), lines gone in red and added in
//! green; it's put back in the editor as a change of its own (Undo brings back what was there),
//! or forgotten.

use super::*;
use crate::diff_view::{DiffDoc, DiffEvent, DiffView};
use crate::scrollbar::Scrollbars;
use crate::scrollbar::WheelOnAxis;
use crate::widgets::Named as _;
use ferry_core::diff;
use ferry_core::local_history::{self, Resource};

/// The Timeline's state: open or folded (as it starts), whose saves it lists, and them.
#[derive(Default)]
pub(super) struct Timeline {
    open: bool,
    of: Option<Resource>,
    entries: Vec<local_history::Entry>,
    /// Counts the lists asked for, so an answer for another file is dropped.
    asked: u64,
    /// A save compared with the editor's text, in place of the editor.
    compare: Option<Compare>,
}

/// A save compared with the editor's text as it was when asked.
struct Compare {
    of: Resource,
    entry: local_history::Entry,
    /// Every line, not only those around the changes.
    whole: bool,
    /// None while it's worked out; Err when the save couldn't be read.
    diff: Option<Result<Entity<DiffView>, String>>,
    /// Lines added and gone, once worked out.
    counts: (usize, usize),
    /// Counts comparisons asked for, so an older answer is dropped.
    asked: u64,
}

impl Timeline {
    /// Listed again when next drawn: a save was just kept.
    pub(super) fn stale(&mut self) {
        self.of = None;
    }
}

use crate::folder::ago;

impl Pane {
    /// The file shown in the editor, as its local history knows it.
    fn timeline_file(&self, cx: &App) -> Option<Resource> {
        self.doc().map(|ed| ed.read(cx).history_of())
    }

    /// Lists the saves of the file shown, when it isn't the one listed.
    pub(super) fn follow_timeline(&mut self, cx: &mut Context<Self>) {
        let want = self.timeline_file(cx);
        if want == self.timeline.of {
            return;
        }
        self.timeline.of = want.clone();
        self.timeline.entries.clear();
        self.timeline.asked += 1;
        let Some(r) = want else {
            return;
        };
        let asked = self.timeline.asked;
        cx.spawn(async move |this, cx| {
            let list = cx
                .background_executor()
                .spawn(async move { local_history::entries(&r) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.timeline.asked == asked {
                    this.timeline.entries = list;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Puts save `e` back in the editor.
    fn put_back(&mut self, e: local_history::Entry, cx: &mut Context<Self>) {
        let (Some(r), Some(ed)) = (self.timeline.of.clone(), self.doc().cloned()) else {
            return;
        };
        cx.spawn(async move |this, cx| {
            let read = cx
                .background_executor()
                .spawn({
                    let (r, e) = (r.clone(), e.clone());
                    async move { local_history::read(&r, &e) }
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                // Still the file it was asked for.
                if ed.read(cx).history_of() != r {
                    return;
                }
                match read {
                    Ok(text) => {
                        let when = crate::folder::date(e.time);
                        ed.update(cx, |ed, cx| ed.put_back(text, &when, cx));
                    }
                    Err(why) => this.tell(why, true, cx),
                }
            });
        })
        .detach();
    }

    /// Compares save `e` with the editor's text now, in place of the editor; `whole` keeps every
    /// line rather than folding those far from a change.
    fn compare_save(&mut self, e: local_history::Entry, whole: bool, cx: &mut Context<Self>) {
        let (Some(r), Some(ed)) = (self.timeline.of.clone(), self.doc().cloned()) else {
            return;
        };
        let now = ed.read(cx).text.read(cx).all_text();
        let asked = self.timeline.compare.as_ref().map_or(0, |c| c.asked) + 1;
        self.timeline.compare = Some(Compare {
            of: r.clone(),
            entry: e.clone(),
            whole,
            diff: None,
            counts: (0, 0),
            asked,
        });
        cx.notify();
        cx.spawn(async move |this, cx| {
            let got = cx
                .background_executor()
                .spawn(async move {
                    let old = local_history::read(&r, &e)?;
                    let old = old
                        .strip_prefix('\u{feff}')
                        .unwrap_or(&old)
                        .replace("\r\n", "\n");
                    let keep = if whole { usize::MAX } else { diff::CONTEXT };
                    let name = r.path.rsplit('/').next().unwrap_or(&r.path).to_string();
                    let mut d = diff::lines_with(&old, &now, keep);
                    if d.added == 0 && d.gone == 0 && !whole {
                        d = diff::lines_with(&old, &now, usize::MAX);
                    }
                    Ok(DiffDoc::of_diff(&name, d))
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if let Some(c) = this.timeline.compare.as_mut().filter(|c| c.asked == asked) {
                    c.counts = got.as_ref().map_or((0, 0), |d| (d.added(), d.gone()));
                    c.diff = Some(got.map(|d| {
                        let v = cx.new(|cx| DiffView::new(d, cx));
                        cx.subscribe(&v, |_, _, _: &DiffEvent, cx| cx.emit(PaneEvent::Moved))
                            .detach();
                        v
                    }));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// The comparison of a save with the editor's text, while it's open for the file shown.
    pub(super) fn compare_view(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let c = self.timeline.compare.as_ref()?;
        if Some(&c.of) != self.timeline_file(cx).as_ref() {
            return None;
        }
        let t = theme(cx);
        let (entry, whole) = (c.entry.clone(), c.whole);
        let same = matches!(c.diff, Some(Ok(_))) && c.counts == (0, 0);
        let counts = match (&c.diff, c.counts) {
            (Some(Ok(_)), (0, 0)) => "the same as now".to_string(),
            (Some(Ok(_)), (a, g)) => format!("+{a}  −{g}"),
            _ => String::new(),
        };
        let back = entry.clone();
        let other = entry.clone();
        let bar = div()
            .flex_none()
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .px_3()
            .h(px(36.))
            .border_b_1()
            .border_color(t.line)
            .child(div().flex_1().min_w_0().truncate().child(format!(
                "{} {} ↔ the editor now",
                entry.source,
                crate::folder::date(entry.time)
            )))
            .child(div().text_xs().text_color(t.muted).child(counts))
            .when(!same, |d| {
                d.child(word_button(
                    "compare-whole",
                    None,
                    if whole { "Changes only" } else { "Whole file" },
                    false,
                    t,
                    cx.listener(move |this, _, _, cx| this.compare_save(other.clone(), !whole, cx)),
                ))
            })
            .children(self.doc().map(|ed| {
                let now = Half::File(ed.read(cx).path().to_string());
                let what =
                    Opening::Compare(Half::Save(c.of.clone().into(), entry.clone().into()), now);
                icon_button(
                    "compare-pane",
                    Icon::Split,
                    "Compare with the saved file in a pane of its own",
                    true,
                    t,
                    cx.listener(move |_, _, _, cx| cx.emit(PaneEvent::OpenOne(what.clone()))),
                )
            }))
            .child(word_button(
                "compare-back",
                Some(Icon::Restore),
                "Put this save back",
                false,
                t,
                cx.listener(move |this, _, _, cx| {
                    this.timeline.compare = None;
                    this.put_back(back.clone(), cx)
                }),
            ))
            .child(icon_button(
                "compare-close",
                Icon::Close,
                "Close the comparison",
                true,
                t,
                cx.listener(|this, _, _, cx| {
                    this.timeline.compare = None;
                    cx.notify();
                }),
            ));
        let body = match &c.diff {
            None => note_in(t, "Comparing…"),
            Some(Err(why)) => note_in(t, why),
            Some(Ok(v)) => div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .child(v.clone())
                .into_any_element(),
        };
        Some(
            div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .bg(t.bg)
                .child(bar)
                .child(body)
                .into_any_element(),
        )
    }

    /// Forgets save `e`.
    fn forget_save(&mut self, e: local_history::Entry, cx: &mut Context<Self>) {
        let Some(r) = self.timeline.of.clone() else {
            return;
        };
        self.timeline.entries.retain(|x| x.id != e.id);
        cx.notify();
        cx.background_executor()
            .spawn(async move {
                if let Err(why) = local_history::remove(&r, &e) {
                    eprintln!("Couldn't forget that save: {why}");
                }
            })
            .detach();
    }

    /// The Timeline under the tree, while a text file is shown.
    pub(super) fn timeline_view(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        self.timeline.of.as_ref()?;
        let t = theme(cx);
        let open = self.timeline.open;
        let n = self.timeline.entries.len();
        // The save compared now, marked in the list.
        let shown_id = self
            .timeline
            .compare
            .as_ref()
            .filter(|c| Some(&c.of) == self.timeline.of.as_ref())
            .map(|c| c.entry.id.clone());
        let head = div()
            .id("timeline-head")
            .debug_selector(|| "timeline-head".into())
            .fold_named("Timeline", open)
            .flex()
            .flex_row()
            .items_center()
            .gap_1()
            .px_2()
            .py_1()
            .text_xs()
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .text_color(t.muted)
            .cursor_pointer()
            .hover(|s| s.bg(t.hover))
            .child(icon(if open { Icon::Down } else { Icon::Right }, t.muted))
            .child("TIMELINE")
            .when(n > 0, |d| {
                d.child(div().text_color(t.subtle).child(format!("{n}")))
            })
            .on_click(cx.listener(|this, _, _, cx| {
                this.timeline.open = !this.timeline.open;
                cx.notify();
            }));
        let rows = self.timeline.entries.iter().enumerate().map(|(i, e)| {
            let group: SharedString = format!("timeline-row-{i}").into();
            let tip: SharedString = format!(
                "{} {}, {}",
                e.source,
                crate::folder::date(e.time),
                crate::folder::human_size(e.size)
            )
            .into();
            let (back, gone) = (e.clone(), e.clone());
            div()
                .id(("timeline-row", i))
                .named(gpui::Role::Button, tip.clone())
                .reached()
                .group(group.clone())
                .flex()
                .flex_row()
                .items_center()
                .gap_1()
                .h(px(24.))
                .pl(px(22.))
                .pr_1()
                .rounded(crate::theme::size::r6())
                .text_sm()
                .hover(|s| s.bg(t.hover))
                .tooltip(move |_, cx| crate::widgets::Tip::view(tip.clone(), cx))
                .cursor_pointer()
                .when(shown_id.as_deref() == Some(e.id.as_str()), |d| {
                    d.bg(t.selected)
                })
                .on_click({
                    let e = e.clone();
                    cx.listener(move |this, _, _, cx| this.compare_save(e.clone(), false, cx))
                })
                .child(div().flex_1().min_w_0().truncate().child(e.source.clone()))
                .child(div().text_xs().text_color(t.subtle).child(ago(e.time)))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .flex_none()
                        .opacity(0.)
                        .group_hover(group, |s| s.opacity(1.))
                        .child(icon_button(
                            ("timeline-back", i),
                            Icon::Restore,
                            "Put this save back in the editor",
                            true,
                            t,
                            cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.put_back(back.clone(), cx)
                            }),
                        ))
                        .child(icon_button(
                            ("timeline-forget", i),
                            Icon::Close,
                            "Forget this save",
                            true,
                            t,
                            cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.forget_save(gone.clone(), cx)
                            }),
                        )),
                )
        });
        let body = if n == 0 {
            div()
                .px_3()
                .py_1()
                .text_xs()
                .text_color(t.subtle)
                .child(if crate::settings::prefs(cx).local_history {
                    "No saves kept yet: each save of this file is kept here."
                } else {
                    "Keeping saves is off (Settings > General)."
                })
                .into_any_element()
        } else {
            div()
                .id("timeline-rows")
                .max_h(px(200.))
                .overflow_y_scroll()
                .wheel_on_axis()
                .px_1()
                .pb_1()
                .children(rows)
                .scrollbars()
                .into_any_element()
        };
        Some(
            div()
                .flex_none()
                .flex()
                .flex_col()
                .border_t_1()
                .border_color(t.line)
                .child(head)
                .when(open, |d| d.child(body))
                .into_any_element(),
        )
    }
}

/// Words in place of the comparison.
pub(super) fn note_in(t: Theme, words: &str) -> gpui::AnyElement {
    div()
        .id("note")
        .role(gpui::Role::Status)
        .aria_label(words.to_string())
        .flex_1()
        .p_4()
        .text_color(t.muted)
        .child(words.to_string())
        .into_any_element()
}
