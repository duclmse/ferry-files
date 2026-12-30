//! The folders joined on a tree's row with the item it shows ("a / b / " of "a / b / c"), each with a
//! menu of its own.

use crate::theme::Theme;
use gpui::{App, Div, IntoElement, MouseButton, MouseDownEvent, Window, div, prelude::*};
use std::rc::Rc;

/// `name`, the row's whole name, with each of the folders `over` it starts with lit under the
/// pointer (`picked`: always), and `on_menu` called with which was right-clicked. The rest of
/// the name is the row's own.
///
/// The name stays one text, cut short as any other: over the same letters, unseen, are the
/// places to click.
pub fn joined_name(
    name: impl IntoElement,
    over: Vec<String>,
    picked: Option<usize>,
    t: Theme,
    on_menu: impl Fn(usize, &MouseDownEvent, &mut Window, &mut App) + 'static,
) -> Div {
    let on_menu = Rc::new(on_menu);
    let parts = over.into_iter().enumerate().map(move |(k, name)| {
        let on_menu = on_menu.clone();
        div()
            .debug_selector(|| format!("joined-{name}"))
            .flex_none()
            .rounded(crate::theme::size::r4())
            .when(picked == Some(k), |d| d.bg(t.selected))
            .hover(|s| s.bg(t.hover_strong))
            .on_mouse_down(MouseButton::Right, move |ev, window, cx| {
                cx.stop_propagation();
                on_menu(k, ev, window, cx)
            })
            .child(name + crate::folder::BETWEEN)
    });
    div()
        .relative()
        .min_w_0()
        .flex()
        .flex_row()
        .items_center()
        .child(
            div()
                .absolute()
                .inset_0()
                .flex()
                .flex_row()
                .items_center()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_color(gpui::transparent_black())
                .children(parts),
        )
        .child(name)
}
