//! Asking for the web address of a file another computer is to download itself, and what to call
//! it, in a dialog over the window, as `ask::name` asks for a name. What can't be right is said in
//! the dialog, which stays.

use crate::text_field::{FieldEvent, TextField, tab_between};
use crate::theme::theme;
use crate::widgets::{dialog_box, dialog_title, field_box, word_button};
use ferry_core::files::web::{self, Ask};
use gpui::StatefulInteractiveElement as _;
use gpui::{
    App, AppContext, Entity, FocusHandle, InteractiveElement, IntoElement, ParentElement,
    SharedString, Styled, Subscription, Window, div,
};
use std::rc::Rc;

type Done = Rc<dyn Fn(Ask, &mut Window, &mut App)>;

struct Fields {
    /// The address, the name and the SHA-256.
    all: [Entity<TextField>; 3],
    _subs: [Subscription; 3],
    /// What had the focus before.
    before: Option<FocusHandle>,
}

struct Showing {
    /// The computer that downloads.
    on: String,
    folder: String,
    /// The address offered: the clipboard's, when it's one.
    url: String,
    bad: Option<SharedString>,
    done: Done,
    /// Made when the dialog is first drawn (that needs the window).
    fields: Option<Fields>,
}

#[derive(Default)]
struct Asking(Option<Showing>);

impl gpui::Global for Asking {}

/// Asks for an address for computer `on` to download into its `folder`.
pub fn ask_for(
    on: String,
    folder: String,
    done: impl Fn(Ask, &mut Window, &mut App) + 'static,
    cx: &mut App,
) {
    let url = cx
        .read_from_clipboard()
        .and_then(|c| c.text())
        .map(|t| t.trim().to_string())
        .filter(|t| web::is_address(t))
        .unwrap_or_default();
    cx.set_global(Asking(Some(Showing {
        on,
        folder,
        url,
        bad: None,
        done: Rc::new(done),
        fields: None,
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
        .and_then(|s| s.fields.as_ref())
        .and_then(|f| f.before.clone());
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
    let Some(f) = s.fields.as_ref() else {
        return;
    };
    let [url, name, sum] = f.all.each_ref().map(|f| f.read(cx).text().to_string());
    let done = s.done.clone();
    match Ask::typed(&url, &s.folder, &name, &sum) {
        Ok(ask) => {
            close(window, cx);
            done(ask, window, cx);
        }
        Err(why) => say(Some(why), window, cx),
    }
}

/// The fields, the address with the focus: made once, when first drawn.
fn fields(url: &str, window: &mut Window, cx: &mut App) -> [Entity<TextField>; 3] {
    let mut field = |text: &str, hint: &'static str| {
        cx.new(|cx| {
            let mut f = TextField::new(text, 0..text.len(), cx);
            f.set_hint(hint);
            f.set_bare();
            f
        })
    };
    let all = [
        field(url, "https://"),
        field("", "The web server's own"),
        field("", "Not checked"),
    ];
    let subs = all.each_ref().map(|f| {
        window.subscribe(f, cx, |_, ev: &FieldEvent, window, cx| match ev {
            FieldEvent::Submit(_) => answer(window, cx),
            FieldEvent::Cancel => close(window, cx),
            FieldEvent::Changed(_) => say(None, window, cx),
        })
    });
    let before = window.focused(cx);
    window.focus(&gpui::Focusable::focus_handle(all[0].read(cx), cx), cx);
    if let Some(s) = cx.global_mut::<Asking>().0.as_mut() {
        s.fields = Some(Fields {
            all: all.clone(),
            _subs: subs,
            before,
        });
    }
    all
}

/// The dialog over a dimmed window, while an address is asked for.
pub fn layer(window: &mut Window, cx: &mut App) -> Option<impl IntoElement + use<>> {
    let s = cx.try_global::<Asking>()?.0.as_ref()?;
    let body = format!(
        "{} downloads it into {} itself, and goes on when Ferry is closed.",
        s.on,
        crate::pane::folder_name(&s.on, &s.folder)
    );
    let (bad, url) = (s.bad.clone(), s.url.clone());
    let all = match s.fields.as_ref() {
        Some(f) => f.all.clone(),
        None => fields(&url, window, cx),
    };
    let t = theme(cx);
    let title = "Download from a web address";
    let words = ["Address", "Name", "SHA-256"];
    let rows: Vec<_> = words
        .into_iter()
        .zip(&all)
        .map(|(words, f)| {
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(div().text_sm().text_color(t.muted).child(words))
                .child(field_box(f, window, cx))
                .id(words)
                .role(gpui::Role::Group)
                .aria_label(words)
        })
        .collect();
    let wrong = bad.is_some();
    let form = div().flex().flex_col().gap_2().children(rows);
    Some(
        div()
            .id("web-layer")
            .key_context("OverWeb")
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
                dialog_box(t, 460.)
                    .id("web")
                    .role(gpui::Role::Dialog)
                    .aria_label(title)
                    .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(dialog_title(title))
                    .child(
                        div()
                            .text_sm()
                            .text_color(if wrong { t.danger } else { t.muted })
                            .child(bad.unwrap_or(body.into())),
                    )
                    .child(tab_between(form, all.to_vec()))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .justify_end()
                            .gap_2()
                            .pt_1()
                            .child(word_button(
                                "web-no",
                                None,
                                "Cancel",
                                false,
                                t,
                                |_, window, cx| close(window, cx),
                            ))
                            .child(word_button(
                                "web-yes",
                                None,
                                "Download",
                                true,
                                t,
                                |_, window, cx| answer(window, cx),
                            )),
                    ),
            ),
    )
}
