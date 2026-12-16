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
            let gone = w.name.clone();
            let name: SharedString = w.name.clone().into();
            ws = ws.child(super::reorderable(
                div()
                    .id(("ws-row", i))
                    .flex()
                    .flex_row()
                    .items_center()
                    .child(
                        div()
                            .id(("ws", i))
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            // The box around the row (`reorderable`) gives its left margin.
                            .mr(px(SIDE_MX))
                            .pl(side_icon_pl(1))
                            .pr_2()
                            .h(px(26.))
                            .rounded(crate::theme::size::r6())
                            .hover(|s| s.bg(t.hover))
                            .child(icon(Icon::Columns, t.muted))
                            .child(div().flex_1().truncate().child(w.name.clone()))
                            .tooltip(move |_, cx| crate::widgets::Tip::view(tip.clone(), cx))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                if let Some(w) = this.workspaces.get(i).cloned() {
                                    this.apply(w, window, cx);
                                }
                            })),
                    )
                    .child(icon_button(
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
                    )),
                crate::app::SideList::Workspaces,
                i,
                name,
                cx,
            ));
        }
        ws
    }

    /// Sync pairs: folders synced before, to sync again.
    pub(in crate::app) fn pairs_section(&self, cx: &mut Context<Self>) -> gpui::Div {
        let t = theme(cx);
        let mut pairs = div().flex().flex_col();
        for (i, pair) in self.pairs.iter().enumerate() {
            let (p1, p2) = (pair.clone(), pair.clone());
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
            pairs = pairs.child(super::reorderable(
                div()
                    .id(("pair-row", i))
                    .flex()
                    .flex_row()
                    .items_center()
                    .child(
                        div()
                            .id(("pair", i))
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            // The box around the row (`reorderable`) gives its left margin.
                            .mr(px(SIDE_MX))
                            .pl(side_icon_pl(1))
                            .pr_2()
                            .h(px(26.))
                            .rounded(crate::theme::size::r6())
                            .hover(|s| s.bg(t.hover))
                            .child(icon(Icon::Copy, t.muted))
                            .child(div().flex_1().truncate().child(format!(
                                "{} → {}",
                                ferry_core::device::basename(&pair.from_dir),
                                ferry_core::device::basename(&pair.to_dir)
                            )))
                            .tooltip(move |_, cx| crate::widgets::Tip::view(tip.clone(), cx))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.open_pair(p1.clone(), window, cx)
                            })),
                    )
                    .child(icon_button(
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
                    )),
                crate::app::SideList::Pairs,
                i,
                name,
                cx,
            ));
        }
        pairs
    }
}
