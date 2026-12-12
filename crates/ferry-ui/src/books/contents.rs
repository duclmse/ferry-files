//! A book's Contents: the chapters in reading order, each with the entries of the table of contents
//! that point into it, indented by their level. A click picks a row and shows its chapter; a double
//! click reads it. A right-click opens the row's menu: read it, rename it (in its place), move a
//! chapter up or down, move an entry a level in or out, take an entry out of the contents, remove a
//! chapter from the book.

use super::{BookView, Mode};
use crate::icons::Icon;
use crate::scrollbar::Scrollbars;
use crate::text_field::{FieldEvent, TextField};
use crate::theme::theme;
use crate::widgets::{menu_box, menu_item, separator};
use ferry_core::books::case;
use ferry_core::books::epub::{contents_rows, ContentsRow};
use gpui::{div, prelude::*, px, Context, Focusable, Window};

impl BookView {
    /// Reads the contents and the chapters again, after a change.
    pub(super) fn reload_contents(&mut self) {
        let Some(book) = self.book.clone() else {
            return;
        };
        let b = book.borrow();
        self.toc = b.toc().unwrap_or_default();
        self.chapters = b.chapters().unwrap_or_default();
        self.at = self.at.min(self.chapters.len().saturating_sub(1));
    }

    /// Runs a change to the contents, then says what it did, or why it couldn't.
    fn change_contents(
        &mut self,
        done: String,
        f: impl FnOnce(&mut ferry_core::books::epub::Book) -> ferry_core::books::epub::Result<()>,
        cx: &mut Context<Self>,
    ) {
        let Some(book) = self.book.clone() else {
            return;
        };
        let r = f(&mut book.borrow_mut());
        self.note = Some(match r {
            Ok(()) => (format!("{done} Save the book to write it."), false),
            Err(e) => (e.to_string(), true),
        });
        self.reload_contents();
        // The chapter shown may have moved or been renamed.
        let at = self.at;
        let mode = self.mode;
        self.mode = Mode::Read;
        self.show(at, cx);
        self.mode = mode;
        cx.notify();
    }

    /// The row's entry in the contents and its level, if it has one.
    fn row_entry(&self, row: &ContentsRow) -> Option<(usize, usize)> {
        let k = match row {
            ContentsRow::Chapter { entry, .. } => (*entry)?,
            ContentsRow::Entry(k) => *k,
        };
        self.toc.get(k).map(|e| (k, e.depth))
    }

    fn row_label(&self, row: &ContentsRow) -> String {
        match row {
            ContentsRow::Chapter { at, entry } => entry
                .and_then(|k| self.toc.get(k))
                .map(|e| e.label.clone())
                .or_else(|| self.chapters.get(*at).map(|c| c.label.clone()))
                .filter(|l| !l.is_empty())
                .unwrap_or_else(|| {
                    self.chapters
                        .get(*at)
                        .map_or(String::new(), |c| c.path.clone())
                }),
            ContentsRow::Entry(k) => self.toc.get(*k).map_or(String::new(), |e| e.label.clone()),
        }
    }

    fn move_chapter(&mut self, at: usize, later: bool, cx: &mut Context<Self>) {
        if !self.commit_chapter(cx) {
            return;
        }
        let Some(path) = self.chapters.get(at).map(|c| c.path.clone()) else {
            return;
        };
        let to = if later { at + 1 } else { at.saturating_sub(1) };
        if self.at == at {
            self.at = to;
        } else if self.at == to {
            self.at = at;
        }
        self.change_contents(
            format!("Chapter moved {}.", if later { "down" } else { "up" }),
            |b| b.move_chapter(&path, later),
            cx,
        );
        // Keep the moved chapter picked, with its entry as the rows now have it.
        let rows = contents_rows(&self.chapters, &self.toc);
        self.row = rows
            .into_iter()
            .find(|r| matches!(r, ContentsRow::Chapter { at, .. } if *at == to));
    }

