//! Context menus, their items and submenus, and dropdowns.

use super::*;
use crate::scrollbar::WheelOnAxis;
use gpui::Role;

/// A small menu of values under a button, for choosing one of several: the one now chosen is
/// ticked. It floats at `at` over what's drawn with a lower `priority`; `on_pick` gets the
/// index picked, and `on_close` is called after a pick and for a click outside it. The owner
/// closes it on Escape itself.
#[allow(clippy::too_many_arguments)]
pub fn dropdown(
    id: impl Into<ElementId>,
    at: gpui::Point<gpui::Pixels>,
    options: Vec<SharedString>,
    current: usize,
    t: Theme,
    priority: usize,
    on_pick: impl Fn(usize, &mut Window, &mut App) + Clone + 'static,
    on_close: impl Fn(&mut Window, &mut App) + Clone + 'static,
) -> impl IntoElement {
    let n = options.len();
    let mut m = menu_box(t).min_w(px(160.));
    for (i, label) in options.into_iter().enumerate() {
        let (pick, close) = (on_pick.clone(), on_close.clone());
        m = m.child(
            menu_item(
                ("dropdown-item", i),
                if i == current {
                    Icon::Check
                } else {
                    Icon::Blank
                },
                label,
                "",
                true,
                t,
                move |_, window, cx| {
                    pick(i, window, cx);
                    close(window, cx);
                },
            )
            .role(Role::MenuItemRadio)
            .aria_toggled((i == current).into())
            .aria_position_in_set(i + 1)
            .aria_size_of_set(n),
        );
    }
    gpui::deferred(
        gpui::anchored().position(at).snap_to_window().child(
            // A long list (the languages) scrolls rather than running off the window.
            m.id(id)
                .role(Role::Menu)
                .max_h(px(420.))
                .overflow_y_scroll()
                .wheel_on_axis()
                .occlude()
                .on_mouse_down_out(move |_, window, cx| on_close(window, cx)),
        ),
    )
    .with_priority(priority)
}

