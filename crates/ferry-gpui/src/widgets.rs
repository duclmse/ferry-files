//! Small pieces every view uses: icons, icon buttons with a tooltip, word buttons and menus.

use crate::icons::Icon;
use crate::theme::{theme, Theme};
use gpui::{
    div, prelude::*, px, svg, AnyView, App, ClickEvent, Context, ElementId, Rgba, SharedString,
    Window,
};

pub fn icon(i: Icon, color: Rgba) -> impl IntoElement {
    svg()
        .path(i.path())
        .size(px(16.))
        .flex_none()
        .text_color(color)
}

/// A button showing an icon, with what it does shown when the pointer rests on it.
pub fn icon_button(
    id: impl Into<ElementId>,
    i: Icon,
    label: impl Into<SharedString>,
    enabled: bool,
    t: Theme,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let label: SharedString = label.into();
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(26.))
        .rounded_md()
        .child(icon(i, if enabled { t.text } else { t.line }))
        .tooltip(move |_, cx| Tip::view(label.clone(), cx))
        .when(enabled, |d| d.hover(|s| s.bg(t.hover)).on_click(on_click))
}

/// A button with words (and an icon, if given): a notice's answer, Connect.
pub fn word_button(
    id: impl Into<ElementId>,
    i: Option<Icon>,
    label: impl Into<SharedString>,
    strong: bool,
    t: Theme,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let (bg, fg) = if strong {
        (t.accent, t.on_accent)
    } else {
        (t.side, t.text)
    };
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .gap_1()
        .px_2()
        .h(px(24.))
        .rounded_md()
        .border_1()
        .border_color(t.line)
        .bg(bg)
        .text_color(fg)
        .hover(|s| s.opacity(0.85))
        .when_some(i, |d, i| d.child(icon(i, fg)))
        .child(label.into())
        .on_click(on_click)
}

/// A tick box, ticked or not; the row it's in takes the click.
pub fn check_box(on: bool, t: Theme) -> impl IntoElement {
    div()
        .size(px(16.))
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .rounded_sm()
        .border_1()
        .border_color(if on { t.accent } else { t.line })
        .when(on, |d| d.bg(t.accent).text_color(t.on_accent).child("✓"))
}

pub struct Tip {
    text: SharedString,
}

impl Tip {
    pub fn view(text: SharedString, cx: &mut App) -> AnyView {
        cx.new(|_| Tip { text }).into()
    }
}

impl Render for Tip {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        div()
            .px_2()
            .py_1()
            .rounded_md()
            .text_xs()
            .bg(t.side)
            .text_color(t.text)
            .border_1()
            .border_color(t.line)
            .child(self.text.clone())
    }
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
) -> impl IntoElement {
    let color = if enabled { t.text } else { t.line };
    div()
        .id(id)
        .flex()
        .flex_row()
        .items_center()
        .gap_2()
        .px_2()
        .h(px(26.))
        .rounded_sm()
        .text_color(color)
        .child(icon(i, color))
        .child(div().flex_1().child(label.into()))
        .child(div().text_xs().text_color(t.muted).child(keys))
        .when(enabled, |d| d.hover(|s| s.bg(t.hover)).on_click(on_click))
}

/// A context menu's box.
pub fn menu_box(t: Theme) -> gpui::Div {
    div()
        .min_w(px(220.))
        .p_1()
        .flex()
        .flex_col()
        .bg(t.side)
        .border_1()
        .border_color(t.line)
        .rounded_md()
        .shadow_md()
}

pub fn separator(t: Theme) -> impl IntoElement {
    div().my_1().h(px(1.)).bg(t.line)
}
