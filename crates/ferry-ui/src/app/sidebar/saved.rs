//! The sidebar's workspaces and sync pairs: tabs and syncs kept, to open or run again.

use super::*;

impl Ferry {
    /// Workspaces: the panes' tabs saved by name.
    pub(in crate::app) fn workspaces_section(&self, cx: &mut Context<Self>) -> gpui::Div {
        let t = theme(cx);
        let mut ws = div().flex().flex_col();
        if let Some((f, _)) = &self.ws_name {
            ws = ws.child(
                div()
                    .pl(side_note_pl())
                    .pr_2()
                    .py_1()
                    .flex()
                    .flex_col()
                    .child(f.clone()),
            );
        }
        for (i, w) in self.workspaces.iter().enumerate() {
            let tip: SharedString = format!(
                "Open: {}",
                w.sides
                    .iter()
                    .flatten()
                    .map(|p| ferry_core::device::basename(&p.path).to_string())
                    .collect::<Vec<_>>()
                    .join(", ")
            )
            .into();
            if let Some((_, f, _)) = self.ws_rename.as_ref().filter(|r| r.0 == w.name) {
                ws = ws.child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .pl(side_icon_pl(1))
                        .pr_2()
                        .h(px(crate::theme::size::row()))
                        .child(icon(Icon::Columns, t.muted))
                        .child(crate::text_field::in_row(f.clone())),
                );
                continue;
            }
            let (gone, menu_of) = (w.name.clone(), w.name.clone());
            let name: SharedString = w.name.clone().into();
            let row = div()
                .id(("ws", i))
                .button_named(name.clone())
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                // Its icon under the section's name.
                .pl(side_icon_pl(1))
                .pr_2()
                .h(px(26.))
                .rounded(crate::theme::size::r8())
                .hover(|s| s.bg(t.hover))
                .child(icon(Icon::Columns, t.muted))
                .child(div().flex_1().truncate().child(name.clone()))
                .tooltip(move |_, cx| crate::widgets::Tip::view(tip.clone(), cx))
                .on_click(cx.listener(move |this, _, window, cx| {
                    if let Some(w) = this.workspaces.get(i).cloned() {
                        this.apply(w, window, cx);
                    }
                }))
                .on_mouse_down(
                    gpui::MouseButton::Right,
                    cx.listener(move |this, ev: &gpui::MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        this.side_menu = None;
                        this.place_menu = None;
                        this.pair_menu = None;
                        this.ws_menu = Some((ev.position, menu_of.clone()));
                        cx.notify();
                    }),
                );
            let row = super::row_buttons(
                row,
                format!("ws-{i}"),
                icon_button(
                    ("ws-remove", i),
                    Icon::Close,
                    "Remove this workspace",
                    true,
                    t,
                    cx.listener(move |this, _, _, cx| {
                        this.workspaces.retain(|x| x.name != gone);
                        this.remember(cx);
                        cx.notify();
                    }),
                ),
                t,
            );
            ws = ws.child(self.reorderable(
                row,
                crate::app::SideList::Workspaces,
                i,
                name,
                false,
                cx,
            ));
        }
        let len = self.workspaces.len();
        div().child(self.drop_list(ws, crate::app::SideList::Workspaces, len, cx))
    }

    /// A workspace's menu: open it, keep the tabs open now in it, rename it and remove it.
    pub(in crate::app) fn workspace_menu(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement> {
        let (at, name) = self.ws_menu.clone()?;
        let t = theme(cx);
        let close = |this: &mut Self, cx: &mut Context<Self>| {
            this.ws_menu = None;
            cx.notify();
        };
        let (open, update, rename) = (name.clone(), name.clone(), name.clone());
        let m = crate::widgets::menu_box(t)
            .child(crate::widgets::menu_item(
                "ws-open",
                Icon::Columns,
                "Set as current workspace",
                "",
                true,
                t,
                cx.listener(move |this, _, window, cx| {
                    close(this, cx);
                    if let Some(w) = this.workspaces.iter().find(|w| w.name == open).cloned() {
                        this.apply(w, window, cx);
                    }
                }),
            ))
            .child(crate::widgets::menu_item(
                "ws-update",
                Icon::Refresh,
                "Update to the tabs open now…",
                "",
                true,
                t,
                cx.listener(move |this, _, _, cx| {
                    close(this, cx);
                    this.ask_workspace_update(update.clone(), cx);
                }),
            ))
            .child(crate::widgets::menu_item(
                "ws-rename",
                Icon::Rename,
                "Rename",
                "",
                true,
                t,
                cx.listener(move |this, _, window, cx| {
                    close(this, cx);
                    this.start_workspace_rename(rename.clone(), window, cx);
                }),
            ))
            .child(crate::widgets::separator(t))
            .child(crate::widgets::menu_item(
                "ws-menu-remove",
                Icon::Close,
                "Remove this workspace",
                "",
                true,
                t,
                cx.listener(move |this, _, _, cx| {
                    close(this, cx);
                    this.workspaces.retain(|w| w.name != name);
                    this.remember(cx);
                }),
            ));
        Some(
            gpui::deferred(
                gpui::anchored().position(at).snap_to_window().child(
                    m.id("ws-menu")
                        .role(gpui::Role::Menu)
                        .occlude()
                        .on_mouse_down_out(cx.listener(move |this, _, _, cx| close(this, cx))),
                ),
            )
            .with_priority(1),
        )
    }

    /// Sync pairs: folders synced before, to sync again.
    pub(in crate::app) fn pairs_section(&self, cx: &mut Context<Self>) -> gpui::Div {
        let t = theme(cx);
        let mut pairs = div().flex().flex_col();
        for (i, pair) in self.pairs.iter().enumerate() {
            let (p1, p2, p3) = (pair.clone(), pair.clone(), pair.clone());
            let how = crate::sync::MODES
                .iter()
                .find(|m| m.0 == pair.mode)
                .map_or("Copy missing", |m| m.1);
            let tip: SharedString = format!(
                "{how}: {} into {}. Click to open both and see what it would do.",
                ferry_core::platform::shown_on(&pair.from, &pair.from_dir),
                ferry_core::platform::shown_on(&pair.to, &pair.to_dir)
            )
            .into();
            let name: SharedString = format!(
                "{} → {}",
                ferry_core::device::basename(&pair.from_dir),
                ferry_core::device::basename(&pair.to_dir)
            )
            .into();
            let row = div()
                .id(("pair", i))
                .button_named(name.clone())
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                // Its icon under the section's name.
                .pl(side_icon_pl(1))
                .pr_2()
                .h(px(26.))
                .rounded(crate::theme::size::r8())
                .hover(|s| s.bg(t.hover))
                .child(icon(Icon::Copy, t.muted))
                .child(div().flex_1().truncate().child(name.clone()))
                .tooltip(move |_, cx| crate::widgets::Tip::view(tip.clone(), cx))
                .on_click(
                    cx.listener(move |this, _, window, cx| this.open_pair(p1.clone(), window, cx)),
                )
                .on_mouse_down(
                    gpui::MouseButton::Right,
                    cx.listener(move |this, ev: &gpui::MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        this.side_menu = None;
                        this.place_menu = None;
                        this.ws_menu = None;
                        this.pair_menu = Some((ev.position, p3.clone()));
                        cx.notify();
                    }),
                );
            let row = super::row_buttons(
                row,
                format!("pair-{i}"),
                icon_button(
                    ("unpair", i),
                    Icon::Close,
                    "Remove this sync pair",
                    true,
                    t,
                    cx.listener(move |this, _, _, cx| {
                        this.pairs.retain(|x| *x != p2);
                        this.remember(cx);
                        cx.notify();
                    }),
                ),
                t,
            );
            pairs =
                pairs.child(self.reorderable(row, crate::app::SideList::Pairs, i, name, false, cx));
        }
        let len = self.pairs.len();
        div().child(self.drop_list(pairs, crate::app::SideList::Pairs, len, cx))
    }

    /// A sync pair's menu: each way to sync it, the other way round, and Remove. The ways open
    /// the pair as a click does, ready to run: what it would do is seen first.
    pub(in crate::app) fn pair_menu(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let (at, pair) = self.pair_menu.clone()?;
        let t = theme(cx);
        let close = |this: &mut Self, cx: &mut Context<Self>| {
            this.pair_menu = None;
            cx.notify();
        };
        let mut m = crate::widgets::menu_box(t);
        for (i, (mode, name, _)) in crate::sync::MODES.iter().enumerate() {
            let p = Pair {
                mode: mode.to_string(),
                ..pair.clone()
            };
            m = m.child(crate::widgets::menu_item(
                ("pair-mode", i),
                crate::sync::MODE_ICONS[i],
                format!("{name}…"),
                "",
                true,
                t,
                cx.listener(move |this, _, window, cx| {
                    close(this, cx);
                    this.open_pair(p.clone(), window, cx);
                }),
            ));
        }
        let back = pair.clone().swapped();
        m = m
            .child(crate::widgets::separator(t))
            .child(crate::widgets::menu_item(
                "pair-swap",
                Icon::Swap,
                "Sync the other way…",
                "",
                true,
                t,
                cx.listener(move |this, _, window, cx| {
                    close(this, cx);
                    this.open_pair(back.clone(), window, cx);
                }),
            ))
            .child(crate::widgets::separator(t))
            .child(crate::widgets::menu_item(
                "pair-remove",
                Icon::Close,
                "Remove this sync pair",
                "",
                true,
                t,
                cx.listener(move |this, _, _, cx| {
                    close(this, cx);
                    this.pairs.retain(|x| *x != pair);
                    this.remember(cx);
                }),
            ));
        Some(
            gpui::deferred(
                gpui::anchored().position(at).snap_to_window().child(
                    m.id("pair-menu")
                        .role(gpui::Role::Menu)
                        .occlude()
                        .on_mouse_down_out(cx.listener(move |this, _, _, cx| close(this, cx))),
                ),
            )
            .with_priority(1),
        )
    }
}
