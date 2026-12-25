//! What to add to a ZIP from another archive: a dialog over the window shows the other's files as
//! a tree with check boxes, and says which are there already. What's new is checked at first.
//! Cancel adds nothing.

use crate::folder::human_size;
use crate::icons::Icon;
use crate::scrollbar::Scrollbars;
use crate::theme::{Theme, size, theme};
use crate::widgets::Named as _;
use crate::widgets::{
    check_box, check_box_partly, dialog_box, dialog_title, icon, word_button, word_toggle,
};
use ferry_core::inside::{Pick, Picks, State};
use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, App, FocusHandle, InteractiveElement, IntoElement, KeyDownEvent, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, Window, div, px, uniform_list,
};
use std::collections::HashSet;
use std::rc::Rc;

/// A tree with more rows than this starts with its folders closed.
const OPEN: usize = 200;
const ROW: f32 = 26.;
/// The most rows shown at once; the rest are scrolled to.
const ROWS: usize = 14;

/// What's done with the paths checked, and how many files they are.
type Done = Rc<dyn Fn(Vec<String>, usize, &mut Window, &mut App)>;

struct Showing {
    title: SharedString,
    about: SharedString,
    /// The choice it opened with, for New.
    first: Picks,
    picks: Picks,
    /// Folders closed, by their place in the tree.
    shut: HashSet<usize>,
    done: Done,
    /// The dialog's focus, and what had it before, once it's drawn.
    focus: Option<(FocusHandle, Option<FocusHandle>)>,
}

impl Showing {
    /// The items shown: those in no closed folder.
    fn rows(&self) -> Vec<usize> {
        let mut out = vec![];
        let mut i = 0;
        while let Some(p) = self.picks.items.get(i) {
            out.push(i);
            i = if self.shut.contains(&i) { p.end } else { i + 1 };
        }
        out
    }
}

#[derive(Default)]
struct Asking(Option<Showing>);

impl gpui::Global for Asking {}

/// Asks which of `picks`, what `from` holds, go into `to`; `done` gets the paths checked.
pub fn ask(
    from: &str,
    to: &str,
    picks: Picks,
    done: impl Fn(Vec<String>, usize, &mut Window, &mut App) + 'static,
    cx: &mut App,
) {
    let big = picks.items.len() > OPEN;
    let dirs = picks.items.iter().enumerate().filter(|(_, p)| big && p.dir);
    cx.set_global(Asking(Some(Showing {
        title: format!("Add to {to} from {from}").into(),
        about: format!(
            "Check what to add. A file that replaces one in {to} takes its place there; {from} \
             stays as it is. {to} is backed up first."
        )
        .into(),
        shut: dirs.map(|(i, _)| i).collect(),
        first: picks.clone(),
        picks,
        done: Rc::new(done),
        focus: None,
    })));
    cx.refresh_windows();
}

/// Whether the dialog is up.
pub fn asking(cx: &App) -> bool {
    cx.try_global::<Asking>().is_some_and(|a| a.0.is_some())
}

fn change(window: &mut Window, cx: &mut App, f: impl FnOnce(&mut Showing)) {
    if let Some(s) = cx.default_global::<Asking>().0.as_mut() {
        f(s);
    }
    window.refresh();
}

