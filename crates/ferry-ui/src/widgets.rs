//! Small pieces every view uses: icons, icon buttons with a tooltip, word buttons, menus,
//! dialogs and empty states, drawn to the rules in `theme.rs`.

use crate::icons::Icon;
use crate::theme::{size, theme, Theme};
use gpui::{
    div, prelude::*, px, svg, AnyView, App, ClickEvent, Context, ElementId, FontWeight, Rgba,
    SharedString, Window,
};

pub fn icon(i: Icon, color: Rgba) -> impl IntoElement {
    sized_icon(i, 16., color)
}

/// An icon at one of the sizes the design uses: 12, 16, 20 or 32.
pub fn sized_icon(i: Icon, s: f32, color: Rgba) -> gpui::Svg {
    svg()
        .path(i.path())
        .size(px(s))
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
        .size(px(size::CTL_SM))
        .rounded(size::r8())
        .child(icon(i, if enabled { t.muted } else { t.disabled }))
        .tooltip(move |_, cx| Tip::view(label.clone(), cx))
        .when(enabled, |d| {
            d.hover(|s| s.bg(t.hover_strong).text_color(t.text))
                .active(|s| s.bg(t.line_strong))
                .on_click(on_click)
        })
}

/// A previous and a next button joined as one outlined control, split by a hairline: each half
/// is an icon button of its own, with its tooltip, and is greyed when it can't go that way.
pub fn prev_next(
    id: &'static str,
    icons: (Icon, Icon),
    tips: (impl Into<SharedString>, impl Into<SharedString>),
    enabled: (bool, bool),
    t: Theme,
    on_prev: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_next: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    joined(id, false, icons, tips, enabled, t, on_prev, on_next)
}

/// [`prev_next`] with previous above and next below, as small as a text box is tall: for
/// pages and matches that run top to bottom.
pub fn prev_next_stacked(
    id: &'static str,
    icons: (Icon, Icon),
    tips: (impl Into<SharedString>, impl Into<SharedString>),
    enabled: (bool, bool),
    t: Theme,
    on_prev: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_next: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    joined(id, true, icons, tips, enabled, t, on_prev, on_next)
}

#[allow(clippy::too_many_arguments)]
fn joined(
    id: &'static str,
    stacked: bool,
    icons: (Icon, Icon),
    tips: (impl Into<SharedString>, impl Into<SharedString>),
    enabled: (bool, bool),
    t: Theme,
    on_prev: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_next: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let half = |k: usize, i: Icon, tip: SharedString, on: bool| {
        let color = if on { t.muted } else { t.disabled };
        let d = div()
            .id((id, k))
            .flex()
            .flex_none()
            .items_center()
            .justify_center();
        let d = if stacked {
            // Two halves and the borders make a box as tall as the page box beside it.
            d.w(px(size::CTL_SM - 6.))
                .h(px(11.))
                .when(k == 0, |d| d.rounded_t(size::r6()))
                .when(k == 1, |d| {
                    d.rounded_b(size::r6()).border_t_1().border_color(t.line)
                })
                .child(sized_icon(i, 10., color))
        } else {
            d.w(px(size::CTL_SM - 4.))
                .h(px(size::CTL_SM - 2.))
                .when(k == 0, |d| d.rounded_l(size::r8()))
                .when(k == 1, |d| {
                    d.rounded_r(size::r8()).border_l_1().border_color(t.line)
                })
                .child(icon(i, color))
        };
        d.tooltip(move |_, cx| Tip::view(tip.clone(), cx))
            .when(on, |d| {
                d.hover(|s| s.bg(t.hover_strong).text_color(t.text))
                    .active(|s| s.bg(t.line_strong))
            })
    };
    div()
        .flex()
        .when(stacked, |d| d.flex_col())
        .when(!stacked, |d| d.flex_row())
        .flex_none()
        .rounded(if stacked { size::r6() } else { size::r8() })
        .border_1()
        .border_color(t.line)
        .child(half(0, icons.0, tips.0.into(), enabled.0).when(enabled.0, |d| d.on_click(on_prev)))
        .child(half(1, icons.1, tips.1.into(), enabled.1).when(enabled.1, |d| d.on_click(on_next)))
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
    let fg = if strong { t.on_accent } else { t.text };
    div()
        .id(id)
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
        .child(label.into())
        .on_click(on_click)
}

