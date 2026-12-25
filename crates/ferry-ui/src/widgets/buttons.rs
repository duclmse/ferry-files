//! Icon buttons, word buttons and toggles, and buttons laid over a row under the pointer.

use super::*;

/// Buttons shown only while the pointer is over `group`, laid over the right end of their row
/// (which must be `relative`) instead of keeping room there, so the row's text runs to its end.
/// They sit on the row's own colours, `base` and the `wash` over it, which cover the text's end.
/// GPUI can't switch `display` on hover (the element would be painted without being laid out),
/// so they're placed over the row rather than added to it.
pub fn hover_over(
    group: impl Into<SharedString>,
    base: Rgba,
    wash: Option<Rgba>,
    child: impl IntoElement,
) -> gpui::Div {
    div()
        .absolute()
        .top_0()
        .bottom_0()
        .right_0()
        // Seen while the keyboard can go to them.
        .opacity(if crate::reach::on() { 1. } else { 0. })
        .group_hover(group, |s| s.opacity(1.))
        .bg(base)
        .rounded_r(size::r8())
        .child(
            div()
                .h_full()
                .pl_1()
                .flex()
                .flex_row()
                .items_center()
                .when_some(wash, |d, w| d.bg(w))
                .rounded_r(size::r8())
                .child(child),
        )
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
    icon_button_in(id, i, label, enabled, t.muted, t, on_click)
}

/// Previous and next, one above the other, beside a find box: as wide as an [`icon_button`], so
/// one under them lines up, and as tall as the row they're in. Faded and inert while `enabled`
/// is false (nothing found).
pub fn step_stack(
    id: &'static str,
    tips: (&'static str, &'static str),
    enabled: bool,
    t: Theme,
    on_prev: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_next: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> gpui::Div {
    let step = |k: &'static str, glyph: Icon, tip: &'static str| {
        div()
            .id((id, if k == "prev" { 0usize } else { 1 }))
            .button_named(tip)
            .flex_1()
            .w(px(size::CTL_SM))
            .flex()
            .items_center()
            .justify_center()
            .rounded(size::r4())
            .child(sized_icon(glyph, 10., t.muted))
            .tooltip(move |_, cx| Tip::view(tip.into(), cx))
            .when(!enabled, |d| d.opacity(0.4).tab_stop(false))
            .when(enabled, |d| d.hover(|s| s.bg(t.hover_strong)))
    };
    let (prev, next) = (
        step("prev", Icon::Up, tips.0),
        step("next", Icon::Down, tips.1),
    );
    let (prev, next) = if enabled {
        (prev.on_click(on_prev), next.on_click(on_next))
    } else {
        (prev, next)
    };
    div().flex_none().flex().flex_col().child(prev).child(next)
}

/// [`icon_button`] for an option that's on or off (wrapping, line numbers): on, its icon is in
/// the accent colour on a faint accent ground, as a group's button that's on.
pub fn icon_toggle(
    id: impl Into<ElementId>,
    i: Icon,
    label: impl Into<SharedString>,
    on: bool,
    t: Theme,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let fg = if on { t.accent } else { t.muted };
    div()
        .flex_none()
        .rounded(size::r8())
        .when(on, |d| {
            d.bg(gpui::Rgba {
                a: 0.14,
                ..t.accent
            })
        })
        .child(icon_button_in(id, i, label, true, fg, t, on_click).aria_toggled(on.into()))
}

/// [`icon_button`] for what a bar is there to do: filled in the accent colour while it can be
/// pressed.
pub fn strong_icon_button(
    id: impl Into<ElementId>,
    i: Icon,
    label: impl Into<SharedString>,
    enabled: bool,
    t: Theme,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let label: SharedString = label.into();
    let fg = if enabled { t.on_accent } else { t.disabled };
    div()
        .id(id)
        .button_named(label.clone())
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(size::CTL_SM))
        .rounded(size::r8())
        .child(icon(i, fg))
        .tooltip(move |_, cx| Tip::view(label.clone(), cx))
        .when(!enabled, |d| d.tab_stop(false))
        .when(enabled, |d| {
            d.bg(t.accent)
                .hover(|s| s.bg(t.accent_hover))
                .active(|s| s.bg(t.accent_pressed))
                .on_click(on_click)
        })
}

/// [`icon_button`] for something that can't be taken back (deleting, losing changes): red.
pub fn danger_icon_button(
    id: impl Into<ElementId>,
    i: Icon,
    label: impl Into<SharedString>,
    enabled: bool,
    t: Theme,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    icon_button_in(id, i, label, enabled, t.danger, t, on_click)
}

pub(crate) fn icon_button_in(
    id: impl Into<ElementId>,
    i: Icon,
    label: impl Into<SharedString>,
    enabled: bool,
    fg: gpui::Rgba,
    t: Theme,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> gpui::Stateful<gpui::Div> {
    let label: SharedString = label.into();
    div()
        .id(id)
        .button_named(label.clone())
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(size::CTL_SM))
        .rounded(size::r8())
        .child(icon(i, if enabled { fg } else { t.disabled }))
        .tooltip(move |_, cx| Tip::view(label.clone(), cx))
        .when(!enabled, |d| d.tab_stop(false))
        .when(enabled, |d| {
            d.hover(|s| s.bg(t.hover_strong).text_color(t.text))
                .active(|s| s.bg(t.line_strong))
                .on_click(on_click)
        })
}

