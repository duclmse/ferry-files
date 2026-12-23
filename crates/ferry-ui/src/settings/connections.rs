//! Settings > Connections: the servers in the sidebar, found by name, each with how it is, what it
//! logs in with, Edit and Remove; an address typed that none matches starts a new one. The form is
//! the app's own (`app/servers.rs`), shown over Settings.

use super::*;
use crate::text_field::{FieldEvent, TextField};
use gpui::Focusable;

#[derive(Default)]
pub(super) struct Conns {
    /// The box at the top: what's typed finds connections, or is a new one's address.
    query: Option<(gpui::Entity<TextField>, gpui::Subscription)>,
}

impl SettingsView {
    /// Makes the box the first time, and focuses it.
    pub(super) fn load_conns(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.conns.query.is_none() {
            let f = cx.new(|cx| {
                let mut f = TextField::new("", 0..0, cx);
                f.set_hint("Find by server or user, or type an address to add");
                f
            });
            let sub = cx.subscribe(&f, |this, _, ev: &FieldEvent, cx| match ev {
                FieldEvent::Submit(q) => {
                    let q = q.clone();
                    let shown = this.shown_conns(&q, cx);
                    match shown.as_slice() {
                        [one] => {
                            cx.emit(SettingsEvent::EditServer(Some(one.conn.id.clone()), None))
                        }
                        [] if !q.trim().is_empty() => {
                            cx.emit(SettingsEvent::EditServer(None, Some(q)))
                        }
                        _ => {}
                    }
                }
                FieldEvent::Changed(_) | FieldEvent::Cancel => cx.notify(),
            });
            self.conns.query = Some((f, sub));
        }
        if let Some((f, _)) = &self.conns.query {
            window.focus(&f.focus_handle(cx), cx);
        }
    }

    fn query(&self, cx: &App) -> String {
        self.conns
            .query
            .as_ref()
            .map_or(String::new(), |(f, _)| f.read(cx).text().to_string())
    }

    fn shown_conns(&self, q: &str, cx: &App) -> Vec<ServerRow> {
        (self.servers)(cx)
            .into_iter()
            .filter(|r| r.conn.matches(q))
            .collect()
    }

    pub(super) fn conns_tab(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let t = theme(cx);
        let q = self.query(cx);
        let shown = self.shown_conns(&q, cx);
        let typed = q.trim().to_string();
        let new_from = typed.clone();
        let top = div()
            .flex()
            .flex_row()
            .items_center()
            .gap_1()
            .pb_2()
            .children(
                self.conns
                    .query
                    .as_ref()
                    .map(|(f, _)| div().flex_1().child(f.clone())),
            )
            .child(icon_button(
                "conn-new",
                Icon::Plus,
                "New connection (with what's typed as its address)",
                true,
                t,
                cx.listener(move |_, _, _, cx| {
                    let a = (!new_from.is_empty()).then(|| new_from.clone());
                    cx.emit(SettingsEvent::EditServer(None, a))
                }),
            ));
        let empty = shown.is_empty();
        let list = div()
            .flex()
            .flex_col()
            .children(shown.into_iter().enumerate().map(|(i, r)| {
                let (edit, gone) = (r.conn.id.clone(), r.conn.id.clone());
                div()
                    .id(("conn-row", i))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .py_1()
                    .px_1()
                    .hover(|s| s.bg(t.hover))
                    .border_b_1()
                    .border_color(t.line)
                    .child(div().size(px(8.)).flex_none().rounded_full().bg(if r.on {
                        t.accent
                    } else {
                        t.line_strong
                    }))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        div()
                                            .flex_none()
                                            .text_xs()
                                            .text_color(t.muted)
                                            .child(r.conn.kind.label()),
                                    )
                                    .child(div().truncate().child(r.conn.title())),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .truncate()
                                    .text_color(if r.bad { t.danger } else { t.muted })
                                    .child(format!("{} · {}", r.status, r.conn.auth_label())),
                            ),
                    )
                    .child(icon_button(
                        ("conn-edit", i),
                        Icon::Edit,
                        "Edit",
                        true,
                        t,
                        cx.listener(move |_, _, _, cx| {
                            cx.emit(SettingsEvent::EditServer(Some(edit.clone()), None))
                        }),
                    ))
                    .child(icon_button(
                        ("conn-remove", i),
                        Icon::Trash,
                        "Remove from the connections",
                        true,
                        t,
                        cx.listener(move |_, _, _, cx| {
                            cx.emit(SettingsEvent::RemoveServer(gone.clone()))
                        }),
                    ))
            }));
        div()
            .p_4()
            .flex()
            .flex_col()
            .child(top)
            .child(list)
            .when(empty && typed.is_empty(), |d| {
                d.child(div().text_color(t.muted).child("No connections yet."))
            })
            .when(empty && !typed.is_empty(), |d| {
                let add = typed.clone();
                d.child(
                    div()
                        .text_color(t.muted)
                        .pb_2()
                        .child("No connection matches."),
                )
                .child(word_button(
                    "conn-add-typed",
                    Some(Icon::Plus),
                    format!("Add {typed}…"),
                    false,
                    t,
                    cx.listener(move |_, _, _, cx| {
                        cx.emit(SettingsEvent::EditServer(None, Some(add.clone())))
                    }),
                ))
            })
            .into_any_element()
    }
}
