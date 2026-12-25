//! Buttons joined as one outlined control (previous and next, zoom), split buttons, and where
//! a button that opens a menu was drawn.

use super::*;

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

pub(super) type OnClick = dyn Fn(&ClickEvent, &mut Window, &mut App);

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
pub(super) fn group_box(t: Theme) -> gpui::Div {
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
pub(super) fn segment(
    id: ElementId,
    first: bool,
    last: bool,
    t: Theme,
) -> gpui::Stateful<gpui::Div> {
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
pub(super) fn group_part(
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
        .button_named(tip.clone())
        // Said only of one that's on: most of these aren't switches.
        .when(b.on, |d| d.aria_toggled(true.into()))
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
                .button_named(label.clone())
                .child(icon(i, ink))
                .tooltip(move |_, cx| Tip::view(label.clone(), cx))
                .on_click(on_click),
        )
        .child(
            fill(segment((id, 1usize).into(), false, true, t))
                .w(px(16.))
                .when(urgent, |d| d.border_color(divider))
                .child(sized_icon(Icon::Down, 10., ink))
                .button_named(menu_label.clone())
                .tooltip(move |_, cx| Tip::view(menu_label.clone(), cx))
                .on_click(on_menu),
        )
}

/// [`split_button`] with words: the icon and `label` do the usual thing, and the chevron beside
/// them opens a menu of the ways to do it (`on_menu`, with the click).
#[allow(clippy::too_many_arguments)]
pub fn word_split_button(
    id: &'static str,
    i: Icon,
    label: impl Into<SharedString>,
    tip: impl Into<SharedString>,
    menu_label: impl Into<SharedString>,
    t: Theme,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_menu: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let (label, tip, menu_label): (SharedString, SharedString, SharedString) =
        (label.into(), tip.into(), menu_label.into());
    let fill = |d: gpui::Stateful<gpui::Div>| {
        d.hover(|s| s.bg(t.hover_strong))
            .active(|s| s.bg(t.line_strong))
    };
    group_box(t)
        .child(
            fill(segment((id, 0usize).into(), true, false, t))
                .px_2()
                .gap_1()
                .text_color(t.text)
                .button_named(label.clone())
                .aria_description(tip.clone())
                .child(icon(i, t.muted))
                .child(label)
                .tooltip(move |_, cx| Tip::view(tip.clone(), cx))
                .on_click(on_click),
        )
        .child(
            fill(segment((id, 1usize).into(), false, true, t))
                .w(px(18.))
                .child(sized_icon(Icon::Down, 10., t.muted))
                .button_named(menu_label.clone())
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
            .button_named(SharedString::from(format!("Zoom, {label}")))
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
            .button_named(tip.clone())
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