/// An option that's on or off, shown by a few characters (Aa, .*) as editors do, filled with
/// the selection's colour while on.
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
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .h(px(size::CTL_SM))
        .min_w(px(size::CTL_SM))
        .px_1()
        .rounded(size::r8())
        .text_xs()
        .font_weight(FontWeight::MEDIUM)
        .text_color(if on { t.text } else { t.muted })
        .when(on, |d| d.bg(t.selected).border_1().border_color(t.accent))
        .hover(|s| s.bg(t.hover_strong).text_color(t.text))
        .child(glyph)
        .tooltip(move |_, cx| Tip::view(label.clone(), cx))
        .on_click(on_click)
}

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
    let mut m = menu_box(t).min_w(px(160.));
    for (i, label) in options.into_iter().enumerate() {
        let (pick, close) = (on_pick.clone(), on_close.clone());
        m = m.child(menu_item(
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
        ));
    }
    gpui::deferred(
        gpui::anchored().position(at).snap_to_window().child(
            m.id(id)
                .occlude()
                .on_mouse_down_out(move |_, window, cx| on_close(window, cx)),
        ),
    )
    .with_priority(priority)
}

/// A tick box, ticked or not; the row it's in takes the click.
pub fn check_box(on: bool, t: Theme) -> impl IntoElement {
    div()
        .size(px(16.))
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .rounded(size::r4())
        .border_1()
        .border_color(if on { t.accent } else { t.line_strong })
        .when(on, |d| {
            d.bg(t.accent).text_color(t.on_accent).text_xs().child("✓")
        })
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
            .rounded(size::r8())
            .text_xs()
            .bg(t.overlay)
            .text_color(t.text)
            .shadow(t.floating())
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
) -> gpui::Stateful<gpui::Div> {
    let (color, ic) = if enabled {
        (t.text, t.muted)
    } else {
        (t.disabled, t.disabled)
    };
    div()
        .id(id)
        .flex()
        .flex_row()
        .items_center()
        .gap_2p5()
        .px_2()
        .h(px(size::CTL_MD))
        .rounded(size::r8())
        .text_color(color)
        .child(icon(i, ic))
        .child(div().flex_1().child(label.into()))
        .child(div().text_xs().text_color(t.subtle).child(keys))
        .when(enabled, |d| {
            d.hover(|s| s.bg(t.hover_strong))
                .active(|s| s.bg(t.line_strong))
                .on_click(on_click)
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

pub fn separator(t: Theme) -> impl IntoElement {
    div().mx_1().my_1().h(px(1.)).bg(t.line)
}

/// A dialog's panel, `w` wide (420 for a question, 520 for a form): the title is 15 semibold,
/// then the content, then the buttons, Cancel first and the action last.
pub fn dialog_box(t: Theme, w: f32) -> gpui::Div {
    div()
        .w(px(w))
        .max_w_full()
        .p_5()
        .flex()
        .flex_col()
        .gap_3()
        .bg(t.overlay)
        .text_color(t.text)
        .rounded(size::r12())
        .shadow(t.dialog())
}

pub fn dialog_title(text: impl Into<SharedString>) -> impl IntoElement {
    div()
        .text_size(px(15.))
        .font_weight(FontWeight::SEMIBOLD)
        .child(text.into())
}

/// What a view shows when it has nothing to list: a quiet icon, what's missing, what to do.
pub fn empty_state(
    i: Icon,
    title: impl Into<SharedString>,
    hint: Option<SharedString>,
    t: Theme,
) -> impl IntoElement {
    div()
        .size_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap_2()
        .p_6()
        .child(sized_icon(i, 32., t.subtle))
        .child(
            div()
                .text_size(px(15.))
                .text_color(t.muted)
                .child(title.into()),
        )
        .children(hint.map(|h| {
            div()
                .max_w(px(320.))
                .text_xs()
                .text_center()
                .text_color(t.subtle)
                .child(h)
        }))
}

/// A label over a panel's part (Info, Tags): 12 semibold, quiet.
pub fn panel_label(text: impl Into<SharedString>, t: Theme) -> impl IntoElement {
    div()
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(t.muted)
        .child(text.into())
}
