//! Asking for the name of a file about to be made (an archive), in a dialog over the window, as
//! `ask::password` asks for a password. A name that can't be used is said in the dialog, which
//! stays to type another.

use crate::text_field::{FieldEvent, TextField};
use crate::theme::theme;
use crate::widgets::{dialog_box, dialog_title, field_box, word_button};
use gpui::StatefulInteractiveElement as _;
use gpui::{
    App, AppContext, Entity, FocusHandle, InteractiveElement, IntoElement, ParentElement,
    SharedString, Styled, Subscription, Window, div,
};
use std::rc::Rc;

/// The name to use for what was typed, or what's wrong with it.
type Check = Rc<dyn Fn(&str) -> Result<String, String>>;
type Done = Rc<dyn Fn(String, &mut Window, &mut App)>;

struct Showing {
    title: SharedString,
    body: SharedString,
    /// The button that does it.
    yes: SharedString,
    /// The name offered.
    name: String,
    /// What's wrong with the name typed.
    bad: Option<SharedString>,
    check: Check,
    done: Done,
    /// The field, made when the dialog is first drawn (that needs the window), and what had the
    /// focus before.
    field: Option<(Entity<TextField>, Subscription, Option<FocusHandle>)>,
}

#[derive(Default)]
struct Asking(Option<Showing>);

impl gpui::Global for Asking {}

/// Asks for a name, offering `name` with all but its extension selected; `done` gets what `check`
/// made of the one typed.
pub fn ask_for(
    (title, body, yes): (
        impl Into<SharedString>,
        impl Into<SharedString>,
        impl Into<SharedString>,
    ),
    name: String,
    check: impl Fn(&str) -> Result<String, String> + 'static,
    done: impl Fn(String, &mut Window, &mut App) + 'static,
    cx: &mut App,
) {
    cx.set_global(Asking(Some(Showing {
        title: title.into(),
        body: body.into(),
        yes: yes.into(),
        name,
        bad: None,
        check: Rc::new(check),
        done: Rc::new(done),
        field: None,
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
        .and_then(|s| s.field.as_ref())
        .and_then(|f| f.2.clone());
    cx.set_global(Asking(None));
    if let Some(f) = back {
        window.focus(&f, cx);
    }
    window.refresh();
}

fn say(bad: Option<String>, window: &mut Window, cx: &mut App) {
    if let Some(s) = cx.global_mut::<Asking>().0.as_mut() {
        s.bad = bad.map(Into::into);
    }
    window.refresh();
}

fn answer(window: &mut Window, cx: &mut App) {
    let Some(s) = cx.try_global::<Asking>().and_then(|a| a.0.as_ref()) else {
        return;
    };
    let Some(typed) = s.field.as_ref().map(|f| f.0.read(cx).text().to_string()) else {
        return;
    };
    let (check, done) = (s.check.clone(), s.done.clone());
    match check(&typed) {
        Ok(name) => {
            close(window, cx);
            done(name, window, cx);
        }
        Err(why) => say(Some(why), window, cx),
    }
}

/// The dialog over a dimmed window, while a name is asked for.
pub fn layer(window: &mut Window, cx: &mut App) -> Option<impl IntoElement + use<>> {
    let s = cx.try_global::<Asking>()?.0.as_ref()?;
    let (title, body, yes, bad) = (
        s.title.clone(),
        s.body.clone(),
        s.yes.clone(),
        s.bad.clone(),
    );
    let field = match s.field.as_ref() {
        Some(f) => f.0.clone(),
        None => {
            // The field takes the focus once, when first drawn, so what's typed goes there.
            let name = s.name.clone();
            let stem = name.rfind('.').unwrap_or(name.len());
            let f = cx.new(|cx| {
                let mut f = TextField::new(&name, 0..stem, cx);
                f.set_hint("Name");
                f.set_bare();
                f
            });
            let sub = window.subscribe(&f, cx, |_, ev: &FieldEvent, window, cx| match ev {
                FieldEvent::Submit(_) => answer(window, cx),
                FieldEvent::Cancel => close(window, cx),
                FieldEvent::Changed(_) => say(None, window, cx),
            });
            let before = window.focused(cx);
            window.focus(&gpui::Focusable::focus_handle(f.read(cx), cx), cx);
            if let Some(s) = cx.global_mut::<Asking>().0.as_mut() {
                s.field = Some((f.clone(), sub, before));
            }
            f
        }
    };
    let t = theme(cx);
    let wrong = bad.is_some();
    let field_row = field_box(&field, window, cx);
    Some(
        div()
            .id("name-layer")
            .key_context("OverName")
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
                    .id("name")
                    .role(gpui::Role::Dialog)
                    .aria_label(title.clone())
                    .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(dialog_title(title))
                    .child(
                        div()
                            .text_sm()
                            .text_color(if wrong { t.danger } else { t.muted })
                            .child(bad.unwrap_or(body)),
                    )
                    .child(field_row)
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .justify_end()
                            .gap_2()
                            .pt_1()
                            .child(word_button(
                                "name-no",
                                None,
                                "Cancel",
                                false,
                                t,
                                |_, window, cx| close(window, cx),
                            ))
                            .child(word_button(
                                "name-yes",
                                None,
                                yes,
                                true,
                                t,
                                |_, window, cx| answer(window, cx),
                            )),
                    ),
            ),
    )
}