/// A button with words (and an icon, if given): a notice's answer, Connect. A `strong` one is
/// filled with the accent (the action a dialog is for); the others are outlined.
pub fn word_button(
    id: impl Into<ElementId>,
    i: Option<Icon>,
    label: impl Into<SharedString>,
    strong: bool,
    t: Theme,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    word_button_in(id, i, label, strong, t.text, t, on_click)
}

/// [`word_button`] for something that can't be taken back (deleting, losing changes): its words
/// and icon red.
pub fn danger_word_button(
    id: impl Into<ElementId>,
    i: Option<Icon>,
    label: impl Into<SharedString>,
    t: Theme,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    word_button_in(id, i, label, false, t.danger, t, on_click)
}

/// [`word_button`] for an option that's on or off, marked as [`icon_toggle`] marks one.
pub fn word_toggle(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    on: bool,
    t: Theme,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let fg = if on { t.accent } else { t.text };
    div()
        .flex_none()
        .rounded(size::r8())
        .when(on, |d| {
            d.bg(gpui::Rgba {
                a: 0.14,
                ..t.accent
            })
        })
        .child(word_button_in(id, None, label, false, fg, t, on_click).aria_toggled(on.into()))
}

/// [`word_toggle`] as one of the choices of the row `of`, which a screen reader says before it.
pub fn word_choice(
    id: impl Into<ElementId>,
    of: &str,
    label: impl Into<SharedString>,
    on: bool,
    t: Theme,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let label: SharedString = label.into();
    let said = format!("{of}: {label}");
    let fg = if on { t.accent } else { t.text };
    div()
        .flex_none()
        .rounded(size::r8())
        .when(on, |d| {
            d.bg(gpui::Rgba {
                a: 0.14,
                ..t.accent
            })
        })
        .child(
            word_button_in(id, None, label, false, fg, t, on_click)
                .aria_label(said)
                .aria_toggled(on.into()),
        )
}

/// An outlined icon button beside a text box (Browse…), `label` its tooltip: in a row whose items
/// stretch (no `items_center`), it's as tall as the box.
pub fn field_button(
    id: impl Into<ElementId>,
    i: Icon,
    label: impl Into<SharedString>,
    t: Theme,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let label: SharedString = label.into();
    div()
        .id(id)
        .button_named(label.clone())
        .debug_selector({
            let label = label.clone();
            move || format!("icon-{label}")
        })
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .w(px(size::CTL_MD))
        .rounded(size::r8())
        .border_1()
        .border_color(t.line_strong)
        .hover(|s| s.bg(t.hover))
        .active(|s| s.bg(t.hover_strong))
        .child(icon(i, t.muted))
        .tooltip(move |_, cx| Tip::view(label.clone(), cx))
        .on_click(on_click)
}

/// [`word_button`] as wide as what it's in, its words in the middle: Load more under a list.
pub fn wide_word_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    t: Theme,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    word_button_in(id, None, label, false, t.text, t, on_click)
        .flex_1()
        .justify_center()
}

pub(super) fn word_button_in(
    id: impl Into<ElementId>,
    i: Option<Icon>,
    label: impl Into<SharedString>,
    strong: bool,
    weak_fg: gpui::Rgba,
    t: Theme,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> gpui::Stateful<gpui::Div> {
    let fg = if strong { t.on_accent } else { weak_fg };
    let label: SharedString = label.into();
    div()
        .id(id)
        .button_named(label.clone())
        // Tests find a button by its words ("word-Cancel").
        .debug_selector({
            let label = label.clone();
            move || format!("word-{label}")
        })
        .flex()
        .flex_none()
        .items_center()
        .gap_1p5()
        .px_3()
        .h(px(size::CTL_SM))
        .rounded(size::r8())
        .text_color(fg)
        .when(strong, |d| {
            d.bg(t.accent)
                .font_weight(FontWeight::MEDIUM)
                .hover(|s| s.bg(t.accent_hover))
                .active(|s| s.bg(t.accent_pressed))
        })
        .when(!strong, |d| {
            d.border_1()
                .border_color(t.line_strong)
                .hover(|s| s.bg(t.hover))
                .active(|s| s.bg(t.hover_strong))
        })
        .when_some(i, |d, i| d.child(icon(i, fg)))
        .child(label)
        .on_click(on_click)
}

/// An option that's on or off, shown by a few characters (Aa, .*) as editors do, written
/// in the accent colour and bold while on.
pub fn toggle_button(
    id: impl Into<ElementId>,
    glyph: &'static str,
    label: impl Into<SharedString>,
    on: bool,
    t: Theme,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let label: SharedString = label.into();
    div()
        .id(id)
        .toggle_named(label.clone(), on)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .h(px(size::CTL_SM))
        // Narrow: three of them sit in a search box beside the words.
        .min_w(px(20.))
        .px_0p5()
        .rounded(size::r6())
        .text_xs()
        .font_weight(if on {
            FontWeight::BOLD
        } else {
            FontWeight::MEDIUM
        })
        .text_color(if on { t.accent } else { t.muted })
        .hover(move |s| {
            s.bg(t.hover_strong)
                .text_color(if on { t.accent } else { t.text })
        })
        .child(glyph)
        .tooltip(move |_, cx| Tip::view(label.clone(), cx))
        .on_click(on_click)
}
