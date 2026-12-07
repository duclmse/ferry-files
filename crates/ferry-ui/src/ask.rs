//! A question in a dialog over the window, before something is done that can't easily be undone
//! (deleting files, forgetting a connection): what will happen, and two buttons. Esc or a click
//! on the dimmed window cancels; Enter answers yes only when nothing is lost for good. The
//! window draws the one asked last (`layer`); a new question replaces the one before.

use crate::icons::Icon;
use crate::theme::{size, theme};
use crate::widgets::{dialog_box, dialog_title, icon, word_button};
use gpui::prelude::FluentBuilder;
use gpui::{
    div, px, App, FocusHandle, FontWeight, InteractiveElement, IntoElement, KeyDownEvent,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, Window,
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
    /// Lost for good (no backup, no Trash): the button is red and Enter doesn't answer.
    danger: bool,
    on_yes: Yes,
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
        }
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
    /// The dialog's focus, and what had it before, once the dialog is drawn.
    focus: Option<(FocusHandle, Option<FocusHandle>)>,
}

#[derive(Default)]
struct Asking(Option<Showing>);

impl gpui::Global for Asking {}

/// Takes the question away, giving the focus back to what had it.
fn close(window: &mut Window, cx: &mut App) {
    let back = cx
        .try_global::<Asking>()
        .and_then(|a| a.0.as_ref())
        .and_then(|s| s.focus.as_ref())
        .and_then(|f| f.1.clone());
    cx.set_global(Asking(None));
    if let Some(f) = back {
        window.focus(&f);
    }
    window.refresh();
}

/// Answers yes: the question goes, then what it asked about is done.
fn answer(window: &mut Window, cx: &mut App) {
    let Some(ask) = cx
        .try_global::<Asking>()
        .and_then(|a| a.0.as_ref())
        .map(|s| s.ask.clone())
    else {
        return;
    };
    close(window, cx);
    (ask.on_yes)(window, cx);
}

/// The question over a dimmed window, if one is asked.
pub fn layer(window: &mut Window, cx: &mut App) -> Option<impl IntoElement> {
    let ask = cx.try_global::<Asking>()?.0.as_ref()?.ask.clone();
    // Focused once, when first drawn, so Esc and Enter come here.
    let focus = match cx
        .try_global::<Asking>()
        .and_then(|a| a.0.as_ref())
        .and_then(|s| s.focus.as_ref())
    {
        Some((f, _)) => f.clone(),
        None => {
            let f = cx.focus_handle();
            let before = window.focused(cx);
            window.focus(&f);
            if let Some(s) = cx.global_mut::<Asking>().0.as_mut() {
                s.focus = Some((f.clone(), before));
            }
            f
        }
    };
    let t = theme(cx);
    let danger = ask.danger;
    let yes_fg = t.on_accent;
    let yes_bg = if danger { t.danger } else { t.accent };
    let yes = div()
        .id("ask-yes")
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
        .on_click(|_, window, cx| answer(window, cx));
    Some(
        div()
            .id("ask-layer")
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
                    .track_focus(&focus)
                    .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_key_down(move |e: &KeyDownEvent, window, cx| {
                        match e.keystroke.key.as_str() {
                            "escape" => close(window, cx),
                            "enter" if !danger => answer(window, cx),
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
                            .justify_end()
                            .gap_2()
                            .pt_1()
                            .child(word_button(
                                "ask-no",
                                None,
                                "Cancel",
                                false,
                                t,
                                |_, window, cx| close(window, cx),
                            ))
                            .child(yes),
                    ),
            ),
    )
}
