//! A question in a dialog over the window, before something is done that can't easily be undone
//! (deleting files, forgetting a connection): what will happen, and two buttons, or three when
//! it can be done another way (`or`). The button that does it has the focus, so Enter or Space
//! answers yes; Tab moves the focus to the others and back. Esc or a click on the dimmed window cancels. The window draws the one asked last
//! (`layer`); a new question replaces the one before.

pub mod clash;
pub mod merge;
pub mod name;
pub mod options;
pub mod password;
pub mod signed;
pub mod web;

use crate::icons::Icon;
use crate::theme::{size, theme};
use crate::widgets::Named as _;
use crate::widgets::{dialog_box, dialog_title, icon, word_button};
use gpui::prelude::FluentBuilder;
use gpui::{
    App, FocusHandle, FontWeight, InteractiveElement, IntoElement, KeyDownEvent, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, Window, div, px,
};
use std::rc::Rc;

/// What's done on yes.
type Yes = Rc<dyn Fn(&mut Window, &mut App)>;

/// A question to ask.
pub struct Ask {
    title: SharedString,
    body: SharedString,
    yes: SharedString,
    icon: Option<Icon>,
    /// Lost for good (no backup, no Trash): the button is red.
    danger: bool,
    on_yes: Yes,
    /// Another way to do it, and its button.
    other: Option<(SharedString, Yes)>,
}

impl Ask {
    /// Asks `title`, explained by `body`, with `yes` the button that does it.
    pub fn new(
        title: impl Into<SharedString>,
        body: impl Into<SharedString>,
        yes: impl Into<SharedString>,
        on_yes: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        Ask {
            title: title.into(),
            body: body.into(),
            yes: yes.into(),
            icon: None,
            danger: false,
            on_yes: Rc::new(on_yes),
            other: None,
        }
    }

    /// Offers another way too, by a button of its own beside the first.
    pub fn or(
        mut self,
        label: impl Into<SharedString>,
        on_other: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        self.other = Some((label.into(), Rc::new(on_other)));
        self
    }

    pub fn icon(mut self, i: Icon) -> Self {
        self.icon = Some(i);
        self
    }

    pub fn danger(mut self) -> Self {
        self.danger = true;
        self
    }

    /// Puts the question over the window.
    pub fn show(self, cx: &mut App) {
        cx.set_global(Asking(Some(Showing {
            ask: Rc::new(self),
            focus: None,
        })));
        cx.refresh_windows();
    }
}

struct Showing {
    ask: Rc<Ask>,
    /// The buttons' focus, and what had it before, once the dialog is drawn.
    focus: Option<Focus>,
}

#[derive(Clone)]
struct Focus {
    yes: FocusHandle,
    /// Used only when there's another way.
    other: FocusHandle,
    no: FocusHandle,
    before: Option<FocusHandle>,
}

#[derive(Default)]
struct Asking(Option<Showing>);

/// Whether a question is up.
pub fn asking(cx: &App) -> bool {
    cx.try_global::<Asking>().is_some_and(|a| a.0.is_some())
}

impl gpui::Global for Asking {}

/// The question asked now, its title.
#[cfg(test)]
pub fn asked(cx: &App) -> Option<String> {
    let s = cx.try_global::<Asking>()?.0.as_ref()?;
    Some(s.ask.title.to_string())
}

/// Answers yes, as its button does.
#[cfg(test)]
pub fn say_yes(window: &mut Window, cx: &mut App) {
    answer(window, cx, false)
}

/// Takes the question away, giving the focus back to what had it.
fn close(window: &mut Window, cx: &mut App) {
    let back = cx
        .try_global::<Asking>()
        .and_then(|a| a.0.as_ref())
        .and_then(|s| s.focus.as_ref())
        .and_then(|f| f.before.clone());
    cx.set_global(Asking(None));
    if let Some(f) = back {
        window.focus(&f, cx);
    }
    window.refresh();
}

/// Answers yes, or the other way: the question goes, then what it asked about is done.
fn answer(window: &mut Window, cx: &mut App, other: bool) {
    let Some(ask) = cx
        .try_global::<Asking>()
        .and_then(|a| a.0.as_ref())
        .map(|s| s.ask.clone())
    else {
        return;
    };
    close(window, cx);
    match ask.other.as_ref().filter(|_| other) {
        Some((_, act)) => act(window, cx),
        None => (ask.on_yes)(window, cx),
    }
}

