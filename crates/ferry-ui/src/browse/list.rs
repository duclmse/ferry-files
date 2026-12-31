//! The browse dialog's list: its order, its heading to change that, and its rows.

use super::Browse;
use crate::icons::Icon;
use crate::scrollbar::WheelOnAxis;
use crate::split::{self, From, Part};
use crate::theme::{Theme, theme};
use crate::widgets::Named as _;
use crate::widgets::icon;
use ferry_core::device::Entry;
use gpui::prelude::FluentBuilder;
use gpui::{
    ClickEvent, Context, InteractiveElement, IntoElement, MouseButton, MouseDownEvent,
    ParentElement, StatefulInteractiveElement, Styled, div, px, uniform_list,
};

#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Sort {
    Name,
    Size,
    Date,
}

/// How the list is shown: hidden items or not, and in what order.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) struct View {
    pub hidden: bool,
    pub sort: Sort,
    pub asc: bool,
}

impl View {
    pub const START: View = View {
        hidden: false,
        sort: Sort::Name,
        asc: true,
    };

    /// The order by `s`: the other way when it's that already; newest and biggest first when
    /// it's new.
    fn by(&mut self, s: Sort) {
        if self.sort == s {
            self.asc = !self.asc;
        } else {
            self.sort = s;
            self.asc = s == Sort::Name;
        }
    }
}

/// A folder's items as the dialog lists them: folders first, then in the order asked, hidden
/// ones only when asked for. Files stay when only folders are picked, shown dimmed, so the
/// folder is known by them.
pub(super) fn shown_entries(mut es: Vec<Entry>, v: View) -> Vec<Entry> {
    if !v.hidden {
        es.retain(|e| !e.is_hidden());
    }
    es.sort_by(|a, b| {
        let name = || ferry_core::device::name_order(&a.name, &b.name);
        let by = match v.sort {
            Sort::Name => name(),
            Sort::Size => a.size.cmp(&b.size).then_with(name),
            Sort::Date => a.mtime.cmp(&b.mtime).then_with(name),
        };
        b.dir
            .cmp(&a.dir)
            .then(if v.asc { by } else { by.reverse() })
    });
    es
}

/// The first item whose name starts with `typed`, case aside.
pub(super) fn starting_with(es: &[Entry], typed: &str) -> Option<usize> {
    let typed = typed.to_lowercase();
    es.iter()
        .position(|e| e.name.to_lowercase().starts_with(&typed))
}

const SIZE_W: f32 = 80.;
const DATE_W: f32 = 120.;

/// The Size and Modified columns, whose left edges are dragged.
const SIZE: Part = Part {
    key: "browse-size",
    from: From::ColumnEnd { max: 180. },
    min: 56.,
    rest: 0.,
};
const DATE: Part = Part {
    key: "browse-date",
    from: From::ColumnEnd { max: 240. },
    min: 64.,
    rest: 0.,
};