/// Checks the item `i` with all in it, or unchecks them when they're all checked.
pub fn turn(i: usize, window: &mut Window, cx: &mut App) {
    change(window, cx, |s| {
        let on = s.picks.items.get(i).is_some_and(|p| p.on);
        s.picks.set(i, !on);
    });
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

/// Goes on with what's checked; with nothing checked, the dialog stays.
pub fn answer(window: &mut Window, cx: &mut App) {
    let Some(s) = cx.try_global::<Asking>().and_then(|a| a.0.as_ref()) else {
        return;
    };
    let paths = s.picks.paths();
    if paths.is_empty() {
        return;
    }
    let (n, done) = (s.picks.chosen().0, s.done.clone());
    close(window, cx);
    done(paths, n, window, cx);
}

fn count(n: usize) -> String {
    format!("{n} {}", if n == 1 { "file" } else { "files" })
}

/// What's checked, in words.
fn summary(picks: &Picks) -> String {
    let (n, bytes, over) = picks.chosen();
    if picks.items.is_empty() {
        return "There are no files in it.".into();
    }
    if n == 0 {
        return match picks.paths().len() {
            0 => "Nothing is checked.".into(),
            1 => "1 empty folder".into(),
            n => format!("{n} folders"),
        };
    }
    let mut said = format!("{}, {}", count(n), human_size(bytes));
    if over > 0 {
        said.push_str(&format!("; {over} already there, replaced"));
    }
    said
}

fn note(p: &Pick) -> Option<&'static str> {
    match (p.state, p.dir, p.on) {
        (State::New, ..) => None,
        (State::Same, _, false) => Some("Same file is there"),
        (State::Replaces, _, false) => Some("Another version is there"),
        (State::Same | State::Replaces, _, true) => Some("Replaces the one there"),
        (State::Blocked, true, _) => Some("A file has this name there"),
        (State::Blocked, false, _) => Some("Can't go there: a folder and a file share a name"),
    }
}