/// The question over a dimmed window, if one is asked.
pub fn layer(window: &mut Window, cx: &mut App) -> Option<impl IntoElement + use<>> {
    let ask = cx.try_global::<Asking>()?.0.as_ref()?.ask.clone();
    // The button that does it takes the focus once, when first drawn, so keys come here.
    let focus = match cx
        .try_global::<Asking>()
        .and_then(|a| a.0.as_ref())
        .and_then(|s| s.focus.clone())
    {
        Some(f) => f,
        None => {
            let f = Focus {
                yes: cx.focus_handle(),
                other: cx.focus_handle(),
                no: cx.focus_handle(),
                before: window.focused(cx),
            };
            window.focus(&f.yes, cx);
            if let Some(s) = cx.global_mut::<Asking>().0.as_mut() {
                s.focus = Some(f.clone());
            }
            f
        }
    };
    let on_no = focus.no.is_focused(window);
    let on_other = focus.other.is_focused(window);
    let t = theme(cx);
    // A ring around the button with the focus.
    let ring = move |focused: bool, button: gpui::AnyElement| {
        div()
            .rounded(size::r8() + px(2.))
            .border_2()
            .border_color(if focused {
                gpui::Rgba {
                    a: 0.45,
                    ..t.accent
                }
            } else {
                gpui::Rgba { a: 0., ..t.accent }
            })
            .child(button)
    };
    let danger = ask.danger;
    let yes_fg = t.on_accent;
    let yes_bg = if danger { t.danger } else { t.accent };
    let yes = div()
        .id("ask-yes")
        .named(gpui::Role::Button, ask.yes.clone())
        .flex()
        .flex_none()
        .items_center()
        .gap_1p5()
        .px_3()
        .h(px(size::CTL_SM))
        .rounded(size::r8())
        .bg(yes_bg)
        .text_color(yes_fg)
        .font_weight(FontWeight::MEDIUM)
        .when(!danger, |d| {
            d.hover(move |s| s.bg(t.accent_hover))
                .active(move |s| s.bg(t.accent_pressed))
        })
        .when_some(ask.icon, |d, i| d.child(icon(i, yes_fg)))
        .child(ask.yes.clone())
        .track_focus(&focus.yes)
        .on_click(|_, window, cx| answer(window, cx, false));
    let no = div()
        .id("ask-no-focus")
        .named(gpui::Role::Group, "Cancel")
        .track_focus(&focus.no)
        .child(word_button(
            "ask-no",
            None,
            "Cancel",
            false,
            t,
            |_, window, cx| close(window, cx),
        ));
    let other = ask.other.as_ref().map(|(label, _)| {
        div()
            .id("ask-other-focus")
            .named(gpui::Role::Group, label.clone())
            .track_focus(&focus.other)
            .child(word_button(
                "ask-other",
                None,
                label.clone(),
                false,
                t,
                |_, window, cx| answer(window, cx, true),
            ))
    });
    let (other_f, no_f) = (focus.other.clone(), focus.no.clone());
    // As they are from left to right.
    let mut order = vec![focus.no.clone(), focus.yes.clone()];
    if other.is_some() {
        order.insert(1, focus.other.clone());
    }
    Some(
        div()
            .id("ask-layer")
            .key_context("OverAsk")
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .p_4()
            .bg(t.veil)
            .on_mouse_down(gpui::MouseButton::Left, |_, window, cx| close(window, cx))
            .child(
                dialog_box(t, 420.)
                    .id("ask")
                    .role(gpui::Role::AlertDialog)
                    .aria_label(ask.title.clone())
                    .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_key_down(move |e: &KeyDownEvent, window, cx| {
                        match e.keystroke.key.as_str() {
                            "escape" => close(window, cx),
                            "enter" | "space" if no_f.is_focused(window) => close(window, cx),
                            "enter" | "space" => answer(window, cx, other_f.is_focused(window)),
                            "tab" | "left" | "right" => {
                                let back = e.keystroke.key == "left" || e.keystroke.modifiers.shift;
                                let n = order.len();
                                let at = order.iter().position(|f| f.is_focused(window));
                                let to = at.unwrap_or(n - 1) + if back { n - 1 } else { 1 };
                                window.focus(&order[to % n], cx);
                                window.refresh();
                            }
                            _ => return,
                        }
                        cx.stop_propagation();
                    })
                    .child(dialog_title(ask.title.clone()))
                    .child(div().text_sm().text_color(t.muted).child(ask.body.clone()))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .flex_wrap()
                            .justify_end()
                            .gap_2()
                            .pt_1()
                            .child(ring(on_no, no.into_any_element()))
                            .children(other.map(|b| ring(on_other, b.into_any_element())))
                            .child(ring(!on_no && !on_other, yes.into_any_element())),
                    ),
            ),
    )
}
