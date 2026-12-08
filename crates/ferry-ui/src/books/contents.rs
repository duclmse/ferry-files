//! A book's Contents (the Tauri app's `src/epub/contents.rs`): the chapters in reading order,
//! each with the entries of the table of contents that point into it, indented by their level.
//! A click picks a row and the bar above acts on it: move a chapter up or down, move a row a
//! level in or out, take an entry out of the contents, rename; a double click reads it.

use super::{BookView, Mode};
use crate::icons::Icon;
use crate::scrollbar::Scrollbars;
use crate::text_field::{FieldEvent, TextField};
use crate::theme::theme;
use crate::widgets::icon_button;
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

    /// Takes chapter `at` out of the book, once Remove is clicked.
    pub(super) fn remove_chapter(&mut self, at: usize, cx: &mut Context<Self>) {
        self.removing = None;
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

    /// The question asked before a chapter is removed.
    pub(super) fn remove_view(
        &self,
        t: crate::theme::Theme,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let at = self.removing?;
        let c = self.chapters.get(at)?;
        let name = if c.label.is_empty() {
            c.path.clone()
        } else {
            c.label.clone()
        };
        Some(
            div()
                .flex_none()
                .mx_1()
                .mb_1()
                .px_2()
                .py_2()
                .rounded(crate::theme::size::r8())
                .bg(t.hover)
                .flex()
                .flex_col()
                .gap_2()
                .child(div().child(format!("Remove “{name}” from the book?")))
                .child(
                    div()
                        .text_xs()
                        .text_color(t.muted)
                        .child("Its file and its entries in the contents go too. Links to it from other chapters stop working."),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .justify_end()
                        .gap_2()
                        .child(crate::widgets::word_button(
                            "book-remove-no",
                            None,
                            "Cancel",
                            false,
                            t,
                            cx.listener(|this, _, _, cx| {
                                this.removing = None;
                                cx.notify();
                            }),
                        ))
                        .child(crate::widgets::word_button(
                            "book-remove-yes",
                            Some(Icon::Trash),
                            "Remove",
                            true,
                            t,
                            cx.listener(move |this, _, _, cx| this.remove_chapter(at, cx)),
                        )),
                )
                .into_any_element(),
        )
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
        match row {
            ContentsRow::Entry(k) | ContentsRow::Chapter { entry: Some(k), .. } => {
                self.change_contents("Renamed.".into(), |b| b.rename_toc(k, &label), cx)
            }
            ContentsRow::Chapter { at, entry: None } => {
                let Some(path) = self.chapters.get(at).map(|c| c.path.clone()) else {
                    return;
                };
                self.change_contents("Renamed.".into(), |b| b.rename_chapter(&path, &label), cx)
            }
        }
    }

    /// Reads the row: its chapter.
    fn open_row(&mut self, row: &ContentsRow, cx: &mut Context<Self>) {
        let at = match row {
            ContentsRow::Chapter { at, .. } => Some(*at),
            ContentsRow::Entry(k) => self
                .toc
                .get(*k)
                .and_then(|e| self.chapters.iter().position(|c| c.path == e.path)),
        };
        if let Some(at) = at {
            self.set_mode(Mode::Read, cx);
            self.show(at, cx);
        }
    }

    pub(super) fn contents_view(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let t = theme(cx);
        let rows = contents_rows(&self.chapters, &self.toc);
        let picked = self.row.clone();
        let n = self.chapters.len();
        let (chapter, entry) = match &picked {
            Some(r @ ContentsRow::Chapter { at, .. }) => (Some(*at), self.row_entry(r)),
            Some(r) => (None, self.row_entry(r)),
            None => (None, None),
        };
        let removable = matches!(picked, Some(ContentsRow::Entry(_)));
        let bar = div()
            .flex_none()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap_1()
            .px_3()
            .py_1()
            .border_b_1()
            .border_color(t.line)
            .child(icon_button(
                "toc-up",
                Icon::Up,
                "Move the chapter up",
                chapter.is_some_and(|a| a > 0),
                t,
                cx.listener(move |this, _, _, cx| {
                    if let Some(a) = chapter {
                        this.move_chapter(a, false, cx)
                    }
                }),
            ))
            .child(icon_button(
                "toc-down",
                Icon::Down,
                "Move the chapter down",
                chapter.is_some_and(|a| a + 1 < n),
                t,
                cx.listener(move |this, _, _, cx| {
                    if let Some(a) = chapter {
                        this.move_chapter(a, true, cx)
                    }
                }),
            ))
            .child(icon_button(
                "toc-delete",
                Icon::Trash,
                "Remove the chapter from the book…",
                chapter.is_some() && n > 1,
                t,
                cx.listener(move |this, _, _, cx| {
                    this.removing = chapter;
                    cx.notify();
                }),
            ))
            .child(icon_button(
                "toc-out",
                Icon::Back,
                "Move a level out",
                entry.is_some_and(|(_, d)| d > 1),
                t,
                cx.listener(move |this, _, _, cx| {
                    if let Some((k, _)) = entry {
                        this.shift_entry(k, false, cx)
                    }
                }),
            ))
            .child(icon_button(
                "toc-in",
                Icon::Forward,
                "Move a level in",
                entry.is_some_and(|(k, _)| k > 0),
                t,
                cx.listener(move |this, _, _, cx| {
                    if let Some((k, _)) = entry {
                        this.shift_entry(k, true, cx)
                    }
                }),
            ))
            .child(icon_button(
                "toc-remove",
                Icon::Close,
                "Take out of the contents",
                removable,
                t,
                cx.listener(move |this, _, _, cx| {
                    if let Some((k, _)) = entry {
                        this.remove_entry(k, cx)
                    }
                }),
            ))
            .child(icon_button(
                "toc-rename",
                Icon::Rename,
                "Rename",
                picked.is_some(),
                t,
                cx.listener(|this, _, window, cx| this.start_rename(window, cx)),
            ))
            .child(icon_button(
                "toc-read",
                Icon::Eye,
                "Read it",
                picked.is_some(),
                t,
                cx.listener(|this, _, _, cx| {
                    if let Some(r) = this.row.clone() {
                        this.open_row(&r, cx)
                    }
                }),
            ))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .when_some(self.renaming.as_ref().map(|r| r.0.clone()), |d, f| {
                        d.min_w(px(140.)).flex().flex_col().child(f)
                    }),
            )
            .when(picked.is_none(), |d| {
                d.child(
                    div()
                        .text_xs()
                        .text_color(t.muted)
                        .child("Click a chapter or entry to change it."),
                )
            });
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
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .when(is_chapter, |d| d.font_weight(gpui::FontWeight::MEDIUM))
                            .child(label),
                    )
                    .when(is_chapter && !in_contents, |d| {
                        d.child(
                            div()
                                .text_xs()
                                .text_color(t.muted)
                                .child("not in the contents"),
                        )
                    })
                    .on_click(cx.listener(move |this, ev: &gpui::ClickEvent, _, cx| {
                        if ev.click_count() >= 2 {
                            this.open_row(&row, cx);
                        } else {
                            this.row = Some(row.clone());
                            this.renaming = None;
                            cx.notify();
                        }
                    }))
            }))
            .scrollbars();
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(bar)
            .child(list)
            .into_any_element()
    }
}