impl Browse {
    /// The list with its heading, in its box.
    pub(super) fn list_box(&self, t: Theme, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("browse-list")
            .flex_1()
            .min_w_0()
            .rounded(crate::theme::size::r8())
            .border_1()
            .border_color(t.line)
            .bg(t.bg)
            .p_1()
            .flex()
            .flex_col()
            .child(self.heading(t, cx))
            .children(self.edit_row(t))
            .child(div().flex_1().min_h_0().child(self.rows(t, cx)))
            // Right-click on no item: the menu for the folder.
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, ev: &MouseDownEvent, _, cx| {
                    this.picked.clear();
                    this.menu = Some((ev.position, false));
                    cx.notify();
                }),
            )
    }

    fn heading(&self, t: Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let v = super::view();
        let cell = |id: &'static str, label: &'static str, s: Sort| {
            let on = v.sort == s;
            div()
                .id(id)
                .button_named(if on {
                    format!("Sort by {label}, sorted")
                } else {
                    format!("Sort by {label}")
                })
                .flex()
                .flex_row()
                // On the right, the arrow before the name, which stays over the rows' ends.
                .when(s != Sort::Name, |d| d.flex_row_reverse())
                .gap_1()
                .cursor_pointer()
                .text_color(if on { t.text } else { t.subtle })
                .hover(|d| d.text_color(t.text))
                .child(label)
                .items_center()
                .when(on, |d| {
                    d.child(crate::widgets::sized_icon(
                        if v.asc { Icon::Up } else { Icon::Down },
                        10.,
                        t.subtle,
                    ))
                })
                .on_click(cx.listener(move |this, _, _, cx| this.set_view(|v| v.by(s), cx)))
        };
        div()
            .flex_none()
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .px_2()
            .pb_1()
            .mb_0p5()
            .border_b_1()
            .border_color(t.line)
            .text_xs()
            .child(div().flex_1().min_w_0().pl(px(24.)).child(cell(
                "browse-by-name",
                "Name",
                Sort::Name,
            )))
            .child(split::heading(
                SIZE,
                SIZE_W,
                t.line,
                div()
                    .flex()
                    .justify_end()
                    .child(cell("browse-by-size", "Size", Sort::Size)),
                cx,
            ))
            .child(split::heading(
                DATE,
                DATE_W,
                t.line,
                div()
                    .flex()
                    .justify_end()
                    .child(cell("browse-by-date", "Modified", Sort::Date)),
                cx,
            ))
    }

    fn rows(&self, t: Theme, cx: &mut Context<Self>) -> gpui::AnyElement {
        if let Some(e) = &self.error
            && self.entries.is_empty()
        {
            return div()
                .p_3()
                .text_color(t.danger)
                .child(e.clone())
                .into_any_element();
        }
        if self.entries.is_empty() {
            return div()
                .p_3()
                .text_color(t.subtle)
                .child("Empty")
                .into_any_element();
        }
        uniform_list(
            "browse-rows",
            self.entries.len(),
            cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                let t = theme(cx);
                let size_w = split::size(SIZE.key, SIZE_W, cx);
                let date_w = split::size(DATE.key, DATE_W, cx);
                range
                    .filter_map(|i| this.entries.get(i).map(|e| (i, e.clone())))
                    .map(|(i, e)| {
                        let on = this.picked.contains(&i);
                        // What can't be picked here is shown dimmed.
                        let dim = !this.can_pick(&e);
                        let quiet = if dim { t.disabled } else { t.subtle };
                        div()
                            .id(("browse-row", i))
                            .named(
                                gpui::Role::ListBoxOption,
                                format!("{}, {}", e.name, crate::folder::kind(&e)),
                            )
                            .aria_selected(on)
                            .aria_position_in_set(i + 1)
                            .aria_size_of_set(this.entries.len())
                            // A list's rows are as wide as what's in them unless told.
                            .w_full()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .px_2()
                            .h(px(crate::theme::size::CTL_SM))
                            .rounded(crate::theme::size::r6())
                            .when(on, |d| d.bg(t.selected))
                            .when(!on, |d| d.hover(|s| s.bg(t.hover)))
                            .when(dim, |d| d.text_color(t.disabled))
                            .child(icon(
                                if e.dir { Icon::Folder } else { Icon::File },
                                if dim { t.disabled } else { t.muted },
                            ))
                            .child(div().flex_1().min_w_0().truncate().child(e.name.clone()))
                            .child(
                                div()
                                    .flex_none()
                                    .w(px(size_w))
                                    .flex()
                                    .justify_end()
                                    .text_xs()
                                    .text_color(quiet)
                                    .child(if e.dir {
                                        String::new()
                                    } else {
                                        crate::folder::human_size(e.size)
                                    }),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .w(px(date_w))
                                    .text_right()
                                    .truncate()
                                    .text_xs()
                                    .text_color(quiet)
                                    .child(crate::folder::date(e.mtime)),
                            )
                            .when(!dim, |d| {
                                d.on_click(cx.listener(move |this, ev: &ClickEvent, _, cx| {
                                    this.row_click(i, ev, cx)
                                }))
                            })
                            // Right-click: the menu for it (and the others picked with it).
                            .on_mouse_down(
                                MouseButton::Right,
                                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                                    cx.stop_propagation();
                                    if !this.picked.contains(&i) {
                                        this.picked = std::collections::BTreeSet::from([i]);
                                        this.anchor = Some(i);
                                    }
                                    this.menu = Some((ev.position, true));
                                    cx.notify();
                                }),
                            )
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(&self.scroll)
        .wheel_on_axis()
        .size_full()
        .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::browse::tests::e;

    fn names(es: &[Entry]) -> Vec<&str> {
        es.iter().map(|e| e.name.as_str()).collect()
    }

    #[test]
    fn folders_come_first_and_hidden_ones_go_unless_asked_for() {
        let es = vec![e("b.txt", false), e(".git", true), e("A", true)];
        assert_eq!(
            names(&shown_entries(es.clone(), View::START)),
            ["A", "b.txt"]
        );
        let all = View {
            hidden: true,
            ..View::START
        };
        assert_eq!(names(&shown_entries(es, all)), [".git", "A", "b.txt"]);
    }

    #[test]
    fn the_order_is_by_what_was_asked_with_folders_still_first() {
        let mut big = e("big", false);
        big.size = 9;
        big.mtime = 1;
        let mut new = e("new", false);
        new.size = 1;
        new.mtime = 9;
        let es = vec![big, new, e("d", true)];
        let mut v = View::START;
        v.by(Sort::Size);
        assert_eq!(names(&shown_entries(es.clone(), v)), ["d", "big", "new"]);
        v.by(Sort::Size);
        assert_eq!(names(&shown_entries(es.clone(), v)), ["d", "new", "big"]);
        v.by(Sort::Date);
        assert_eq!(names(&shown_entries(es, v)), ["d", "new", "big"]);
    }

    #[test]
    fn letters_typed_go_to_the_first_name_they_start() {
        let es = vec![e("Alpha", true), e("beta", false), e("Bravo", false)];
        assert_eq!(starting_with(&es, "b"), Some(1));
        assert_eq!(starting_with(&es, "BR"), Some(2));
        assert_eq!(starting_with(&es, "z"), None);
    }
}
