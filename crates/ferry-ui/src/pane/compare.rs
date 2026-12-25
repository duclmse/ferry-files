//! The marks while comparing with the other pane, and the bar above the files.

use super::*;
use crate::widgets::Named as _;

impl Pane {
    /// Marks for this folder's items against the other pane's (`transfer::Marks`), or None to
    /// stop comparing; `content` says whether files were compared by their bytes too.
    pub fn set_marks(
        &mut self,
        marks: Option<HashMap<String, &'static str>>,
        content: bool,
        cx: &mut Context<Self>,
    ) {
        self.cmp = marks.map(|m| (self.path.clone(), m));
        self.cmp_content = content;
        if self.cmp.is_none() {
            self.diff_only = false;
        }
        self.refilter();
        // The rows may be others now (differences only, other marks): the picked ones are stale.
        self.pick_none();
        self.cursor = None;
        cx.notify();
    }

    /// The marks for a sync (`set_marks`), with the items that are the same hidden or not.
    pub fn set_sync_marks(
        &mut self,
        marks: HashMap<String, &'static str>,
        diff_only: bool,
        cx: &mut Context<Self>,
    ) {
        self.diff_only = diff_only;
        self.set_marks(Some(marks), false, cx);
    }

    /// This pane's part of a sync, shown under its address bar; None to take it away.
    pub fn set_sync_bar(
        &mut self,
        bar: Option<Entity<crate::sync::SyncSide>>,
        cx: &mut Context<Self>,
    ) {
        self.sync_bar = bar;
        cx.notify();
    }

    pub fn has_sync_bar(&self) -> bool {
        self.sync_bar.is_some()
    }

    /// Hides the items that are the same on both sides, or shows them again.
    pub fn set_diff_only(&mut self, on: bool, cx: &mut Context<Self>) {
        self.diff_only = on;
        self.refilter();
        self.pick_none();
        self.cursor = None;
        cx.notify();
    }

    pub fn comparing(&self) -> bool {
        self.cmp.is_some()
    }

    /// The mark of an item of this folder, while comparing.
    pub(super) fn mark_of(&self, e: &Entry) -> Option<&'static str> {
        let (dir, m) = self.cmp.as_ref()?;
        if dirname(&e.path) != *dir {
            return None;
        }
        m.get(&e.name).copied()
    }

    /// The paths of the items marked `mark` (files only, unless `folders`).
    pub(super) fn marked(&self, mark: &str, folders: bool) -> Vec<String> {
        self.all
            .iter()
            .filter(|e| (folders || !e.dir) && self.mark_of(e) == Some(mark))
            .map(|e| e.path.clone())
            .collect()
    }

    /// Above the files while comparing: counts, Differences only, By content, and copying across.
    pub(super) fn compare_bar(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let (_, m) = self.cmp.as_ref().filter(|_| self.sync_bar.is_none())?;
        let t = theme(cx);
        let count = |mark: &str| m.values().filter(|x| **x == mark).count();
        let mut parts = vec![];
        for (mark, what) in [
            ("only", "only here"),
            ("newer", "newer here"),
            ("older", "older here"),
            ("differs", "different"),
            ("same", "the same"),
        ] {
            let n = count(mark);
            if n > 0 {
                parts.push(format!("{n} {what}"));
            }
        }
        let summary = if parts.is_empty() {
            "Both folders are empty.".to_string()
        } else {
            parts.join(" · ")
        };
        let only = self.marked("only", true);
        let newer = self.marked("newer", false);
        let toggle = |id: &'static str, on: bool, words: &'static str, tip: &'static str| {
            div()
                .id(id)
                .check_named(words, on)
                .flex()
                .flex_row()
                .items_center()
                .gap_1()
                .child(crate::widgets::check_box(on, t))
                .child(words)
                .tooltip(move |_, cx| crate::widgets::Tip::view(tip.into(), cx))
        };
        Some(
            div()
                .flex()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap_2()
                .px_2()
                .py_1()
                .border_b_1()
                .border_color(t.line)
                .text_sm()
                .child(
                    div()
                        .id("cmp-summary")
                        .text_color(t.muted)
                        .child(summary)
                        .tooltip(|_, cx| {
                            crate::widgets::Tip::view(
                                "Blue: only here. Green: newer here. Orange: older here. Red: \
                                 different. Faded: the same."
                                    .into(),
                                cx,
                            )
                        }),
                )
                .child(
                    toggle(
                        "cmp-diff",
                        self.diff_only,
                        "Differences only",
                        "Hide the items that are the same on both sides",
                    )
                    .on_click(
                        cx.listener(|this, _, _, cx| this.set_diff_only(!this.diff_only, cx)),
                    ),
                )
                .child(
                    toggle(
                        "cmp-content",
                        self.cmp_content,
                        "By content",
                        "Compare files of the same size byte by byte too (slower)",
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        cx.emit(PaneEvent::Compare(Some(!this.cmp_content)))
                    })),
                )
                .child(div().flex_1())
                .when(!only.is_empty(), |d| {
                    let n = only.len();
                    d.child(word_button(
                        "cmp-copy",
                        Some(Icon::Copy),
                        format!("Copy {n} only here across"),
                        false,
                        t,
                        cx.listener(move |_, _, _, cx| {
                            cx.emit(PaneEvent::ToOther {
                                paths: only.clone(),
                                moving: false,
                            })
                        }),
                    ))
                })
                .when(!newer.is_empty(), |d| {
                    let n = newer.len();
                    d.child(word_button(
                        "cmp-replace",
                        Some(Icon::Copy),
                        format!("Replace {n} older across"),
                        false,
                        t,
                        cx.listener(move |_, _, _, cx| {
                            cx.emit(PaneEvent::ReplaceOlder(newer.clone()))
                        }),
                    ))
                })
                .child(icon_button(
                    "cmp-again",
                    Icon::Refresh,
                    "Compare again",
                    true,
                    t,
                    cx.listener(|_, _, _, cx| cx.emit(PaneEvent::Compare(None))),
                ))
                .child(icon_button(
                    "cmp-done",
                    Icon::Close,
                    "Stop comparing",
                    true,
                    t,
                    cx.listener(|_, _, _, cx| cx.emit(PaneEvent::CompareStop)),
                ))
                .into_any_element(),
        )
    }
}