fn row(i: usize, s: &Showing, t: Theme) -> AnyElement {
    let p = &s.picks.items[i];
    let blocked = p.state == State::Blocked;
    let shut = s.shut.contains(&i);
    let fold = div()
        .id(("merge-fold", i))
        .flex_none()
        .size(px(16.))
        .flex()
        .items_center()
        .justify_center()
        .when(p.dir && p.end > i + 1, |d| {
            d.fold_named(format!("What's in {}", p.name), !shut)
                .child(icon(if shut { Icon::Right } else { Icon::Down }, t.muted))
                .on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    change(window, cx, |s| {
                        if !s.shut.remove(&i) {
                            s.shut.insert(i);
                        }
                    })
                })
        });
    let state = if s.picks.partly(i) {
        check_box_partly(t).into_any_element()
    } else {
        check_box(p.on, t).into_any_element()
    };
    div()
        .id(("merge-row", i))
        .check_partly_named(p.name.clone(), (!s.picks.partly(i)).then_some(p.on))
        .when_some(note(p), |d, n| d.aria_description(n))
        .debug_selector({
            let path = p.path.clone();
            move || format!("merge-{path}")
        })
        .w_full()
        .h(px(ROW))
        .pl(px(4. + 18. * p.depth as f32))
        .pr_3()
        .flex()
        .flex_row()
        .items_center()
        .gap_1p5()
        .rounded(size::r4())
        .when(blocked, |d| d.text_color(t.subtle))
        .when(!blocked, |d| {
            d.hover(|s| s.bg(t.hover))
                .on_click(move |_, window, cx| turn(i, window, cx))
        })
        .child(fold)
        .child(state)
        .child(icon(if p.dir { Icon::Folder } else { Icon::File }, t.muted))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .child(SharedString::from(p.name.clone())),
        )
        .children(note(p).map(|n| {
            div()
                .flex_none()
                .text_xs()
                .text_color(if p.on { t.accent } else { t.muted })
                .child(n)
        }))
        .when(!p.dir, |d| {
            d.child(
                div()
                    .flex_none()
                    .text_xs()
                    .text_color(t.muted)
                    .child(human_size(p.size)),
            )
        })
        .into_any_element()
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
    let rows = s.rows();
    let n = rows.len();
    let on = s.picks.paths();
    let new = !on.is_empty() && s.picks == s.first;
    let set = |id: &'static str, words: &'static str, lit: bool, f: fn(&mut Showing)| {
        word_toggle(id, words, lit, t, move |_, window, cx| {
            change(window, cx, f)
        })
    };
    let list = uniform_list("merge-rows", n, move |range, _, cx| {
        let t = theme(cx);
        let Some(s) = cx.try_global::<Asking>().and_then(|a| a.0.as_ref()) else {
            return vec![];
        };
        let shown = rows[range].iter();
        shown
            .filter(|i| **i < s.picks.items.len())
            .map(|i| row(*i, s, t))
            .collect()
    })
    .h(px(ROW * n.clamp(1, ROWS) as f32));
    Some(
        div()
            .id("merge-layer")
            .key_context("OverMerge")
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
                dialog_box(t, 600.)
                    .id("merge")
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
                    .child(div().text_sm().text_color(t.muted).child(s.about.clone()))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_1()
                            .child(div().text_sm().mr_1().child("Check:"))
                            .child(set("merge-new", "What's new", new, |s| {
                                s.picks = s.first.clone()
                            }))
                            .child(set("merge-all", "All", false, |s| s.picks.set_all(true)))
                            .child(set("merge-none", "None", on.is_empty(), |s| {
                                s.picks.set_all(false)
                            })),
                    )
                    .child(div().text_sm().child(list.scrollbars()))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .pt_1()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_sm()
                                    .text_color(t.muted)
                                    .child(summary(&s.picks)),
                            )
                            .child(word_button(
                                "merge-no",
                                None,
                                "Cancel",
                                false,
                                t,
                                |_, window, cx| close(window, cx),
                            ))
                            .child(div().when(on.is_empty(), |d| d.opacity(0.5)).child(
                                word_button("merge-yes", None, "Add", true, t, |_, window, cx| {
                                    answer(window, cx)
                                }),
                            )),
                    ),
            ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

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

    fn picks() -> Picks {
        let p = |path: &str, dir, state, end| Pick {
            path: path.into(),
            name: path.rsplit('/').next().unwrap().into(),
            depth: path.matches('/').count(),
            dir,
            size: 10,
            state,
            on: state == State::New,
            end,
        };
        Picks {
            items: vec![
                p("d", true, State::New, 3),
                p("d/a", false, State::New, 2),
                p("d/b", false, State::New, 3),
                p("c", false, State::Replaces, 4),
                p("x", false, State::Blocked, 5),
            ],
        }
    }

    /// Clicked in the tree, a folder takes what's in it along, and Add gives what's checked.
    #[gpui::test]
    fn what_is_checked_is_added(cx: &mut gpui::TestAppContext) {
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
                "from.zip",
                "to.zip",
                picks(),
                move |paths, n, _, _| *seen.borrow_mut() = Some((paths, n)),
                cx,
            )
        });
        let click = |cx: &mut gpui::VisualTestContext, what: &'static str| {
            cx.update(|window, cx| window.draw(cx).clear(cx));
            let at = cx.debug_bounds(what).unwrap_or_else(|| panic!("{what}"));
            cx.simulate_click(at.center(), gpui::Modifiers::none());
        };
        let said = |cx: &mut gpui::VisualTestContext| {
            cx.update(|_, cx| summary(&cx.global::<Asking>().0.as_ref().unwrap().picks))
        };
        assert_eq!(said(cx), "2 files, 20 B");
        click(cx, "merge-d");
        assert_eq!(said(cx), "Nothing is checked.");
        // Nothing to add: it stays.
        click(cx, "word-Add");
        assert!(cx.update(|_, cx| asking(cx)));
        click(cx, "merge-d/b");
        click(cx, "merge-c");
        click(cx, "merge-x");
        assert_eq!(said(cx), "2 files, 20 B; 1 already there, replaced");
        click(cx, "word-Add");
        assert!(!cx.update(|_, cx| asking(cx)));
        let want = ["d/b", "c"].map(String::from).to_vec();
        assert_eq!(got.borrow_mut().take(), Some((want, 2)));

        // A closed folder's files aren't shown; Cancel adds nothing.
        let seen = got.clone();
        cx.update(|window, cx| {
            let done = move |p, n, _: &mut Window, _: &mut App| *seen.borrow_mut() = Some((p, n));
            ask("a", "b", picks(), done, cx);
            change(window, cx, |s| {
                s.shut.insert(0);
                assert_eq!(s.rows(), [0, 3, 4]);
            });
        });
        click(cx, "word-Cancel");
        assert!(!cx.update(|_, cx| asking(cx)) && got.borrow().is_none());
    }
}
