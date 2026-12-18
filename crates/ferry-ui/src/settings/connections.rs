//! Settings > Connections: the servers in the sidebar, found by name, each with how it is, what it
//! logs in with, Edit and Remove; an address typed that none matches starts a new one. The form is
//! the app's own (`app/servers.rs`), shown over Settings.

use super::*;
use crate::text_field::{FieldEvent, TextField};
use ferry_core::servers::secrets::Place;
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

    /// Where new connections' passwords are kept: the keychain, or Ferry's own file.
    pub(super) fn secrets_choice(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let on = prefs_ref(cx).secrets_in_ferry;
        // What it means, said on hovering.
        let tip: SharedString = if on {
            "Kept encrypted in a file in Ferry's data that only opens on this computer. \
             Programs run from your account could still read them. Unticked, all passwords \
             saved move to the keychain. Each connection's form can choose its own."
        } else {
            "Ticked, all passwords saved move to a file in Ferry's data, encrypted so it only \
             opens on this computer, and the keychain isn't asked for them again. Programs run \
             from your account could still read them. Each connection's form can choose its own."
        }
        .into();
        div().pb_3().child(
            div()
                .id("secrets-in-ferry")
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .py_1()
                .cursor_pointer()
                .child(crate::widgets::check_box(on, t))
                .child(
                    "Keep passwords in Ferry, not in the system's keychain (servers and databases)",
                )
                .tooltip(move |_, cx| crate::widgets::Tip::view(tip.clone(), cx))
                .on_click(cx.listener(|this, _, _, cx| this.flip_secrets(cx))),
        )
    }

    /// Passwords kept the other way: chosen, and those saved for the servers and databases
    /// moved there, in the background (the keychain may ask for each).
    fn flip_secrets(&mut self, cx: &mut Context<Self>) {
        let to_ferry = !prefs_ref(cx).secrets_in_ferry;
        let mut ids: Vec<String> = (self.servers)(cx)
            .into_iter()
            .map(|r| r.conn.id)
            .chain(prefs_ref(cx).db_conns.iter().map(|s| s.secret.clone()))
            .filter(|id| !id.is_empty())
            .collect();
        ids.sort();
        ids.dedup();
        let to = if to_ferry {
            Place::Ferry
        } else {
            Place::Keychain
        };
        self.set(move |p| p.secrets_in_ferry = to_ferry, cx);
        cx.spawn(async move |this, cx| {
            let (moved, problem) = cx
                .background_executor()
                .spawn(async move { ferry_core::servers::secrets::move_all(&ids, to) })
                .await;
            let _ = this.update(cx, |this, cx| {
                let to = if to_ferry { "Ferry" } else { "the keychain" };
                this.note = Some(match problem {
                    Some(e) => (format!("Moved {moved} passwords to {to}, but: {e}"), true),
                    None => (
                        format!("Passwords are kept in {to} now; {moved} moved."),
                        false,
                    ),
                });
                cx.notify();
            });
        })
        .detach();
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
