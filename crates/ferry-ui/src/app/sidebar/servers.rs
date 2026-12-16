//! The sidebar's servers: those connected, their folders, and those that aren't yet.

use super::*;

impl Ferry {
    /// Servers: the connections kept, connected or not.
    pub(in crate::app) fn servers_section(&self, cx: &mut Context<Self>) -> gpui::Div {
        let t = theme(cx);
        let mut srv = div().flex().flex_col();
        for c in &self.servers {
            let id = c.id.clone();
            let (edit_id, remove_id) = (id.clone(), id.clone());
            let buttons = div()
                .flex()
                .flex_row()
                .flex_none()
                .child(icon_button(
                    SharedString::from(format!("edit-{id}")),
                    Icon::Edit,
                    "Change",
                    true,
                    t,
                    cx.listener(move |this, _, window, cx| {
                        this.open_form(Some(edit_id.clone()), None, window, cx)
                    }),
                ))
                .child(icon_button(
                    SharedString::from(format!("remove-{id}")),
                    Icon::Close,
                    "Remove from the connections",
                    true,
                    t,
                    cx.listener(move |this, _, _, cx| this.remove_server(remove_id.clone(), cx)),
                ));
            // Its given name, else its address and type.
            let name = if c.label.trim().is_empty() {
                format!("{} ({})", c.name(), c.kind.label())
            } else {
                c.title()
            };
            let group = format!("srv-row-{id}");
            if let Some(info) = self.server_info(c) {
                // An index of all its drives: searched from the top.
                let buttons = if matches!(info.transport, "everything" | "fsd") {
                    let src = info.id.clone();
                    div()
                        .flex()
                        .flex_row()
                        .flex_none()
                        .child(icon_button(
                            SharedString::from(format!("search-{id}")),
                            Icon::Search,
                            format!("Search all of {}", c.title()),
                            true,
                            t,
                            cx.listener(move |this, _, window, cx| {
                                this.go(src.clone(), "/".into(), window, cx);
                                this.active_pane()
                                    .update(cx, |p, cx| p.open_filter(window, cx));
                            }),
                        ))
                        .child(buttons)
                } else {
                    buttons
                };
                // Its places fold away under its name, remembered for the connection, also while
                // the active pane is in one: a place can be the whole server ("/"). A server with
                // no places opens out into its folders instead.
                let key = format!("srv:{id}");
                let folded = crate::settings::prefs_ref(cx).side_folded.contains(&key);
                let no_places = info.quick_dirs.is_empty();
                let fold = (!no_places).then(|| {
                    Self::places_twisty(format!("fold-srv-{id}").into(), key, None, folded, t, cx)
                        .into_any_element()
                });
                let row_id = format!("srv-{id}");
                let row = self.side_item_with(
                    row_id.clone().into(),
                    Icon::Server,
                    name,
                    info.id.clone(),
                    info.default_dir.clone(),
                    0,
                    no_places,
                    fold,
                    None,
                    cx,
                );
                srv = srv.child(super::row_buttons(row, group, buttons, t));
                if no_places {
                    let kids = self.side_kids(&row_id, &info.id, &info.default_dir, 0, cx);
                    srv = srv.children(kids);
                }
                for (j, (qname, path)) in info.quick_dirs.iter().enumerate().filter(|_| !folded) {
                    let row = format!("srv-{id}-{j}");
                    srv = srv.child(self.side_item(
                        row.clone().into(),
                        Icon::Folder,
                        qname.clone(),
                        info.id.clone(),
                        path.clone(),
                        1,
                        true,
                        cx,
                    ));
                    srv = srv.children(self.side_kids(&row, &info.id, path, 1, cx));
                }
                continue;
            }
            if let Some(m) = self.mount_of(c) {
                let path = m.path.clone();
                let kids = self.side_kids(&format!("srv-{id}"), "pc", &path, 0, cx);
                let row = self.side_item(
                    format!("srv-{id}").into(),
                    Icon::Server,
                    name,
                    "pc".into(),
                    m.path.clone(),
                    0,
                    true,
                    cx,
                );
                let buttons = div()
                    .flex()
                    .flex_row()
                    .child(icon_button(
                        SharedString::from(format!("unmount-{id}")),
                        Icon::Unplug,
                        "Disconnect (unmount)",
                        true,
                        t,
                        cx.listener(move |this, _, _, cx| this.unmount(path.clone(), cx)),
                    ))
                    .child(buttons);
                srv = srv
                    .child(super::row_buttons(row, group, buttons, t))
                    .children(kids);
                continue;
            }
            // Not connected: no folders open under it, so no twisty, and its icon under the
            // section's name. Why it failed is in its tooltip; its name is red then.
            let (status, bad) = match self.server_state.get(&id) {
                Some(Server::Connecting) => ("Connecting…".to_string(), false),
                Some(Server::Failed(e)) => (format!("{e} Click it to try again."), true),
                None => ("Not connected. Click it to connect.".to_string(), false),
            };
            let status = SharedString::from(status);
            let conn = c.clone();
            let row = div()
                .id(SharedString::from(format!("srv-{id}")))
                .flex()
                .flex_row()
                .items_center()
                .gap(px(SIDE_GAP))
                .mx(px(SIDE_MX))
                .pl(side_icon_pl(0))
                .pr_2()
                .h(px(crate::theme::size::row()))
                .rounded(crate::theme::size::r8())
                .text_color(if bad { t.danger } else { t.muted })
                .hover(|s| s.bg(t.hover))
                .active(|s| s.bg(t.hover_strong))
                .child(icon(Icon::Server, if bad { t.danger } else { t.subtle }))
                .child(div().flex_1().truncate().child(name))
                .tooltip(move |_, cx| crate::widgets::Tip::view(status.clone(), cx))
                .on_click(
                    cx.listener(move |this, _, _, cx| this.connect_server(conn.clone(), true, cx)),
                );
            srv = srv.child(super::row_buttons(row, group, buttons, t));
        }
        if self.servers.is_empty() {
            srv = srv.child(
                div()
                    .pl(side_note_pl())
                    .pr_3()
                    .py_1()
                    .text_xs()
                    .text_color(t.subtle)
                    .child("No servers yet: point at Servers above and click +."),
            );
        }
        srv
    }
}
