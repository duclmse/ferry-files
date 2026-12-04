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
            let name = format!("{} ({})", c.name(), c.kind.label());
            if let Some(info) = self.server_info(c) {
                // An index of all its drives: searched from the top, as the Tauri app does.
                let buttons = if matches!(info.transport, "everything" | "fsd") {
                    let src = info.id.clone();
                    div()
                        .flex()
                        .flex_row()
                        .flex_none()
                        .child(icon_button(
                            SharedString::from(format!("search-{id}")),
                            Icon::Search,
                            format!("Search all of {}", c.name()),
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
                srv = srv.child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .child(div().flex_1().min_w_0().child(self.side_item(
                            format!("srv-{id}").into(),
                            Icon::Server,
                            name,
                            info.id.clone(),
                            info.default_dir.clone(),
                            0,
                            false,
                            cx,
                        )))
                        .child(buttons),
                );
                for (j, (qname, path)) in info.quick_dirs.iter().enumerate() {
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
                srv = srv.child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .child(div().flex_1().min_w_0().child(self.side_item(
                            format!("srv-{id}").into(),
                            Icon::Server,
                            name,
                            "mac".into(),
                            m.path.clone(),
                            0,
                            false,
                            cx,
                        )))
                        .child(icon_button(
                            SharedString::from(format!("unmount-{id}")),
                            Icon::Unplug,
                            "Disconnect (unmount)",
                            true,
                            t,
                            cx.listener(move |this, _, _, cx| this.unmount(path.clone(), cx)),
                        ))
                        .child(buttons),
                );
                continue;
            }
            let (status, bad) = match self.server_state.get(&id) {
                Some(Server::Connecting) => ("Connecting…".to_string(), false),
                Some(Server::Failed(e)) => (e.clone(), true),
                None => ("Not connected. Click it to connect.".to_string(), false),
            };
            let conn = c.clone();
            srv = srv.child(
                div()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .child(
                                div()
                                    .id(SharedString::from(format!("srv-{id}")))
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap_2()
                                    .mx(px(SIDE_MX))
                                    .pl(side_icon_pl(1))
                                    .pr_2()
                                    .h(px(26.))
                                    .rounded_md()
                                    .text_color(t.muted)
                                    .hover(|s| s.bg(t.hover))
                                    .child(icon(Icon::Server, t.line))
                                    .child(div().flex_1().truncate().child(name))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.connect_server(conn.clone(), true, cx)
                                    })),
                            )
                            .child(buttons),
                    )
                    .child(
                        div()
                            .pl(side_under_name())
                            .pr_2()
                            .pb_1()
                            .text_xs()
                            .text_color(if bad { t.danger } else { t.muted })
                            .child(status),
                    ),
            );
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
