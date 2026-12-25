//! Settings > Backups (the files kept before they were replaced or deleted, `BackupsView`) and
//! Settings > History (what can be undone, from the app's own list).

use super::*;
use crate::backups::{BackupsEvent, BackupsView};

/// What can be undone, and what was undone and can be done again; each oldest first.
pub type Past = (Vec<String>, Vec<String>);

/// Where Settings reads those from: the app's lists.
pub type History = std::rc::Rc<dyn Fn(&App) -> Past>;

impl SettingsView {
    /// Gives Settings > Backups the app's state (its devices, to restore to) and Settings >
    /// History the app's list of what can be undone.
    pub fn with_records(&mut self, st: std::sync::Arc<ferry_core::state::AppState>, h: History) {
        self.state = Some(st);
        self.history = h;
    }

    /// Settings > Backups' list, read again each time the tab is opened.
    pub(super) fn load_backups(&mut self, cx: &mut Context<Self>) {
        let Some(st) = self.state.clone() else {
            return;
        };
        let v = cx.new(|cx| BackupsView::new(st, cx));
        let sub = cx.subscribe(&v, |_, _, ev: &BackupsEvent, cx| match ev {
            BackupsEvent::Show(dir) => cx.emit(SettingsEvent::ShowFolder(dir.clone())),
            BackupsEvent::Restored { src, dir } => cx.emit(SettingsEvent::Restored {
                src: src.clone(),
                dir: dir.clone(),
            }),
        });
        self.backups = Some((v, sub));
    }

    pub(super) fn backups_tab(&mut self, cx: &mut Context<Self>) -> gpui::AnyElement {
        if self.backups.is_none() {
            self.load_backups(cx);
        }
        match &self.backups {
            Some((v, _)) => v.clone().into_any_element(),
            None => div().into_any_element(),
        }
    }

    /// What can be done again, then what can be undone, newest first, each with its button.
    pub(super) fn history_tab(&mut self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let t = theme(cx);
        let (undos, redos) = (self.history)(cx);
        div()
            .flex()
            .flex_col()
            .child(
                div()
                    .px_4()
                    .py_3()
                    .text_xs()
                    .text_color(t.muted)
                    .child(format!(
                    "A rename, new folder, delete, copy or move can be undone, newest first. {} \
                         undoes the newest, and {} does it again, until you do something else.",
                    crate::pane::keys("⌘Z", "Ctrl+Z"),
                    crate::pane::keys("⇧⌘Z", "Ctrl+Shift+Z")
                )),
            )
            .when(undos.is_empty() && redos.is_empty(), |d| {
                d.child(
                    div()
                        .px_4()
                        .text_color(t.muted)
                        .child("Nothing to undo yet."),
                )
            })
            // The last undone is the first to be done again: next to what's still done.
            .children(redos.into_iter().enumerate().map(|(i, what)| {
                row(what + " (undone)", t)
                    .text_color(t.muted)
                    .child(icon_button(
                        ("redo", i),
                        Icon::Redo,
                        "Redo",
                        true,
                        t,
                        cx.listener(move |_, _, _, cx| cx.emit(SettingsEvent::Redo(i))),
                    ))
            }))
            .children(undos.into_iter().enumerate().rev().map(|(i, what)| {
                row(what, t)
                    .child(icon_button(
                        ("undo", i),
                        Icon::Restore,
                        "Undo",
                        true,
                        t,
                        cx.listener(move |_, _, _, cx| cx.emit(SettingsEvent::Undo(i))),
                    ))
            }))
            .into_any_element()
    }
}

fn row(what: String, t: crate::theme::Theme) -> gpui::Div {
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap_2()
        .px_4()
        .h(px(36.))
        .border_b_1()
        .border_color(t.line)
        .hover(|s| s.bg(t.hover))
        .child(div().flex_1().min_w_0().truncate().child(what))
}