/// The box a [`dropdown`] opens from in a form: the value now chosen, and a ⌄. `on_click` opens
/// the menu.
pub fn dropdown_box(
    id: impl Into<ElementId>,
    value: impl Into<SharedString>,
    t: Theme,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> gpui::Stateful<gpui::Div> {
    let value: SharedString = value.into();
    div()
        .id(id)
        .role(Role::ComboBox)
        .reached()
        .aria_value(value.clone())
        .flex()
        .flex_row()
        .items_center()
        .gap_2()
        .px_2()
        .h(px(size::CTL_MD))
        .rounded(size::r8())
        .border_1()
        .border_color(t.line_strong)
        .hover(|s| s.bg(t.hover))
        .child(div().flex_1().min_w_0().truncate().child(value))
        .child(sized_icon(Icon::Down, 12., t.muted))
        .on_click(on_click)
}

/// One line of a context menu: an icon, the words, and the keys that do the same.
pub fn menu_item(
    id: impl Into<ElementId>,
    i: Icon,
    label: impl Into<SharedString>,
    keys: &'static str,
    enabled: bool,
    t: Theme,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> gpui::Stateful<gpui::Div> {
    menu_item_in(id, i, label, keys, enabled, false, t, on_click)
}

/// [`menu_item`] for something that can't be taken back (deleting, losing changes): red.
pub fn danger_menu_item(
    id: impl Into<ElementId>,
    i: Icon,
    label: impl Into<SharedString>,
    keys: &'static str,
    enabled: bool,
    t: Theme,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> gpui::Stateful<gpui::Div> {
    menu_item_in(id, i, label, keys, enabled, true, t, on_click)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn menu_item_in(
    id: impl Into<ElementId>,
    i: Icon,
    label: impl Into<SharedString>,
    keys: &'static str,
    enabled: bool,
    danger: bool,
    t: Theme,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> gpui::Stateful<gpui::Div> {
    let (color, ic) = if enabled && danger {
        (t.danger, t.danger)
    } else if enabled {
        (t.text, t.muted)
    } else {
        (t.disabled, t.disabled)
    };
    // "›" at the end of its keys: a chevron, for an item whose submenu can't open now (one that
    // can has a `submenu_button`).
    let (keys, opens) = match keys.strip_suffix('›') {
        Some(k) => (k.trim_end(), true),
        None => (keys, false),
    };
    let label: SharedString = label.into();
    div()
        .id(id)
        .named(Role::MenuItem, label.clone())
        .reached()
        .when(!keys.is_empty(), |d| d.aria_keyshortcuts(keys))
        .when(matches!(i, Icon::Check), |d| d.aria_toggled(true.into()))
        .flex()
        .flex_row()
        .items_center()
        .gap_2p5()
        .px_2()
        .h(px(size::CTL_MD))
        .rounded(size::r8())
        .text_color(color)
        .child(icon(i, ic))
        .child(div().flex_1().child(label))
        .child(div().text_xs().text_color(t.subtle).child(keys))
        // A short line, then the chevron close after it.
        .when(opens, |d| {
            d.child(
                div()
                    .flex_none()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .child(div().w(px(1.)).h(px(14.)).bg(t.line))
                    .child(sized_icon(Icon::Right, 12., t.subtle)),
            )
        })
        .when(enabled, |d| {
            d.hover(|s| s.bg(t.hover_strong))
                .active(|s| s.bg(t.line_strong))
                .on_click(on_click)
        })
}

/// The chevron at the end of a menu item that has a submenu, to add as the item's last child: the
/// submenu opens (`on_open`) with the pointer on it, not on the rest of the item, or with a click,
/// which isn't the item's. `open`: it's open now.
pub fn submenu_button(
    id: impl Into<ElementId>,
    open: bool,
    t: Theme,
    on_open: impl Fn(&mut Window, &mut App) + Clone + 'static,
) -> impl IntoElement {
    let on_hover = on_open.clone();
    div()
        .id(id)
        .fold_named("More", open)
        // To the item's edge, over its padding: the submenu is right beside it.
        .mr(px(-8.))
        .w(px(30.))
        .h_full()
        .flex_none()
        .flex()
        .flex_row()
        .items_center()
        .rounded(size::r8())
        .when(open, |d| d.bg(t.line_strong))
        .hover(|s| s.bg(t.line_strong))
        .child(div().w(px(1.)).h(px(14.)).bg(t.line))
        .child(
            div()
                .flex_1()
                .flex()
                .justify_center()
                .child(sized_icon(Icon::Right, 12., t.subtle)),
        )
        .on_hover(move |on, window, cx| {
            if *on {
                on_hover(window, cx)
            }
        })
        .on_click(move |_, window, cx| {
            cx.stop_propagation();
            on_open(window, cx)
        })
}

/// A context menu's box: it floats over the window, so it has a shadow and no edge.
pub fn menu_box(t: Theme) -> gpui::Div {
    div()
        .min_w(px(220.))
        .p_1p5()
        .flex()
        .flex_col()
        .bg(t.overlay)
        .rounded(size::r12())
        .shadow(t.floating())
}

/// The menu of an item listed in an archive, at `at`: Copy, to paste it outside.
pub fn copy_menu(
    id: &'static str,
    at: gpui::Point<gpui::Pixels>,
    t: Theme,
    on_copy: impl Fn(&mut Window, &mut App) + Clone + 'static,
    on_close: impl Fn(&mut Window, &mut App) + Clone + 'static,
) -> impl IntoElement {
    let close = on_close.clone();
    let m = menu_box(t).min_w(px(160.)).child(menu_item(
        (id, 0usize),
        Icon::Copy,
        "Copy",
        "",
        true,
        t,
        move |_, window, cx| {
            on_copy(window, cx);
            close(window, cx);
        },
    ));
    gpui::deferred(
        gpui::anchored().position(at).snap_to_window().child(
            m.id(id)
                .role(Role::Menu)
                .occlude()
                .on_mouse_down_out(move |_, window, cx| on_close(window, cx)),
        ),
    )
    .with_priority(3)
}

pub fn separator(t: Theme) -> impl IntoElement {
    div().mx_1().my_1().h(px(1.)).bg(t.line)
}

#[cfg(test)]
mod submenu_tests {
    use super::*;
    use gpui::{Modifiers, TestAppContext, point};

    /// An item with a submenu: whether that's open, and the clicks the item had.
    struct Host(bool, usize);

    impl Render for Host {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let t = theme(cx);
            let me = cx.entity().downgrade();
            let click = cx.listener(|this, _, _, _| this.1 += 1);
            div().w(px(200.)).child(
                menu_item("item", Icon::Copy, "Copy", "", true, t, click).child(submenu_button(
                    "more",
                    self.0,
                    t,
                    move |_, cx| {
                        let _ = me.update(cx, |this, cx| {
                            this.0 = true;
                            cx.notify();
                        });
                    },
                )),
            )
        }
    }

    #[gpui::test]
    fn a_submenu_opens_from_its_chevron_alone(cx: &mut TestAppContext) {
        cx.update(|cx| {
            cx.set_global(Theme::new(
                gpui::WindowAppearance::Light,
                Default::default(),
            ))
        });
        let (host, cx) = cx.add_window_view(|_, _| Host(false, 0));
        let (item, chevron) = (point(px(100.), px(15.)), point(px(185.), px(15.)));
        let mut state = |at, click: bool| {
            cx.simulate_mouse_move(at, None, Modifiers::none());
            if click {
                cx.simulate_click(at, Modifiers::none());
            }
            cx.run_until_parked();
            host.read_with(cx, |h, _| (h.0, h.1))
        };
        assert_eq!(state(item, false), (false, 0));
        assert_eq!(state(item, true), (false, 1));
        assert_eq!(state(chevron, false), (true, 1));
        // Its click isn't the item's.
        assert_eq!(state(chevron, true), (true, 1));
    }
}
