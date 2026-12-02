//! Settings > Sidebar (the Tauri app's `SidebarSettings` in `src/app/connections.rs`): the
//! sidebar's sections in their order, each shown or hidden and moved up or down, and whether
//! the sidebar follows the active pane's folder.

use super::*;
use crate::app::{section_order, SECTIONS};

impl SettingsView {
    pub(super) fn sidebar_tab(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let t = theme(cx);
        let p = prefs(cx);
        let order = section_order(&p.side_order);
        let usual = order.iter().copied().eq(SECTIONS.iter().map(|s| s.0));
        let n = order.len();
        let mut list = div().flex().flex_col();
        for (i, key) in order.iter().copied().enumerate() {
            let title = SECTIONS.iter().find(|s| s.0 == key).map_or("", |s| s.1);
            let shown = !p.side_hidden.contains(key);
            let swap = move |to: usize| {
                move |p: &mut Prefs| {
                    let mut o = section_order(&p.side_order);
                    if to < o.len() {
                        o.swap(i, to);
                    }
                    p.side_order = o.into_iter().map(String::from).collect();
                }
            };
            let (up, down) = (swap(i.saturating_sub(1)), swap(i + 1));
            list = list.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .child(div().flex_1().child(check(
                        SharedString::from(format!("side-{key}")),
                        shown,
                        title,
                        move |p| {
                            if !p.side_hidden.remove(key) {
                                p.side_hidden.insert(key.to_string());
                            }
                        },
                        cx,
                    )))
                    .child(icon_button(
                        SharedString::from(format!("side-up-{key}")),
                        Icon::Up,
                        format!("Move {title} up"),
                        i > 0,
                        t,
                        cx.listener(move |this, _, _, cx| this.set(up, cx)),
                    ))
                    .child(icon_button(
                        SharedString::from(format!("side-down-{key}")),
                        Icon::Down,
                        format!("Move {title} down"),
                        i + 1 < n,
                        t,
                        cx.listener(move |this, _, _, cx| this.set(down, cx)),
                    )),
            );
        }
        div()
            .p_4()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .text_color(t.muted)
                            .child("Sections, in the order the sidebar shows them"),
                    )
                    .when(!usual, |d| {
                        d.child(word_button(
                            "side-reset",
                            Some(Icon::Restore),
                            "Reset",
                            false,
                            t,
                            cx.listener(|this, _, _, cx| this.set(|p| p.side_order.clear(), cx)),
                        ))
                    }),
            )
            .child(list)
            .child(check(
                "side-follow",
                p.follow_folder,
                "Show the current folder in the sidebar",
                |p| p.follow_folder = !p.follow_folder,
                cx,
            ))
            .into_any_element()
    }
}
