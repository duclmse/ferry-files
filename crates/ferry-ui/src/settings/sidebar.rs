//! Settings > Sidebar: the sidebar's sections in their order, each shown or hidden and moved up or
//! down (or dragged to its place), and whether the sidebar follows the active pane's folder.

use super::*;
use crate::app::{section_order, SECTIONS};

/// A sidebar section being dragged to another place in the order: its key, and its name, shown
/// under the pointer.
#[derive(Clone)]
struct SectionDrag {
    key: &'static str,
    title: SharedString,
}

impl Render for SectionDrag {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        div()
            .px_3()
            .py_1()
            .rounded(crate::theme::size::r8())
            .bg(t.overlay)
            .shadow(t.floating())
            .border_1()
            .border_color(t.accent)
            .text_color(t.text)
            .child(self.title.clone())
    }
}

/// `order` with `key` taken out and put in at `to` (an index in `order` as it was): before
/// what was there, or last for `to` past the end.
fn moved(order: &[&'static str], key: &str, to: usize) -> Vec<&'static str> {
    let Some(from) = order.iter().position(|k| *k == key) else {
        return order.to_vec();
    };
    let mut o = order.to_vec();
    let k = o.remove(from);
    let at = if to > from { to - 1 } else { to };
    o.insert(at.min(o.len()), k);
    o
}

impl SettingsView {
    pub(super) fn sidebar_tab(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let t = theme(cx);
        let p = prefs(cx);
        let order = section_order(&p.side_order);
        let usual = order.iter().copied().eq(SECTIONS.iter().map(|s| s.0));
        let n = order.len();
        // Under their heading, indented.
        let mut list = div().flex().flex_col().pl_4();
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
            let drag = SectionDrag {
                key,
                title: title.into(),
            };
            list = list.child(
                div()
                    .id(SharedString::from(format!("side-row-{key}")))
                    .border_t_2()
                    .border_color(gpui::transparent_black())
                    .on_drag(drag, |d, _, _, cx| cx.new(|_| d.clone()))
                    // Dropped here, it goes before this one.
                    .drag_over::<SectionDrag>(|s, _, _, cx| s.border_color(theme(cx).accent))
                    .on_drop(cx.listener(move |this, d: &SectionDrag, _, cx| {
                        let k = d.key;
                        this.set(
                            move |p| {
                                let o = moved(&section_order(&p.side_order), k, i);
                                p.side_order = o.into_iter().map(String::from).collect();
                            },
                            cx,
                        )
                    }))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .px_2()
                    .rounded(crate::theme::size::r6())
                    .hover(|s| s.bg(t.hover))
                    .child(
                        div()
                            .id(SharedString::from(format!("side-grip-{key}")))
                            .cursor_grab()
                            .tooltip(|_, cx| {
                                crate::widgets::Tip::view("Drag to move it".into(), cx)
                            })
                            .child(icon(Icon::Menu, t.muted)),
                    )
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
                    // Up and down, one over the other.
                    .child(
                        div()
                            .flex_none()
                            .flex()
                            .flex_col()
                            .child(nudge(
                                SharedString::from(format!("side-up-{key}")),
                                Icon::Up,
                                format!("Move {title} up"),
                                i > 0,
                                t,
                                cx.listener(move |this, _, _, cx| this.set(up, cx)),
                            ))
                            .child(nudge(
                                SharedString::from(format!("side-down-{key}")),
                                Icon::Down,
                                format!("Move {title} down"),
                                i + 1 < n,
                                t,
                                cx.listener(move |this, _, _, cx| this.set(down, cx)),
                            )),
                    ),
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
                        d.child(icon_button(
                            "side-reset",
                            Icon::Restore,
                            "Reset",
                            true,
                            t,
                            cx.listener(|this, _, _, cx| this.set(|p| p.side_order.clear(), cx)),
                        ))
                    }),
            )
            .child(
                list.child(
                    // Dropped under the last, it goes last.
                    div()
                        .id("side-row-end")
                        .h(px(12.))
                        .border_t_2()
                        .border_color(gpui::transparent_black())
                        .drag_over::<SectionDrag>(|s, _, _, cx| s.border_color(theme(cx).accent))
                        .on_drop(cx.listener(move |this, d: &SectionDrag, _, cx| {
                            let k = d.key;
                            this.set(
                                move |p| {
                                    let o = moved(&section_order(&p.side_order), k, n);
                                    p.side_order = o.into_iter().map(String::from).collect();
                                },
                                cx,
                            )
                        })),
                ),
            )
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

/// Half a move control: a small arrow, the other half over or under it.
fn nudge(
    id: SharedString,
    i: Icon,
    tip: String,
    enabled: bool,
    t: crate::theme::Theme,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
) -> gpui::Stateful<gpui::Div> {
    let tip: SharedString = tip.into();
    div()
        .id(id)
        .w(px(22.))
        .h(px(13.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(crate::theme::size::r4())
        .child(crate::widgets::sized_icon(
            i,
            12.,
            if enabled { t.muted } else { t.disabled },
        ))
        .when(enabled, |d| {
            d.cursor_pointer()
                .hover(|s| s.bg(t.hover_strong))
                .on_click(on_click)
        })
        .tooltip(move |_, cx| crate::widgets::Tip::view(tip.clone(), cx))
}

#[cfg(test)]
mod tests {
    use super::moved;

    #[test]
    fn a_section_dragged_goes_before_the_one_dropped_on() {
        let o = ["a", "b", "c", "d"];
        assert_eq!(moved(&o, "a", 2), ["b", "a", "c", "d"]);
        assert_eq!(moved(&o, "d", 0), ["d", "a", "b", "c"]);
        assert_eq!(moved(&o, "b", 4), ["a", "c", "d", "b"]);
        assert_eq!(moved(&o, "c", 2), o);
        assert_eq!(moved(&o, "x", 1), o);
    }
}
