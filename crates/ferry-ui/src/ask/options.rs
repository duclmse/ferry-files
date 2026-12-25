//! How something is made (a picture or a video converted): a dialog over the window with a few
//! rows of choices, one lit in each. Cancel makes nothing.

use crate::theme::theme;
use crate::widgets::{dialog_box, dialog_title, word_button, word_choice};
use gpui::StatefulInteractiveElement as _;
use gpui::{
    App, FocusHandle, InteractiveElement, IntoElement, KeyDownEvent, ParentElement, SharedString,
    Styled, Window, div, px,
};
use std::rc::Rc;

/// A row of choices.
pub struct Row {
    pub label: &'static str,
    pub choices: Vec<SharedString>,
    /// The one lit.
    pub on: usize,
    /// Whether it's shown, by what's lit in each row.
    pub shown: fn(&[usize]) -> bool,
}

impl Row {
    pub fn new(label: &'static str, choices: &[&'static str], on: usize) -> Row {
        Row {
            label,
            choices: choices.iter().map(|c| (*c).into()).collect(),
            on: on.min(choices.len().saturating_sub(1)),
            shown: |_| true,
        }
    }

    pub fn when(mut self, shown: fn(&[usize]) -> bool) -> Row {
        self.shown = shown;
        self
    }
}

/// What's done with the choice lit in each row.
type Done = Rc<dyn Fn(Vec<usize>, &mut Window, &mut App)>;

struct Showing {
    title: SharedString,
    about: SharedString,
    /// The button that does it.
    yes: SharedString,
    rows: Vec<Row>,
    done: Done,
    /// The dialog's focus, and what had it before, once it's drawn.
    focus: Option<(FocusHandle, Option<FocusHandle>)>,
}

impl Showing {
    fn lit(&self) -> Vec<usize> {
        self.rows.iter().map(|r| r.on).collect()
    }
}

#[derive(Default)]
struct Asking(Option<Showing>);

impl gpui::Global for Asking {}

pub fn ask(
    (title, about, yes): (
        impl Into<SharedString>,
        impl Into<SharedString>,
        impl Into<SharedString>,
    ),
    rows: Vec<Row>,
    done: impl Fn(Vec<usize>, &mut Window, &mut App) + 'static,
    cx: &mut App,
) {
    cx.set_global(Asking(Some(Showing {
        title: title.into(),
        about: about.into(),
        yes: yes.into(),
        rows,
        done: Rc::new(done),
        focus: None,
    })));
    cx.refresh_windows();
}

/// Whether its dialog is up.
pub fn asking(cx: &App) -> bool {
    cx.try_global::<Asking>().is_some_and(|a| a.0.is_some())
}

/// Takes the dialog away, giving the focus back to what had it.
fn close(window: &mut Window, cx: &mut App) {
    let back = cx
        .try_global::<Asking>()
        .and_then(|a| a.0.as_ref())
        .and_then(|s| s.focus.as_ref())
        .and_then(|f| f.1.clone());
    cx.set_global(Asking(None));
    if let Some(f) = back {
        window.focus(&f, cx);
    }
    window.refresh();
}

/// Goes on with what's lit.
pub fn answer(window: &mut Window, cx: &mut App) {
    let Some(s) = cx.try_global::<Asking>().and_then(|a| a.0.as_ref()) else {
        return;
    };
    let (lit, done) = (s.lit(), s.done.clone());
    close(window, cx);
    done(lit, window, cx);
}

/// The dialog over a dimmed window, while it asks.
pub fn layer(window: &mut Window, cx: &mut App) -> Option<impl IntoElement + use<>> {
    let s = cx.try_global::<Asking>()?.0.as_ref()?;
    let focus = match s.focus.as_ref() {
        Some(f) => f.0.clone(),
        None => {
            let f = cx.focus_handle();
            let before = window.focused(cx);
            window.focus(&f, cx);
            if let Some(s) = cx.global_mut::<Asking>().0.as_mut() {
                s.focus = Some((f.clone(), before));
            }
            f
        }
    };
    let s = cx.try_global::<Asking>()?.0.as_ref()?;
    let own = focus.clone();
    let t = theme(cx);
    let lit = s.lit();
    let shown = s.rows.iter().enumerate().filter(|(_, r)| (r.shown)(&lit));
    let rows: Vec<_> = shown
        .map(|(i, r)| {
            let choices = r.choices.iter().enumerate().map(|(k, c)| {
                let set = move |_: &gpui::ClickEvent, window: &mut Window, cx: &mut App| {
                    if let Some(s) = cx.default_global::<Asking>().0.as_mut() {
                        s.rows[i].on = k;
                    }
                    window.refresh();
                };
                let id = SharedString::from(format!("option-{i}-{k}"));
                word_choice(id, r.label, c.clone(), k == r.on, t, set)
            });
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .w(px(96.))
                        .flex_none()
                        .text_sm()
                        .text_color(t.muted)
                        .child(r.label),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_row()
                        .flex_wrap()
                        .gap_1()
                        .children(choices),
                )
        })
        .collect();
    let left = gpui::MouseButton::Left;
    Some(
        div()
            .id("options-layer")
            .key_context("OverOptions")
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .p_4()
            .bg(t.veil)
            .on_mouse_down(left, |_, window, cx| close(window, cx))
            .child(
                dialog_box(t, 520.)
                    .id("options")
                    .role(gpui::Role::Dialog)
                    .aria_label(s.title.clone())
                    .track_focus(&focus)
                    .on_mouse_down(left, |_, _, cx| cx.stop_propagation())
                    .on_key_down(move |e: &KeyDownEvent, window, cx| {
                        match e.keystroke.key.as_str() {
                            "escape" => close(window, cx),
                            // A button gone to is pressed by its own click.
                            "enter" if own.is_focused(window) => answer(window, cx),
                            _ => return,
                        }
                        cx.stop_propagation();
                    })
                    .child(dialog_title(s.title.clone()))
                    .child(div().text_sm().text_color(t.muted).child(s.about.clone()))
                    .children(rows)
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .justify_end()
                            .gap_2()
                            .pt_1()
                            .child(word_button(
                                "options-no",
                                None,
                                "Cancel",
                                false,
                                t,
                                |_, window, cx| close(window, cx),
                            ))
                            .child(word_button(
                                "options-yes",
                                None,
                                s.yes.clone(),
                                true,
                                t,
                                |_, window, cx| answer(window, cx),
                            )),
                    ),
            ),
    )
}
