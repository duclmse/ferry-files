//! The sidebar's tabs: every side's tabs as rows, to show, close, drag along or to the other
//! side, as Arke keeps them.

use super::*;

impl Ferry {
    /// Tabs: each side's, under the side's name when there are two.
    pub(in crate::app) fn tabs_section(&self, cx: &mut Context<Self>) -> gpui::Div {
        let t = theme(cx);
        let two = self.tabs.len() > 1;
        let mut list = div().flex().flex_col();
        for (side, tabs) in self.tabs.iter().enumerate() {
            if two {
                list = list.child(
                    div()
                        .px_3()
                        .pt_1()
                        .text_xs()
                        .text_color(t.subtle)
                        .child(if side == 0 { "Left" } else { "Right" }),
                );
            }
            for (i, p) in tabs.iter().enumerate() {
                list = list.child(self.tab_row(side, i, p, cx));
            }
        }
        list
    }

    /// A tab's row: its folder's name, lit when it's the one shown on the active side.
    fn tab_row(
        &self,
        side: usize,
        i: usize,
        p: &Entity<Pane>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = theme(cx);
        let p = p.read(cx);
        let (name, ic): (SharedString, Icon) = match &p.global {
            Some(q) => (format!("Search: {q}").into(), Icon::Search),
            None => (crate::pane::folder_name(&p.label, &p.path), Icon::Folder),
        };
        let shown = self.tab_on.get(side) == Some(&i);
        let lit = shown && side == self.active;
        let only = self.tabs.iter().map(Vec::len).sum::<usize>() < 2;
        div()
            .id(("side-tab", side * 1000 + i))
            .group("side-tab")
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .mx_1()
            .pl_2()
            .pr_0p5()
            .h(px(28.))
            .rounded(crate::theme::size::r8())
            .when(lit, |d| d.bg(t.selected).text_color(t.text))
            .when(shown && !lit, |d| d.bg(t.hover_strong).text_color(t.text))
            .when(!shown, |d| d.text_color(t.muted).hover(|s| s.bg(t.hover)))
            .child(icon(ic, if lit { t.accent } else { t.muted }))
            .child(div().flex_1().min_w_0().truncate().child(name.clone()))
            // The last tab can't be closed: a side always shows a folder.
            .when(!only, |d| {
                d.child(
                    div()
                        .invisible()
                        .group_hover("side-tab", |s| s.visible())
                        .child(icon_button(
                            SharedString::from(format!("side-close-{side}-{i}")),
                            Icon::Close,
                            "Close tab",
                            true,
                            t,
                            cx.listener(move |this, _, window, cx| {
                                // Not the row's own click, which would show the tab.
                                cx.stop_propagation();
                                this.close_tab_at(side, i, window, cx)
                            }),
                        )),
                )
            })
            .on_click(cx.listener(move |this, _, window, cx| this.show_tab(side, i, window, cx)))
            // Dragged up or down the list, or onto the other side's tabs.
            .on_drag(DraggedTab { side, i, name }, |d: &DraggedTab, _, _, cx| {
                cx.new(|_| d.clone())
            })
            .drag_over::<DraggedTab>(move |s, _, _, cx| {
                s.border_t_2().border_color(theme(cx).accent)
            })
            .on_drop(cx.listener(move |this, d: &DraggedTab, window, cx| {
                this.move_tab((d.side, d.i), (side, i), window, cx)
            }))
    }
}
