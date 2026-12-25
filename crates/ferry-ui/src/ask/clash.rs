//! Files going where files of the same names already are (a copy, a move, folders combined): a
//! dialog over the window lists each pair, the one coming and the one there, with their sizes
//! and dates (the newer and the bigger marked), and asks what to do with each: keep the one
//! there and leave this one where it is, put this one over it (the one there goes to Backups),
//! or keep both, this one under a free name. One choice can be made for all of them. Cancel
//! copies or moves nothing.

use crate::folder::{date, human_size};
use crate::scrollbar::{Scrollbars, WheelOnAxis};
use crate::theme::theme;
use crate::widgets::{dialog_box, dialog_title, word_button, word_toggle};
use ferry_core::transfer::{Choice, Choices, Clash};
use gpui::prelude::FluentBuilder;
use gpui::{
    App, FocusHandle, FontWeight, InteractiveElement, IntoElement, KeyDownEvent, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, Window, div, px,
};
use std::rc::Rc;

/// The most pairs listed one by one; the rest follow the choice for all.
pub const LISTED: usize = 200;

/// What's done with the choices made.
type Done = Rc<dyn Fn(Choices, &mut Window, &mut App)>;

/// The three choices, with their words.
const CHOICES: [(Choice, &str); 3] = [
    (Choice::Skip, "Keep the one there"),
    (Choice::Replace, "Replace"),
    (Choice::KeepBoth, "Keep both"),
];

struct Showing {
    title: SharedString,
    /// "Move" or "Copy": the button that goes on.
    verb: SharedString,
    clashes: Vec<Clash>,
    /// Each pair's choice, in the order listed.
    chosen: Vec<Choice>,
    done: Done,
    /// The dialog's focus, and what had it before, once it's drawn.
    focus: Option<(FocusHandle, Option<FocusHandle>)>,
}

#[derive(Default)]
struct Asking(Option<Showing>);

impl gpui::Global for Asking {}

/// Asks what to do with `clashes` before a copy or move (`verb`, "Move" or "Copy"); `done` gets
/// a choice for each one coming, by its path.
pub fn ask(
    title: impl Into<SharedString>,
    verb: impl Into<SharedString>,
    clashes: Vec<Clash>,
    done: impl Fn(Choices, &mut Window, &mut App) + 'static,
    cx: &mut App,
) {
    let chosen = vec![Choice::Skip; clashes.len()];
    cx.set_global(Asking(Some(Showing {
        title: title.into(),
        verb: verb.into(),
        clashes,
        chosen,
        done: Rc::new(done),
        focus: None,
    })));
    cx.refresh_windows();
}

/// Whether the dialog is up.
pub fn asking(cx: &App) -> bool {
    cx.try_global::<Asking>().is_some_and(|a| a.0.is_some())
}

