//! The Editor view's Timeline, as VS Code's: under the tree, the saves kept in the local history
//! (`ferry_core::local_history`) of the file shown, newest first. One is put back in the editor
//! as a change of its own (Undo brings back what was there), or forgotten.

use super::*;
use crate::scrollbar::Scrollbars;
use ferry_core::local_history::{self, Resource};

/// The Timeline's state: open or folded, whose saves it lists, and them.
#[derive(Default)]
pub(super) struct Timeline {
    folded: bool,
    of: Option<Resource>,
    entries: Vec<local_history::Entry>,
    /// Counts the lists asked for, so an answer for another file is dropped.
    asked: u64,
}

impl Timeline {
    /// Listed again when next drawn: a save was just kept.
    pub(super) fn stale(&mut self) {
        self.of = None;
    }
}

/// "just now", "5 min ago", "3 h ago", then the date.
fn ago(secs: i64) -> String {
    let d = chrono::Utc::now().timestamp() - secs;
    match d {
        ..60 => "just now".into(),
        60..3600 => format!("{} min ago", d / 60),
        3600..86_400 => format!("{} h ago", d / 3600),
        _ => crate::folder::date(secs),
    }
}

impl Pane {
    /// The file shown in the editor, as its local history knows it.
    fn timeline_file(&self, cx: &App) -> Option<Resource> {
        self.doc().and_then(|ed| ed.read(cx).history_of())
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
                if ed.read(cx).history_of().as_ref() != Some(&r) {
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
        let folded = self.timeline.folded;
        let n = self.timeline.entries.len();
        let head = div()
            .id("timeline-head")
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
            .child(icon(
                if folded {
                    Icon::Forward
                } else {
                    Icon::ChevDown
                },
                t.muted,
            ))
            .child("TIMELINE")
            .when(n > 0, |d| {
                d.child(div().text_color(t.subtle).child(format!("{n}")))
            })
            .on_click(cx.listener(|this, _, _, cx| {
                this.timeline.folded = !this.timeline.folded;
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
                .when(!folded, |d| d.child(body))
                .into_any_element(),
        )
    }
}