    /// Takes chapter `at` out of the book, once asked.
    pub(super) fn remove_chapter(&mut self, at: usize, cx: &mut Context<Self>) {
        if !self.commit_chapter(cx) {
            return;
        }
        let Some(path) = self.chapters.get(at).map(|c| c.path.clone()) else {
            return;
        };
        if self.at > at {
            self.at -= 1;
        }
        self.row = None;
        self.change_contents("Chapter removed.".into(), |b| b.remove_chapter(&path), cx);
    }

    /// Asks, in the ask dialog, before the chapter picked is taken out of the book.
    fn ask_remove_chapter(&mut self, cx: &mut Context<Self>) {
        let Some(at) = self.picked_chapter() else {
            return;
        };
        let Some(c) = self.chapters.get(at) else {
            return;
        };
        let name = if c.label.is_empty() {
            c.path.clone()
        } else {
            c.label.clone()
        };
        let me = cx.entity().downgrade();
        crate::ask::Ask::new(
            format!("Remove “{name}” from the book?"),
            "Its file and its entries in the contents go too. Links to it from other chapters \
             stop working.",
            "Remove",
            move |_, cx| {
                let _ = me.update(cx, |this, cx| this.remove_chapter(at, cx));
            },
        )
        .icon(Icon::Trash)
        .show(cx);
    }

    fn shift_entry(&mut self, k: usize, inward: bool, cx: &mut Context<Self>) {
        if !self.commit_chapter(cx) {
            return;
        }
        self.change_contents(
            format!("Moved a level {}.", if inward { "in" } else { "out" }),
            |b| b.shift_toc(k, inward),
            cx,
        );
    }

    fn remove_entry(&mut self, k: usize, cx: &mut Context<Self>) {
        if !self.commit_chapter(cx) {
            return;
        }
        let label = self.toc.get(k).map_or(String::new(), |e| e.label.clone());
        self.row = None;
        self.change_contents(
            format!("Took “{label}” out of the contents."),
            |b| b.remove_toc(k),
            cx,
        );
    }