/// The choice for the pair `i`, or for all of them (None).
pub fn choose(i: Option<usize>, c: Choice, window: &mut Window, cx: &mut App) {
    if let Some(s) = cx.global_mut::<Asking>().0.as_mut() {
        match i {
            Some(i) => {
                if let Some(x) = s.chosen.get_mut(i) {
                    *x = c;
                }
            }
            None => s.chosen.iter_mut().for_each(|x| *x = c.clone()),
        }
    }
    window.refresh();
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

/// Goes on with the choices made.
pub fn answer(window: &mut Window, cx: &mut App) {
    let Some(s) = cx.try_global::<Asking>().and_then(|a| a.0.as_ref()) else {
        return;
    };
    let choices: Choices = s
        .clashes
        .iter()
        .zip(&s.chosen)
        .map(|(c, x)| (c.from.path.clone(), x.clone()))
        .collect();
    let done = s.done.clone();
    close(window, cx);
    done(choices, window, cx);
}

/// A file's size and date, the bigger and the newer of the two in the accent.
fn about(
    e: &ferry_core::device::Entry,
    other: &ferry_core::device::Entry,
    t: crate::theme::Theme,
) -> impl IntoElement {
    let part = |text: String, more: bool| div().when(more, |d| d.text_color(t.accent)).child(text);
    let when = date(e.mtime);
    div()
        .flex()
        .flex_row()
        .gap_2()
        .text_xs()
        .text_color(t.muted)
        .child(part(human_size(e.size), e.size > other.size))
        .when(!when.is_empty(), |d| {
            d.child(part(
                if e.mtime > other.mtime {
                    format!("{when}, newer")
                } else {
                    when
                },
                e.mtime > other.mtime,
            ))
        })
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
    let n = s.clashes.len();
    let all = s
        .chosen
        .first()
        .cloned()
        .filter(|c| s.chosen.iter().all(|x| x == c));
    let rows = s
        .clashes
        .iter()
        .zip(&s.chosen)
        .take(LISTED)
        .enumerate()
        .map(|(i, (c, on))| {
            let same = c.from.size == c.there.size && c.from.mtime == c.there.mtime;
            div()
                .flex()
                .flex_col()
                .gap_1()
                .py_2()
                .border_t_1()
                .border_color(t.line)
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .gap_2()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .font_weight(FontWeight::MEDIUM)
                                .child(c.from.name.clone()),
                        )
                        .when(same, |d| {
                            d.child(
                                div()
                                    .flex_none()
                                    .text_xs()
                                    .text_color(t.muted)
                                    .child("Same size and date"),
                            )
                        }),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .gap_4()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(div().text_xs().text_color(t.subtle).child("Coming"))
                                .child(about(&c.from, &c.there, t)),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(div().text_xs().text_color(t.subtle).child("There now"))
                                .child(about(&c.there, &c.from, t)),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .gap_1()
                        .children(CHOICES.map(|(x, words)| {
                            word_toggle(
                                SharedString::from(format!("clash-{i}-{words}")),
                                words,
                                *on == x,
                                t,
                                move |_, window, cx| choose(Some(i), x.clone(), window, cx),
                            )
                        })),
                )
        });
    let more = n.saturating_sub(LISTED);
    let verb = s.verb.clone();
    Some(
        div()
            .id("clash-layer")
            .key_context("OverClash")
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
                dialog_box(t, 560.)
                    .id("clash")
                    .role(gpui::Role::Dialog)
                    .aria_label(s.title.clone())
                    .track_focus(&focus)
                    .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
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
                    .child(div().text_sm().text_color(t.muted).child(
                        "Choose for each: keep the one there (this one stays where it is), \
                         replace it (it goes to Backups), or keep both (this one gets a new \
                         name).",
                    ))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_1()
                            .child(div().text_sm().mr_1().child("For all:"))
                            .children(CHOICES.map(|(x, words)| {
                                word_toggle(
                                    SharedString::from(format!("clash-all-{words}")),
                                    words,
                                    all.as_ref() == Some(&x),
                                    t,
                                    move |_, window, cx| choose(None, x.clone(), window, cx),
                                )
                            })),
                    )
                    .child(
                        div()
                            .id("clash-list")
                            .max_h(px(360.))
                            .flex()
                            .flex_col()
                            .overflow_y_scroll()
                            .wheel_on_axis()
                            .text_sm()
                            .children(rows)
                            .when(more > 0, |d| {
                                d.child(div().py_2().text_xs().text_color(t.muted).child(format!(
                                    "{more} more not listed: they take the choice for all."
                                )))
                            })
                            .scrollbars(),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .justify_end()
                            .gap_2()
                            .pt_1()
                            .child(word_button(
                                "clash-no",
                                None,
                                "Cancel",
                                false,
                                t,
                                |_, window, cx| close(window, cx),
                            ))
                            .child(word_button(
                                "clash-yes",
                                None,
                                verb,
                                true,
                                t,
                                |_, window, cx| answer(window, cx),
                            )),
                    ),
            ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferry_core::device::Entry;

    struct Host;

    impl gpui::Render for Host {
        fn render(
            &mut self,
            window: &mut Window,
            cx: &mut gpui::Context<Self>,
        ) -> impl IntoElement {
            div().size_full().children(layer(window, cx))
        }
    }

    fn clash(name: &str, sizes: (u64, u64)) -> Clash {
        let e = |dir: &str, size| Entry {
            name: name.into(),
            path: format!("/{dir}/{name}"),
            size,
            mtime: 1_700_000_000,
            ..Default::default()
        };
        Clash {
            from: e("from", sizes.0),
            there: e("to", sizes.1),
        }
    }

    /// Each pair has its own choice and one can be made for all; going on gives them by the path
    /// each comes from, and Cancel gives nothing.
    #[gpui::test]
    fn the_choices_made_are_what_goes_on(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            cx.set_global(crate::theme::Theme::new(
                gpui::WindowAppearance::Light,
                Default::default(),
            ))
        });
        let (_, cx) = cx.add_window_view(|_, _| Host);
        let got = Rc::new(std::cell::RefCell::new(None));
        let seen = got.clone();
        cx.update(|_, cx| {
            ask(
                "2 files with these names already are in B",
                "Move",
                vec![clash("a.txt", (1, 2)), clash("b.txt", (3, 3))],
                move |c, _, _| *seen.borrow_mut() = Some(c),
                cx,
            )
        });
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
            assert!(asking(cx));
            choose(None, Choice::KeepBoth, window, cx);
            choose(Some(0), Choice::Replace, window, cx);
            window.draw(cx).clear(cx);
            answer(window, cx);
            assert!(!asking(cx));
        });
        let c = got.borrow_mut().take().unwrap();
        assert_eq!(c.get("/from/a.txt"), Some(&Choice::Replace));
        assert_eq!(c.get("/from/b.txt"), Some(&Choice::KeepBoth));
        // Untouched, each keeps the one there; Cancel goes on with nothing.
        let seen = got.clone();
        cx.update(|window, cx| {
            ask(
                "",
                "Copy",
                vec![clash("a.txt", (1, 1))],
                move |c, _, _| *seen.borrow_mut() = Some(c),
                cx,
            );
            window.draw(cx).clear(cx);
            close(window, cx);
        });
        assert!(got.borrow().is_none());
    }
}
