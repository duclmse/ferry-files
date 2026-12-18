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
        .opacity(0.)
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
            .flex_1()
            .w(px(size::CTL_SM))
            .flex()
            .items_center()
            .justify_center()
            .rounded(size::r4())
            .child(sized_icon(glyph, 10., t.muted))
            .tooltip(move |_, cx| Tip::view(tip.into(), cx))
            .when(!enabled, |d| d.opacity(0.4))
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
        .child(icon_button_in(id, i, label, true, fg, t, on_click))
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
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(size::CTL_SM))
        .rounded(size::r8())
        .child(icon(i, fg))
        .tooltip(move |_, cx| Tip::view(label.clone(), cx))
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

fn icon_button_in(
    id: impl Into<ElementId>,
    i: Icon,
    label: impl Into<SharedString>,
    enabled: bool,
    fg: gpui::Rgba,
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
        .child(icon(i, if enabled { fg } else { t.disabled }))
        .tooltip(move |_, cx| Tip::view(label.clone(), cx))
        .when(enabled, |d| {
            d.hover(|s| s.bg(t.hover_strong).text_color(t.text))
                .active(|s| s.bg(t.line_strong))
                .on_click(on_click)
        })
}

/// One button of a [`button_group`]: its icon, its tooltip, whether it can be used now, and what
/// a click does.
pub struct GroupButton {
    icon: Icon,
    tip: SharedString,
    enabled: bool,
    on: bool,
    on_click: Box<OnClick>,
}

impl GroupButton {
    /// Marked as on (its panel is open): the icon in the accent colour.
    pub fn on(mut self, on: bool) -> Self {
        self.on = on;
        self
    }
}

type OnClick = dyn Fn(&ClickEvent, &mut Window, &mut App);