    /// Shows a field to rename the picked row, focused.
    fn start_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = self.row.clone() else {
            return;
        };
        let label = self.row_label(&row);
        let f = cx.new(|cx| {
            let mut f = TextField::new(&label, 0..label.len(), cx);
            f.set_hint("New name");
            f
        });
        window.focus(&f.focus_handle(cx));
        let sub = cx.subscribe(&f, |this, _, ev: &FieldEvent, cx| match ev {
            FieldEvent::Submit(s) => {
                let s = s.trim().to_string();
                this.renaming = None;
                this.rename_row(s, cx);
            }
            FieldEvent::Cancel => {
                this.renaming = None;
                cx.notify();
            }
            FieldEvent::Changed(_) => {}
        });
        self.renaming = Some((f, sub));
        cx.notify();
    }

    fn rename_row(&mut self, label: String, cx: &mut Context<Self>) {
        let Some(row) = self.row.clone() else {
            return;
        };
        if label.is_empty() || label == self.row_label(&row) {
            cx.notify();
            return;
        }
        if !self.commit_chapter(cx) {
            return;
        }
        let old = self.row_label(&row);
        let entry = match row {
            ContentsRow::Entry(k) | ContentsRow::Chapter { entry: Some(k), .. } => Some(k),
            ContentsRow::Chapter { entry: None, .. } => None,
        };
        let path = match (entry, &row) {
            (Some(k), _) => self.toc.get(k).map(|e| e.path.clone()),
            (None, ContentsRow::Chapter { at, .. }) => {
                self.chapters.get(*at).map(|c| c.path.clone())
            }
            _ => None,
        };
        let Some(path) = path else {
            return;
        };
        // A heading that read as the old name reads as the new one too.
        let heading = std::rc::Rc::new(std::cell::Cell::new(false));
        let also = heading.clone();
        self.change_contents(
            "Renamed.".into(),
            |b| {
                match entry {
                    Some(k) => b.rename_toc(k, &label)?,
                    None => b.rename_chapter(&path, &label)?,
                }
                also.set(b.rename_heading(&path, &old, &label)?);
                Ok(())
            },
            cx,
        );
        if heading.get() {
            self.note = Some((
                "Renamed, and the chapter's heading too. Save the book to write it.".into(),
                false,
            ));
        }
    }

    /// The chapter the row is or points into.
    fn row_chapter(&self, row: &ContentsRow) -> Option<usize> {
        match row {
            ContentsRow::Chapter { at, .. } => Some(*at),
            ContentsRow::Entry(k) => self
                .toc
                .get(*k)
                .and_then(|e| self.chapters.iter().position(|c| c.path == e.path)),
        }
    }

    /// Reads the row: its chapter.
    fn open_row(&mut self, row: &ContentsRow, cx: &mut Context<Self>) {
        if let Some(at) = self.row_chapter(row) {
            self.set_mode(Mode::Read, cx);
            self.show(at, cx);
        }
    }

    pub(super) fn contents_view(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let t = theme(cx);
        let rows = contents_rows(&self.chapters, &self.toc);
        let picked = self.row.clone();
        let renaming = self.renaming.as_ref().map(|r| r.0.clone());
        let list = div()
            .id("book-contents")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .py_1()
            .children(rows.into_iter().enumerate().map(|(i, row)| {
                let on = picked.as_ref() == Some(&row);
                let depth = match &row {
                    ContentsRow::Chapter { at, entry } => entry
                        .and_then(|k| self.toc.get(k).map(|e| e.depth))
                        .or_else(|| self.chapters.get(*at).map(|c| c.depth))
                        .unwrap_or(1),
                    ContentsRow::Entry(k) => self.toc.get(*k).map_or(1, |e| e.depth),
                };
                let is_chapter = matches!(row, ContentsRow::Chapter { .. });
                let in_contents = self.row_entry(&row).is_some();
                let label = self.row_label(&row);
                // The new name is typed where the old one is.
                let field = renaming.clone().filter(|_| on);
                let menu_row = row.clone();
                div()
                    .id(("toc-row", i))
                    .pl(px(12. + 16. * depth.saturating_sub(1) as f32))
                    .pr_3()
                    .py_1()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .when(on, |d| d.bg(t.selected))
                    .hover(|s| s.bg(t.hover))
                    .child(crate::widgets::icon(
                        if is_chapter {
                            Icon::FileText
                        } else {
                            Icon::List
                        },
                        t.muted,
                    ))
                    .child(match field {
                        Some(f) => div().flex_1().min_w_0().child(f).into_any_element(),
                        None => div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .when(is_chapter, |d| d.font_weight(gpui::FontWeight::MEDIUM))
                            .child(label)
                            .into_any_element(),
                    })
                    .when(
                        is_chapter && !in_contents && !(on && renaming.is_some()),
                        |d| {
                            d.child(
                                div()
                                    .text_xs()
                                    .text_color(t.muted)
                                    .child("not in the contents"),
                            )
                        },
                    )
                    .on_mouse_down(
                        gpui::MouseButton::Right,
                        cx.listener(move |this, ev: &gpui::MouseDownEvent, _, cx| {
                            if this.row.as_ref() != Some(&menu_row) {
                                this.row = Some(menu_row.clone());
                                this.renaming = None;
                            }
                            this.toc_menu = Some(ev.position);
                            this.toc_sub = false;
                            cx.notify();
                        }),
                    )
                    .on_click(cx.listener(move |this, ev: &gpui::ClickEvent, _, cx| {
                        if this.renaming.is_some() && this.row.as_ref() == Some(&row) {
                            return;
                        }
                        if ev.click_count() >= 2 {
                            this.open_row(&row, cx);
                        } else {
                            // Picked, and its chapter shown as it's shown now (read, or its raw
                            // content).
                            this.row = Some(row.clone());
                            this.renaming = None;
                            match this.row_chapter(&row) {
                                Some(at) if at != this.at => this.show(at, cx),
                                _ => cx.notify(),
                            }
                        }
                    }))
            }))
            .scrollbars();
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(list)
            .children(self.toc_menu_view(cx))
            .into_any_element()
    }

    /// A row's menu (a right-click on it): what can be done to it.
    fn toc_menu_view(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let at = self.toc_menu?;
        let row = self.row.clone()?;
        let t = theme(cx);
        let n = self.chapters.len();
        let chapter = match &row {
            ContentsRow::Chapter { at, .. } => Some(*at),
            ContentsRow::Entry(_) => None,
        };
        let entry = self.row_entry(&row);
        let item = |id: &'static str,
                    i: Icon,
                    label: &'static str,
                    enabled: bool,
                    f: fn(&mut BookView, &mut Window, &mut Context<BookView>),
                    cx: &mut Context<Self>| {
            menu_item(
                id,
                i,
                label,
                "",
                enabled,
                t,
                cx.listener(move |this, _, window, cx| {
                    this.toc_menu = None;
                    f(this, window, cx);
                    cx.notify();
                }),
            )
            .on_hover(cx.listener(|this, on: &bool, _, cx| {
                if *on && this.toc_sub {
                    this.toc_sub = false;
                    cx.notify();
                }
            }))
        };
        let menu = menu_box(t)
            .id("toc-menu")
            .occlude()
            .child(item(
                "toc-read",
                Icon::Eye,
                "Read it",
                true,
                |this, _, cx| {
                    if let Some(r) = this.row.clone() {
                        this.open_row(&r, cx)
                    }
                },
                cx,
            ))
            .child(self.rename_menu(&row, cx))
            .child(separator(t))
            .when(chapter.is_some(), |d| {
                d.child(item(
                    "toc-up",
                    Icon::ArrowUp,
                    "Move the chapter up",
                    chapter.is_some_and(|a| a > 0),
                    |this, _, cx| {
                        if let Some(a) = this.picked_chapter() {
                            this.move_chapter(a, false, cx)
                        }
                    },
                    cx,
                ))
                .child(item(
                    "toc-down",
                    Icon::ArrowDown,
                    "Move the chapter down",
                    chapter.is_some_and(|a| a + 1 < n),
                    |this, _, cx| {
                        if let Some(a) = this.picked_chapter() {
                            this.move_chapter(a, true, cx)
                        }
                    },
                    cx,
                ))
            })
            .when(entry.is_some(), |d| {
                d.child(item(
                    "toc-out",
                    Icon::Left,
                    "Move a level out",
                    entry.is_some_and(|(_, d)| d > 1),
                    |this, _, cx| {
                        if let Some((k, _)) = this.row.clone().and_then(|r| this.row_entry(&r)) {
                            this.shift_entry(k, false, cx)
                        }
                    },
                    cx,
                ))
                .child(item(
                    "toc-in",
                    Icon::Right,
                    "Move a level in",
                    entry.is_some_and(|(k, _)| k > 0),
                    |this, _, cx| {
                        if let Some((k, _)) = this.row.clone().and_then(|r| this.row_entry(&r)) {
                            this.shift_entry(k, true, cx)
                        }
                    },
                    cx,
                ))
            })
            .when(chapter.is_none(), |d| {
                d.child(item(
                    "toc-remove",
                    Icon::Close,
                    "Take out of the contents",
                    true,
                    |this, _, cx| {
                        if let Some(ContentsRow::Entry(k)) = this.row.clone() {
                            this.remove_entry(k, cx)
                        }
                    },
                    cx,
                ))
            })
            .when(chapter.is_some(), |d| {
                d.child(separator(t))
                    .child(crate::widgets::danger_menu_item(
                        "toc-delete",
                        Icon::Trash,
                        "Remove from the book…",
                        "",
                        n > 1,
                        t,
                        cx.listener(|this, _, _, cx| {
                            this.toc_menu = None;
                            this.ask_remove_chapter(cx);
                            cx.notify();
                        }),
                    ))
            })
            .on_mouse_down_out(cx.listener(|this, ev: &gpui::MouseDownEvent, _, cx| {
                let in_sub = this.toc_sub
                    && this
                        .toc_sub_at
                        .get()
                        .is_some_and(|b| b.contains(&ev.position));
                if !in_sub {
                    this.toc_menu = None;
                    cx.notify();
                }
            }));
        Some(gpui::deferred(
            gpui::anchored().position(at).snap_to_window().child(menu),
        ))
    }

    /// Rename ▸: beside it, renaming in place, and the name in Title Case or in UPPERCASE.
    fn rename_menu(&self, row: &ContentsRow, cx: &mut Context<Self>) -> gpui::AnyElement {
        /// As wide as the submenu is likely to be, to tell whether it fits on the right.
        const SUB_W: f32 = 240.;
        let t = theme(cx);
        let room = self.toc_sub_room.clone();
        let trigger = menu_item(
            "toc-rename",
            Icon::Rename,
            "Rename",
            "›",
            true,
            t,
            |_, _, _| {},
        )
        .relative()
        .child(
            gpui::canvas(
                move |b, window, _| room.set(Some((b, window.viewport_size().width))),
                |_, _, _, _| {},
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full(),
        )
        .when(self.toc_sub, |d| d.bg(t.hover_strong))
        .on_hover(cx.listener(|this, on: &bool, _, cx| {
            if *on && !this.toc_sub {
                this.toc_sub = true;
                cx.notify();
            }
        }))
        .on_click(cx.listener(|this, _, _, cx| {
            this.toc_sub = true;
            cx.notify();
        }));
        if !self.toc_sub {
            return trigger.into_any_element();
        }
        let name = self.row_label(row);
        let case = |id: &'static str,
                    i: Icon,
                    label: &'static str,
                    to: fn(&str) -> String,
                    cx: &mut Context<Self>| {
            let renamed = to(&name);
            menu_item(
                id,
                i,
                label,
                "",
                renamed != name,
                t,
                cx.listener(move |this, _, _, cx| {
                    this.toc_menu = None;
                    this.toc_sub = false;
                    this.rename_row(renamed.clone(), cx);
                    cx.notify();
                }),
            )
        };
        let sub_at = self.toc_sub_at.clone();
        let sub = menu_box(t)
            .id("toc-rename-sub")
            .occlude()
            .child(menu_item(
                "toc-rename-in-place",
                Icon::Rename,
                "Rename…",
                "",
                true,
                t,
                cx.listener(|this, _, window, cx| {
                    this.toc_menu = None;
                    this.toc_sub = false;
                    this.start_rename(window, cx);
                    cx.notify();
                }),
            ))
            .child(separator(t))
            .child(case(
                "toc-title-case",
                Icon::Text,
                "Title Case",
                case::title,
                cx,
            ))
            .child(case(
                "toc-upper-case",
                Icon::Format,
                "UPPERCASE",
                case::upper,
                cx,
            ))
            // Where it is, so a click in it doesn't count as outside the menu.
            .child(
                gpui::canvas(move |b, _, _| sub_at.set(Some(b)), |_, _, _, _| {})
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full(),
            );
        let left = self
            .toc_sub_room
            .get()
            .is_some_and(|(b, w)| b.right() + px(SUB_W + 8.) > w);
        let beside = div()
            .absolute()
            .top(px(-6.))
            .when(left, |d| d.right_full().pr_1())
            .when(!left, |d| d.left_full().pl_1())
            .child(sub);
        trigger.child(beside).into_any_element()
    }

    /// The chapter picked in Contents, when a chapter's row is picked.
    fn picked_chapter(&self) -> Option<usize> {
        match self.row {
            Some(ContentsRow::Chapter { at, .. }) => Some(at),
            _ => None,
        }
    }
}
