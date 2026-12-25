//! Asking for the password of an archive (a locked ZIP, RAR or 7z) or a PDF, in a dialog over the window, as
//! `ask` asks its questions. What's typed is kept for this run only
//! (`ferry_core::preview::password`), then what failed is tried again. Two views that fail on the
//! same file at once (the columns and the preview) share one dialog, and both try again.

use crate::icons::Icon;
use crate::text_field::{FieldEvent, TextField};
use crate::theme::theme;
use crate::widgets::{dialog_box, dialog_title, field_box, word_button};
use ferry_core::device::Device;
use ferry_core::preview::password;
use gpui::StatefulInteractiveElement as _;
use gpui::{
    App, AppContext, Entity, FocusHandle, InteractiveElement, IntoElement, ParentElement,
    SharedString, Styled, Subscription, Window, div,
};
use std::rc::Rc;
use std::sync::Arc;

/// What's done once the password is kept: the read that failed, again.
type Retry = Rc<dyn Fn(&mut Window, &mut App)>;

struct Showing {
    dev: Arc<Device>,
    path: String,
    /// The file's name, as the dialog says it.
    name: SharedString,
    /// The password given last time was wrong.
    wrong: bool,
    retries: Vec<Retry>,
    /// The field, made when the dialog is first drawn (that needs the window), and what had the
    /// focus before.
    field: Option<(Entity<TextField>, Subscription, Option<FocusHandle>)>,
}

#[derive(Default)]
struct Asking(Option<Showing>);

impl gpui::Global for Asking {}

fn place(dev: &Device) -> String {
    dev.key()
}

/// Whether `message` (a read's error) wants the file's password; then `ask_for` it.
pub fn wanted(message: &str) -> bool {
    password::asks(message)
}

/// Asks for the password of the archive or PDF at `path` on `dev`, as `message` (the error) says it's
/// wanted or wrong, then runs `retry`. Asked already for this file: `retry` is run too when
/// it's given.
pub fn ask_for(
    dev: Arc<Device>,
    path: &str,
    message: &str,
    retry: impl Fn(&mut Window, &mut App) + 'static,
    cx: &mut App,
) {
    let wrong = password::wrong(message);
    if wrong {
        password::forget(&dev, path);
    }
    let retry: Retry = Rc::new(retry);
    let same = cx
        .try_global::<Asking>()
        .and_then(|a| a.0.as_ref())
        .is_some_and(|s| s.path == path && place(&s.dev) == place(&dev));
    if same {
        if let Some(s) = cx.global_mut::<Asking>().0.as_mut() {
            s.wrong |= wrong;
            s.retries.push(retry);
        }
        cx.refresh_windows();
        return;
    }
    let name = path.rsplit('/').next().unwrap_or(path).to_string();
    cx.set_global(Asking(Some(Showing {
        dev,
        path: path.to_string(),
        name: name.into(),
        wrong,
        retries: vec![retry],
        field: None,
    })));
    cx.refresh_windows();
}

/// The path of the file whose password is asked for now, and whether the last one was wrong.
#[cfg(test)]
pub fn asked(cx: &App) -> Option<(String, bool)> {
    let s = cx.try_global::<Asking>()?.0.as_ref()?;
    Some((s.path.clone(), s.wrong))
}

/// Answers `typed`, as the dialog's button does.
#[cfg(test)]
pub fn say(typed: &str, window: &mut Window, cx: &mut App) {
    keep(typed, window, cx)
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

/// Keeps what's typed as the file's password and tries again. Nothing typed: nothing done.
fn answer(window: &mut Window, cx: &mut App) {
    let Some(s) = cx.try_global::<Asking>().and_then(|a| a.0.as_ref()) else {
        return;
    };
    let Some(typed) = s.field.as_ref().map(|f| f.0.read(cx).text().to_string()) else {
        return;
    };
    if !typed.is_empty() {
        keep(&typed, window, cx);
    }
}

/// Keeps `typed` for the file asked about, and tries again.
fn keep(typed: &str, window: &mut Window, cx: &mut App) {
    let Some(s) = cx.try_global::<Asking>().and_then(|a| a.0.as_ref()) else {
        return;
    };
    password::remember(&s.dev, &s.path, typed);
    let retries = s.retries.clone();
    close(window, cx);
    for r in retries {
        r(window, cx);
    }
}

/// The dialog over a dimmed window, while a password is asked for.
pub fn layer(window: &mut Window, cx: &mut App) -> Option<impl IntoElement + use<>> {
    let s = cx.try_global::<Asking>()?.0.as_ref()?;
    let (name, wrong) = (s.name.clone(), s.wrong);
    let field = match s.field.as_ref() {
        Some(f) => f.0.clone(),
        None => {
            // The field takes the focus once, when first drawn, so what's typed goes there.
            let f = cx.new(|cx| {
                let mut f = TextField::new("", 0..0, cx).masked();
                f.set_hint("Password");
                f.set_bare();
                f
            });
            let sub = window.subscribe(&f, cx, |_, ev: &FieldEvent, window, cx| match ev {
                FieldEvent::Submit(_) => answer(window, cx),
                FieldEvent::Cancel => close(window, cx),
                FieldEvent::Changed(_) => {}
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
    let body: SharedString = if wrong {
        "That password isn't right. Type it again; capitals count.".into()
    } else {
        format!("{name} is locked. Its password is kept until Ferry quits, and never saved.").into()
    };
    let field_row = field_box(&field, window, cx);
    Some(
        div()
            .id("password-layer")
            .key_context("OverPassword")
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
                    .id("password")
                    .role(gpui::Role::Dialog)
                    .aria_label(format!("Password for {name}"))
                    .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(dialog_title(format!("Password for {name}")))
                    .child(
                        div()
                            .text_sm()
                            .text_color(if wrong { t.danger } else { t.muted })
                            .child(body),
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
                                "password-no",
                                None,
                                "Cancel",
                                false,
                                t,
                                |_, window, cx| close(window, cx),
                            ))
                            .child(word_button(
                                "password-yes",
                                Some(Icon::Lock),
                                "Open",
                                true,
                                t,
                                |_, window, cx| answer(window, cx),
                            )),
                    ),
            ),
    )
}