pub fn group_button(
    icon: Icon,
    tip: impl Into<SharedString>,
    enabled: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> GroupButton {
    GroupButton {
        icon,
        tip: tip.into(),
        enabled,
        on: false,
        on_click: Box::new(on_click),
    }
}

/// The outline buttons are joined in, side by side.
fn group_box(t: Theme) -> gpui::Div {
    div()
        .flex()
        .flex_row()
        .flex_none()
        .rounded(size::r8())
        .border_1()
        .border_color(t.line)
}

/// A part of a joined group: rounded where it ends the group, split from the one before it by
/// a hairline. Inside the group's 1 px border, its corners are a pixel tighter than the
/// group's, or a filled part's corner leaves a sliver unfilled against the border's curve.
fn segment(id: ElementId, first: bool, last: bool, t: Theme) -> gpui::Stateful<gpui::Div> {
    let r = (size::r8() - px(1.)).max(px(0.));
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .h(px(size::CTL_SM - 2.))
        .when(first, |d| d.rounded_l(r))
        .when(last, |d| d.rounded_r(r))
        .when(!first, |d| d.border_l_1().border_color(t.line))
}

/// An icon button as part of a group, greyed when it can't be used.
fn group_part(
    id: ElementId,
    b: GroupButton,
    first: bool,
    last: bool,
    t: Theme,
) -> gpui::Stateful<gpui::Div> {
    let (tip, on) = (b.tip, b.enabled);
    let color = match (on, b.on) {
        (false, _) => t.disabled,
        (true, true) => t.accent,
        (true, false) => t.muted,
    };
    segment(id, first, last, t)
        .w(px(size::CTL_SM - 4.))
        .child(icon(b.icon, color))
        .tooltip(move |_, cx| Tip::view(tip.clone(), cx))
        .when(on, |d| {
            d.hover(|s| s.bg(t.hover_strong).text_color(t.text))
                .active(|s| s.bg(t.line_strong))
                .on_click(b.on_click)
        })
}

/// Icon buttons that belong together (previous and next, turn left and right) joined as one
/// outlined control, split by hairlines: each is a button of its own, with its tooltip.
pub fn button_group(id: &'static str, buttons: Vec<GroupButton>, t: Theme) -> impl IntoElement {
    let n = buttons.len();
    group_box(t).children(
        buttons
            .into_iter()
            .enumerate()
            .map(|(k, b)| group_part((id, k).into(), b, k == 0, k + 1 == n, t)),
    )
}

/// A button with a menu: the icon does the usual thing (filled with the accent colour when
/// `urgent`, as Save with changes to save), and the chevron beside it opens a menu of the
/// other ways (`on_menu`, with the click).
#[allow(clippy::too_many_arguments)]
pub fn split_button(
    id: &'static str,
    i: Icon,
    label: impl Into<SharedString>,
    urgent: bool,
    menu_label: impl Into<SharedString>,
    t: Theme,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_menu: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let (label, menu_label): (SharedString, SharedString) = (label.into(), menu_label.into());
    // Urgent, the whole button is one accent-filled control (as a primary button is), the
    // chevron set off by a faint line in the text's colour, and each half darkens under the
    // mouse; otherwise it's an outlined control like the others.
    let fill = |d: gpui::Stateful<gpui::Div>| {
        if urgent {
            d.bg(t.accent)
                .hover(|s| s.bg(t.accent_hover))
                .active(|s| s.bg(t.accent_pressed))
        } else {
            d.hover(|s| s.bg(t.hover_strong))
                .active(|s| s.bg(t.line_strong))
        }
    };
    let ink = if urgent { t.on_accent } else { t.muted };
    let mut divider = t.on_accent;
    divider.a = 0.35;
    group_box(t)
        .when(urgent, |d| d.border_color(t.accent))
        .child(
            fill(segment((id, 0usize).into(), true, false, t))
                .w(px(size::CTL_SM - 2.))
                .child(icon(i, ink))
                .tooltip(move |_, cx| Tip::view(label.clone(), cx))
                .on_click(on_click),
        )
        .child(
            fill(segment((id, 1usize).into(), false, true, t))
                .w(px(16.))
                .when(urgent, |d| d.border_color(divider))
                .child(sized_icon(Icon::Down, 10., ink))
                .tooltip(move |_, cx| Tip::view(menu_label.clone(), cx))
                .on_click(on_menu),
        )
}

/// Where a button that opens a menu is drawn, in the window, so the menu can open under it.
pub type Spot = std::rc::Rc<std::cell::Cell<Option<gpui::Bounds<gpui::Pixels>>>>;

/// Put in a `relative` element, keeps `spot` up to date with where that element is drawn.
pub fn track(spot: &Spot) -> impl IntoElement {
    let spot = spot.clone();
    gpui::canvas(move |b, _, _| spot.set(Some(b)), |_, _, _, _| {})
        .absolute()
        .top_0()
        .left_0()
        .size_full()
}

/// Where a menu opened from the button at `spot` goes: right under it, at its left edge (at
/// `click` if it hasn't been drawn yet).
pub fn under(spot: &Spot, click: gpui::Point<gpui::Pixels>) -> gpui::Point<gpui::Pixels> {
    spot.get()
        .map_or(click, |b| b.bottom_left() + gpui::point(px(0.), px(2.)))
}

/// A previous and a next button joined as one outlined control, each greyed when it can't go
/// that way.
pub fn prev_next(
    id: &'static str,
    icons: (Icon, Icon),
    tips: (impl Into<SharedString>, impl Into<SharedString>),
    enabled: (bool, bool),
    t: Theme,
    on_prev: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_next: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    button_group(
        id,
        vec![
            group_button(icons.0, tips.0, enabled.0, on_prev),
            group_button(icons.1, tips.1, enabled.1, on_next),
        ],
        t,
    )
}

/// Zoom out, the zoom now, and zoom in, joined as one control. `mid` adds to the zoom's part what
/// a click (or right click) on it does, and its tooltip.
#[allow(clippy::too_many_arguments)]
pub fn zoom_control(
    id: &'static str,
    label: impl Into<SharedString>,
    tips: (impl Into<SharedString>, impl Into<SharedString>),
    enabled: (bool, bool),
    t: Theme,
    on_out: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_in: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    mid: impl FnOnce(gpui::Stateful<gpui::Div>) -> gpui::Stateful<gpui::Div>,
) -> impl IntoElement {
    let label: SharedString = label.into();
    group_box(t)
        .child(group_part(
            (id, 0usize).into(),
            group_button(Icon::ZoomOut, tips.0, enabled.0, on_out),
            true,
            false,
            t,
        ))
        .child(mid(segment((id, 1usize).into(), false, false, t)
            .min_w(px(46.))
            .px_1()
            .text_xs()
            .text_color(t.muted)
            .hover(|s| s.bg(t.hover_strong).text_color(t.text))
            .child(label)))
        .child(group_part(
            (id, 2usize).into(),
            group_button(Icon::ZoomIn, tips.1, enabled.1, on_in),
            false,
            true,
            t,
        ))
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
    let half = |k: usize, i: Icon, tip: SharedString, on: bool| {
        let color = if on { t.muted } else { t.disabled };
        div()
            .id((id, k))
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            // Two halves and the borders make a box as tall as the page box beside it.
            .w(px(size::CTL_SM - 6.))
            .h(px(11.))
            .when(k == 0, |d| d.rounded_t(size::r6()))
            .when(k == 1, |d| {
                d.rounded_b(size::r6()).border_t_1().border_color(t.line)
            })
            .child(sized_icon(i, 10., color))
            .tooltip(move |_, cx| Tip::view(tip.clone(), cx))
            .when(on, |d| {
                d.hover(|s| s.bg(t.hover_strong).text_color(t.text))
                    .active(|s| s.bg(t.line_strong))
            })
    };
    div()
        .flex()
        .flex_col()
        .flex_none()
        .rounded(size::r6())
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
        .child(word_button_in(id, None, label, false, fg, t, on_click))
}

/// [`word_button`] beside a text box (Browse…): in a row whose items stretch (no
/// `items_center`), it's as tall as the box.
pub fn field_button(
    id: impl Into<ElementId>,
    i: Option<Icon>,
    label: impl Into<SharedString>,
    t: Theme,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    word_button_in(id, i, label, false, t.text, t, on_click).h_auto()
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

fn word_button_in(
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
            // A long list (the languages) scrolls rather than running off the window.
            m.id(id)
                .max_h(px(420.))
                .overflow_y_scroll()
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
            // A long tip (a path, a whole sentence) wraps rather than crossing the window.
            .max_w(px(480.))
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
fn menu_item_in(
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
                .occlude()
                .on_mouse_down_out(move |_, window, cx| on_close(window, cx)),
        ),
    )
    .with_priority(3)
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

/// A search field in a box drawn around it: the magnifier, the field (made with
/// `TextField::set_bare`), then whatever the caller adds, its options (`toggle_button`s) first.
/// Edged in the accent while it has the keyboard, in red when what's typed can't be used.
pub fn search_box(
    field: &gpui::Entity<crate::text_field::TextField>,
    bad: bool,
    window: &Window,
    cx: &App,
) -> gpui::Div {
    boxed_field(field, Some(Icon::Search), bad, window, cx)
}

/// The same box without the magnifier, for a field that goes with a search (Replace with).
pub fn field_box(
    field: &gpui::Entity<crate::text_field::TextField>,
    window: &Window,
    cx: &App,
) -> gpui::Div {
    boxed_field(field, None, false, window, cx)
}

fn boxed_field(
    field: &gpui::Entity<crate::text_field::TextField>,
    lead: Option<Icon>,
    bad: bool,
    window: &Window,
    cx: &App,
) -> gpui::Div {
    let t = theme(cx);
    let edge = if bad {
        t.danger
    } else if field.read(cx).focused(window) {
        t.accent
    } else {
        t.line_strong
    };
    div()
        .flex()
        .flex_row()
        .items_center()
        .h(px(size::CTL_MD))
        // The field keeps 8 px inside itself, so without an icon before it the words start as
        // far in as a plain field's, not twice that.
        .when(lead.is_some(), |d| d.pl_2())
        .pr_1()
        .gap_0p5()
        .bg(t.bg)
        .border_1()
        .border_color(edge)
        .rounded(size::r8())
        .children(lead.map(|i| icon(i, t.muted)))
        .child(div().flex_1().min_w_0().child(field.clone()))
}

#[cfg(test)]
mod submenu_tests {
    use super::*;
    use gpui::{point, Modifiers, TestAppContext};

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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text_field::TextField;
    use gpui::{Context, Entity, Render};

    struct Row(Entity<TextField>);

    impl Render for Row {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            div()
                .flex()
                .flex_row()
                .gap_1()
                .child(
                    div()
                        .flex_1()
                        .debug_selector(|| "box".into())
                        .child(self.0.clone()),
                )
                .child(field_button(
                    "browse",
                    Some(Icon::Folder),
                    "Browse…",
                    theme(cx),
                    |_, _, _| {},
                ))
        }
    }

    /// Browse… beside a text box is as tall as the box, not a button's usual height.
    #[gpui::test]
    fn a_field_button_is_as_tall_as_its_box(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            cx.set_global(crate::theme::Theme::new(
                gpui::WindowAppearance::Light,
                Default::default(),
            ));
            cx.set_global(crate::settings::Prefs::default());
        });
        let (_row, cx) = cx.add_window_view(|_, cx| Row(cx.new(|cx| TextField::new("", 0..0, cx))));
        cx.run_until_parked();
        let mut h = |id: &'static str| f32::from(cx.debug_bounds(id).unwrap().size.height);
        let (b, f) = (h("word-Browse…"), h("box"));
        assert!((b - f).abs() < 0.5, "button {b}, box {f}");
    }
}
