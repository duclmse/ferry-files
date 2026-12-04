//! Undo (⌘Z), and the History and Backups panel.

use super::*;

impl Ferry {
    /// ⌘Z: takes back the newest action that can be, saying how it went in the active pane.
    pub(super) fn undo_last(&mut self, _: &UndoLast, _: &mut Window, cx: &mut Context<Self>) {
        match self.undos.len() {
            0 => {
                let pane = self.active_pane();
                pane.update(cx, |p, cx| p.tell("Nothing to undo.".into(), false, cx));
            }
            n => self.undo_at(n - 1, cx),
        }
    }

    /// Takes back action `i` of those that can be.
    pub(super) fn undo_at(&mut self, i: usize, cx: &mut Context<Self>) {
        let pane = self.active_pane();
        if i >= self.undos.len() {
            return;
        }
        let (what, u) = self.undos.remove(i);
        cx.notify();
        let st = self.st.clone();
        cx.spawn(async move |this, cx| {
            let u2 = u.clone();
            let done = cx
                .background_executor()
                .spawn(async move { undo::run(&st, &u2) })
                .await;
            let _ = this.update(cx, |this, cx| {
                let (words, bad) = match done {
                    Ok(m) => {
                        this.favs_follow(&u, true, cx);
                        (m, false)
                    }
                    Err(e) => (format!("Couldn't undo “{what}”: {e}"), true),
                };
                pane.update(cx, |p, cx| p.tell(words, bad, cx));
                for (src, dir) in u.folders() {
                    for p in this.every() {
                        let (src, dir) = (src.clone(), dir.clone());
                        p.update(cx, |p, cx| {
                            if p.src == src && p.path == dir {
                                p.load(cx);
                            }
                        });
                    }
                }
            });
        })
        .detach();
    }

    /// History and Backups, one panel with a tab for each, `body` under them: the History tab's
    /// when `history`, else the Backups tab's.
    pub(super) fn records(
        &self,
        history: bool,
        body: gpui::AnyElement,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = theme(cx);
        let tab = |id: &'static str, i: Icon, label: &'static str, on: bool| {
            div()
                .id(id)
                .flex()
                .flex_row()
                .items_center()
                .gap_1p5()
                .px_2()
                .py_1()
                .rounded(crate::theme::size::r6())
                .text_sm()
                .text_color(if on { t.text } else { t.muted })
                .when(on, |d| d.bg(t.selected))
                .when(!on, |d| d.hover(|s| s.bg(t.hover)))
                .child(icon(i, if on { t.text } else { t.muted }))
                .child(label)
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(t.bg)
            .child(
                div()
                    .flex()
                    .flex_none()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .px_2()
                    .h(px(40.))
                    .border_b_1()
                    .border_color(t.line)
                    .child(
                        tab("records-history", Icon::History, "History", history).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.panel = None;
                                this.history_on = true;
                                cx.notify();
                            }),
                        ),
                    )
                    .child(
                        tab("records-backups", Icon::Backups, "Backups", !history).on_click(
                            cx.listener(|this, _, _, cx| {
                                if this.tool_on() != "backups" {
                                    this.open_backups(cx)
                                }
                            }),
                        ),
                    )
                    .child(div().flex_1())
                    .child(icon_button(
                        "records-close",
                        Icon::Close,
                        "Close",
                        true,
                        t,
                        cx.listener(|this, _, _, cx| {
                            this.panel = None;
                            this.history_on = false;
                            cx.notify();
                        }),
                    )),
            )
            .child(div().flex_1().min_h_0().child(body))
    }

    /// The actions that can be undone, newest first, each with Undo: the History tab.
    pub(super) fn history(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let n = self.undos.len();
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
                    .child(div().text_xs().text_color(t.muted).child(format!(
                        "What can be undone, newest first. {} undoes the newest.",
                        crate::pane::keys("⌘Z", "Ctrl+Z")
                    ))),
            )
            .when(n == 0, |d| {
                d.child(
                    div()
                        .p_4()
                        .text_color(t.muted)
                        .child("Nothing to undo yet."),
                )
            })
            .children(self.undos.iter().enumerate().rev().map(|(i, (what, _))| {
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .h(px(36.))
                    .border_b_1()
                    .border_color(t.line)
                    .child(div().flex_1().truncate().child(what.clone()))
                    .child(icon_button(
                        ("undo", i),
                        Icon::Restore,
                        "Undo",
                        true,
                        t,
                        cx.listener(move |this, _, _, cx| this.undo_at(i, cx)),
                    ))
            }))
    }
}
