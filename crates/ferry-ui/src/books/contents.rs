//! A book's Contents: the chapters in reading order, each with the entries of the table of contents
//! that point into it, indented by their level. A click picks a row and shows its chapter; a double
//! click reads it; ⌘-click and ⇧-click pick more. A right-click opens the menu for the rows picked:
//! read it, rename it (in its place, in Title Case or UPPERCASE, or with words found and replaced,
//! all at once), add a bookmark at
//! a chapter, move chapters up or down, move entries a level in or out, take entries out of the
//! contents, remove chapters from the book. A change to several rows is made whole or not at all.
//! A row's chevron folds the rows under it away (⌥-click: under every row); the bar over them
//! expands or collapses every row, adds a new chapter, adds the chapters the contents lack (making the contents when
//! the book has none), and finds and replaces in the names.

use super::{BookView, Mode};
use crate::icons::Icon;
use crate::scrollbar::Scrollbars;
use crate::scrollbar::WheelOnAxis;
use crate::text_field::{FieldEvent, TextField};
use crate::theme::theme;
use crate::widgets::{menu_box, menu_item, separator};
use ferry_core::books::case;
use ferry_core::books::epub::{Book, ContentsRow, Query, contents_rows, match_ranges, replace_in};
use gpui::{Context, Focusable, Window, div, prelude::*, px};

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// Find and replace in the names of the rows picked (Rename ▸ Find and Replace…): the words to
/// find, what goes in their place, and the rows.
pub(super) struct NameSwap {
    rows: Vec<ContentsRow>,
    find: gpui::Entity<TextField>,
    with: gpui::Entity<TextField>,
    /// Match case, whole word, regular expression, as Find has them; and preserve case.
    opts: ferry_core::find::FindOpts,
    keep_case: bool,
    _subs: [gpui::Subscription; 2],
}

/// What a name is being typed for.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Adding {
    /// A bookmark, in a row above this chapter's.
    Bookmark(usize),
    /// A chapter after this one, over the rows.
    Chapter(usize),
    /// A bookmark at this block of the chapter shown, over the rows.
    Place(usize),
}

/// A rename: a row's entry (else its chapter's own name), its chapter's path, its name and
/// the new one.
type Rename = (Option<usize>, String, String, String);

impl BookView {
    /// Reads the contents and the chapters again, after a change.
    pub(super) fn reload_contents(&mut self) {
        let Some(book) = self.book.clone() else {
            return;
        };
        let b = book.borrow();
        self.toc = b.toc().unwrap_or_default();
        self.chapters = b.chapters().unwrap_or_default();
        self.toc_page = b.toc_page();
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
        let shown = self.chapters.get(self.at).map(|c| c.path.clone());
        // Its rows may be other rows now.
        self.name_swap = None;
        let r = book.borrow_mut().all_or_none(f);
        self.note = Some(match r {
            Ok(()) => (format!("{done} Save the book to write it."), false),
            Err(e) => (e.to_string(), true),
        });
        self.reload_contents();
        // The chapter shown may have moved or been renamed: it stays shown, where it is now.
        if let Some(i) = shown.and_then(|p| self.chapters.iter().position(|c| c.path == p)) {
            self.at = i;
        }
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

    /// Takes chapter `at` out of the book, once asked.
    pub(super) fn remove_chapter(&mut self, at: usize, cx: &mut Context<Self>) {
        if !self.commit_chapter(cx) {
            return;
        }
        let Some(path) = self.chapters.get(at).map(|c| c.path.clone()) else {
            return;
        };
        self.row = None;
        self.picks.clear();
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
        window.focus(&f.focus_handle(cx), cx);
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
        self.name_swap = None;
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
        let Some((entry, path)) = self.rename_target(&row) else {
            return;
        };
        let heading = std::rc::Rc::new(std::cell::Cell::new(false));
        let also = heading.clone();
        self.change_contents(
            "Renamed.".into(),
            |b| {
                also.set(rename_in(b, entry, &path, &old, &label)?);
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

    /// What renaming the row changes: its entry in the contents (else its chapter's own name),
    /// and the chapter's path.
    fn rename_target(&self, row: &ContentsRow) -> Option<(Option<usize>, String)> {
        let entry = match row {
            ContentsRow::Entry(k) | ContentsRow::Chapter { entry: Some(k), .. } => Some(*k),
            ContentsRow::Chapter { entry: None, .. } => None,
        };
        let path = match (entry, row) {
            (Some(k), _) => self.toc.get(k).map(|e| e.path.clone()),
            (None, ContentsRow::Chapter { at, .. }) => {
                self.chapters.get(*at).map(|c| c.path.clone())
            }
            _ => None,
        }?;
        Some((entry, path))
    }

    /// The rows picked: every one ⌘ or ⇧ picked, else the one clicked.
    fn picked_rows(&self) -> Vec<ContentsRow> {
        if self.picks.is_empty() {
            self.row.clone().into_iter().collect()
        } else {
            self.picks.clone()
        }
    }

    /// A click on `row` (of `rows`, as listed): ⌘ adds it to the rows picked or takes it out,
    /// ⇧ picks every row from the last clicked to it, else it's picked alone.
    fn pick(
        &mut self,
        row: &ContentsRow,
        rows: &[ContentsRow],
        m: gpui::Modifiers,
        cx: &gpui::App,
    ) {
        let at = |r: &ContentsRow| rows.iter().position(|x| x == r);
        if m.shift {
            if let (Some(a), Some(b)) = (self.row.as_ref().and_then(at), at(row)) {
                self.picks = rows[a.min(b)..=a.max(b)].to_vec();
                return;
            }
        } else if m.secondary(cx) {
            let mut all = self.picked_rows();
            match all.iter().position(|r| r == row) {
                Some(i) => {
                    all.remove(i);
                }
                None => all.push(row.clone()),
            }
            all.sort_by_key(|r| at(r));
            self.row = all.last().cloned();
            self.picks = if all.len() > 1 { all } else { vec![] };
            return;
        }
        self.row = Some(row.clone());
        self.picks.clear();
    }

    /// The chapters among the rows picked, in reading order.
    fn picked_chapters(&self) -> Vec<usize> {
        let mut ats: Vec<usize> = self
            .picked_rows()
            .iter()
            .filter_map(|r| match r {
                ContentsRow::Chapter { at, .. } => Some(*at),
                ContentsRow::Entry(_) => None,
            })
            .collect();
        ats.sort_unstable();
        ats.dedup();
        ats
    }

    /// The entries in the contents of the rows picked, leaving out one under another picked (it
    /// moves with that one), in the contents' order.
    fn picked_entries(&self) -> Vec<usize> {
        let mut ks: Vec<usize> = self
            .picked_rows()
            .iter()
            .filter_map(|r| self.row_entry(r).map(|(k, _)| k))
            .collect();
        ks.sort_unstable();
        ks.dedup();
        let under = |k: usize, top: usize| {
            let d = self.toc[top].depth;
            k > top && self.toc[top + 1..=k].iter().all(|e| e.depth > d)
        };
        ks.iter()
            .copied()
            .filter(|&k| !ks.iter().any(|&top| under(k, top)))
            .collect()
    }

    /// Picks the rows of these chapters again (after they moved).
    fn pick_chapters(&mut self, ats: &[usize]) {
        let rows: Vec<ContentsRow> = contents_rows(&self.chapters, &self.toc)
            .into_iter()
            .filter(|r| matches!(r, ContentsRow::Chapter { at, .. } if ats.contains(at)))
            .collect();
        self.row = rows.last().cloned();
        self.picks = if rows.len() > 1 { rows } else { vec![] };
    }

    /// Moves the chapters picked one place up (or down), together.
    fn move_chapters(&mut self, later: bool, cx: &mut Context<Self>) {
        let ats = self.picked_chapters();
        let n = self.chapters.len();
        let can = if later {
            ats.last().is_some_and(|&a| a + 1 < n)
        } else {
            ats.first().is_some_and(|&a| a > 0)
        };
        if !can || !self.commit_chapter(cx) {
            return;
        }
        let mut paths: Vec<String> = ats
            .iter()
            .filter_map(|&a| self.chapters.get(a).map(|c| c.path.clone()))
            .collect();
        // The one nearest where they go moves first, so the others follow into its place.
        if later {
            paths.reverse();
        }
        self.change_contents(
            format!(
                "Moved {} {}.",
                plural(ats.len(), "chapter", "chapters"),
                if later { "down" } else { "up" }
            ),
            |b| {
                for p in &paths {
                    b.move_chapter(p, later)?;
                }
                Ok(())
            },
            cx,
        );
        if self.note.as_ref().is_some_and(|n| n.1) {
            return;
        }
        let to: Vec<usize> = ats
            .iter()
            .map(|&a| if later { a + 1 } else { a - 1 })
            .collect();
        self.pick_chapters(&to);
    }

    /// Moves the entries picked a level in (or out), with what's under each.
    fn shift_entries(&mut self, inward: bool, cx: &mut Context<Self>) {
        let ks = self.picked_entries();
        if ks.is_empty() || !self.commit_chapter(cx) {
            return;
        }
        let many = ks.len() > 1;
        self.change_contents(
            format!(
                "Moved {} a level {}.",
                if many {
                    plural(ks.len(), "entry", "entries")
                } else {
                    "it".into()
                },
                if inward { "in" } else { "out" }
            ),
            |b| {
                for &k in &ks {
                    b.shift_toc(k, inward)?;
                }
                Ok(())
            },
            cx,
        );
    }

    /// Renames every row picked to its name as `to` writes it (Title Case, UPPERCASE).
    fn recase_rows(&mut self, to: fn(&str) -> String, cx: &mut Context<Self>) {
        let rows = self.picked_rows();
        let jobs = self.renames(&rows, to);
        self.rename_all(jobs, cx);
    }

    /// The rows of `rows` whose name `to` changes, and how.
    fn renames(&self, rows: &[ContentsRow], to: impl Fn(&str) -> String) -> Vec<Rename> {
        rows.iter()
            .filter_map(|r| {
                let old = self.row_label(r);
                let new = to(&old);
                let (entry, path) = self.rename_target(r)?;
                (new != old).then_some((entry, path, old, new))
            })
            .collect()
    }

    /// Makes the renames, all or none.
    fn rename_all(&mut self, jobs: Vec<Rename>, cx: &mut Context<Self>) {
        if jobs.is_empty() || !self.commit_chapter(cx) {
            return;
        }
        let n = jobs.len();
        self.change_contents(
            format!("Renamed {}.", plural(n, "row", "rows")),
            |b| {
                for (entry, path, old, new) in &jobs {
                    rename_in(b, *entry, path, old, new)?;
                }
                Ok(())
            },
            cx,
        );
    }

    /// Shows the fields to find and replace words in the names of the rows picked.
    fn start_name_swap(
        &mut self,
        rows: Vec<ContentsRow>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if rows.is_empty() {
            return;
        }
        let field = |hint: &'static str, cx: &mut Context<Self>| {
            cx.new(|cx| {
                let mut f = TextField::new("", 0..0, cx);
                f.set_hint(hint);
                f.set_bare();
                f
            })
        };
        let find = field("Find in the names", cx);
        let with = field("Replace with", cx);
        window.focus(&find.focus_handle(cx), cx);
        // Return in Find goes to the next name found; in Replace with, it replaces them all.
        let on = |replace: bool| {
            move |this: &mut Self, _, ev: &FieldEvent, cx: &mut Context<Self>| match ev {
                FieldEvent::Submit(_) if replace => this.swap_names(cx),
                FieldEvent::Submit(_) => this.step_swap_hit(false, cx),
                FieldEvent::Cancel => {
                    this.name_swap = None;
                    cx.notify();
                }
                FieldEvent::Changed(_) => cx.notify(),
            }
        };
        let subs = [
            cx.subscribe(&find, on(false)),
            cx.subscribe(&with, on(true)),
        ];
        self.renaming = None;
        self.adding = None;
        self.name_swap = Some(NameSwap {
            rows,
            find,
            with,
            opts: self.find_opts,
            keep_case: self.keep_case,
            _subs: subs,
        });
        cx.notify();
    }

    /// The renames find and replace would make and how many rows it's for, or why the words
    /// to find can't be used.
    fn name_swaps(&self, cx: &gpui::App) -> (Result<Vec<Rename>, String>, usize) {
        let Some(s) = &self.name_swap else {
            return (Ok(vec![]), 0);
        };
        let n = s.rows.len();
        let q = Query {
            find: s.find.read(cx).text().to_string(),
            replace: s.with.read(cx).text().to_string(),
            match_case: s.opts.case,
            whole_word: s.opts.word,
            regex: s.opts.regex,
            preserve_case: s.keep_case,
        };
        if q.find.is_empty() {
            return (Ok(vec![]), n);
        }
        let re = match Book::regex(&q) {
            Ok(re) => re,
            Err(e) => return (Err(e), n),
        };
        let jobs = self.renames(&s.rows, |old| replace_in(&q, re.as_ref(), old));
        (Ok(jobs), n)
    }

    /// The rows whose names have what Find and Replace looks for, in order; None while it isn't
    /// open, has nothing typed or the words can't be read (a bad regular expression).
    fn swap_hits(&self, cx: &gpui::App) -> Option<Vec<ContentsRow>> {
        let s = self.name_swap.as_ref()?;
        let q = Query {
            find: s.find.read(cx).text().to_string(),
            match_case: s.opts.case,
            whole_word: s.opts.word,
            regex: s.opts.regex,
            replace: String::new(),
            preserve_case: false,
        };
        if q.find.is_empty() {
            return None;
        }
        let re = Book::regex(&q).ok()?;
        Some(
            s.rows
                .iter()
                .filter(|r| !match_ranges(&q, re.as_ref(), &self.row_label(r)).is_empty())
                .cloned()
                .collect(),
        )
    }

    /// Picks the next row found (the one before when `back`), and shows its chapter.
    fn step_swap_hit(&mut self, back: bool, cx: &mut Context<Self>) {
        let Some(hits) = self.swap_hits(cx).filter(|h| !h.is_empty()) else {
            return;
        };
        let n = hits.len();
        let to = match self
            .row
            .as_ref()
            .and_then(|r| hits.iter().position(|h| h == r))
        {
            Some(i) if back => (i + n - 1) % n,
            Some(i) => (i + 1) % n,
            None if back => n - 1,
            None => 0,
        };
        let row = hits[to].clone();
        self.pick(&row, &hits, gpui::Modifiers::default(), cx);
        match self.row_chapter(&row) {
            Some(at) if at != self.at => self.show(at, cx),
            _ => cx.notify(),
        }
    }

    /// Flips one of find and replace's options.
    fn set_swap_opt(
        &mut self,
        flip: fn(&mut ferry_core::find::FindOpts, &mut bool),
        cx: &mut Context<Self>,
    ) {
        if let Some(s) = &mut self.name_swap {
            flip(&mut s.opts, &mut s.keep_case);
            cx.notify();
        }
    }

    /// Replaces the words in the names, then closes the fields.
    fn swap_names(&mut self, cx: &mut Context<Self>) {
        let (Ok(jobs), _) = self.name_swaps(cx) else {
            return;
        };
        if jobs.is_empty() {
            return;
        }
        self.rename_all(jobs, cx);
    }

    /// The find and replace fields, under the contents, and how many names they change.
    fn name_swap_view(&self, window: &Window, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let s = self.name_swap.as_ref()?;
        let t = theme(cx);
        let (jobs, n) = self.name_swaps(cx);
        let bad = jobs.as_ref().err().cloned();
        let jobs = jobs.unwrap_or_default();
        let said = match &bad {
            Some(e) => e.clone(),
            None if s.find.read(cx).text().is_empty() => {
                format!("In {}", plural(n, "name", "names"))
            }
            None => format!("Changes {} of {n}", jobs.len()),
        };
        let o = s.opts;
        let opt = |id: &'static str,
                   glyph: &'static str,
                   label: &'static str,
                   on: bool,
                   flip: fn(&mut ferry_core::find::FindOpts, &mut bool)| {
            crate::widgets::toggle_button(
                id,
                glyph,
                label,
                on,
                t,
                cx.listener(move |this, _, _, cx| this.set_swap_opt(flip, cx)),
            )
        };
        let fields = vec![s.find.clone(), s.with.clone()];
        let found = self.swap_hits(cx).is_some_and(|h| !h.is_empty());
        // Previous and next, one over the other, as tall as the box beside them.
        let stack = crate::widgets::step_stack(
            "toc-swap-step",
            ("Previous name found (⇧↩)", "Next name found (↩)"),
            found,
            t,
            cx.listener(|this, _, _, cx| this.step_swap_hit(true, cx)),
            cx.listener(|this, _, _, cx| this.step_swap_hit(false, cx)),
        );
        Some(
            crate::text_field::tab_between(div(), fields)
                .key_context(super::reading::NAMES)
                .on_action(cx.listener(|this, _: &super::reading::PrevName, _, cx| {
                    this.step_swap_hit(true, cx)
                }))
                .flex_none()
                .flex()
                .flex_col()
                .gap_1p5()
                .px_2()
                .py_2()
                .border_b_1()
                .border_color(t.line)
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .gap_1()
                        .child(
                            crate::widgets::field_box(&s.find, window, cx)
                                .flex_1()
                                .min_w_0()
                                .when(bad.is_some(), |d| d.border_color(t.danger))
                                .child(opt("toc-swap-case", "Aa", "Match case", o.case, |o, _| {
                                    o.case = !o.case
                                }))
                                .child(opt(
                                    "toc-swap-word",
                                    "ab",
                                    "Match whole word",
                                    o.word,
                                    |o, _| o.word = !o.word,
                                ))
                                .child(opt(
                                    "toc-swap-regex",
                                    ".*",
                                    "Use regular expression",
                                    o.regex,
                                    |o, _| o.regex = !o.regex,
                                )),
                        )
                        .child(stack),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .gap_1()
                        .child(
                            crate::widgets::field_box(&s.with, window, cx)
                                .flex_1()
                                .min_w_0()
                                .child(opt(
                                    "toc-swap-keep",
                                    "AB",
                                    "Preserve case: Foo becomes Bar, FOO becomes BAR",
                                    s.keep_case,
                                    |_, k| *k = !*k,
                                )),
                        )
                        // Where previous and next are on Find's row, so the boxes line up.
                        .child(
                            div()
                                .flex_none()
                                .w(px(crate::theme::size::CTL_SM))
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(crate::widgets::icon_button(
                                    "toc-swap-yes",
                                    Icon::ReplaceAll,
                                    "Replace all (↩)",
                                    !jobs.is_empty(),
                                    t,
                                    cx.listener(|this, _, _, cx| this.swap_names(cx)),
                                )),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_xs()
                                .text_color(if bad.is_some() { t.danger } else { t.muted })
                                .child(said),
                        )
                        .child(crate::widgets::icon_button(
                            "toc-swap-no",
                            Icon::Close,
                            "Close (Esc)",
                            true,
                            t,
                            cx.listener(|this, _, _, cx| {
                                this.name_swap = None;
                                cx.notify();
                            }),
                        )),
                )
                .into_any_element(),
        )
    }

    /// Asks, in the ask dialog, before the rows picked go: chapters from the book, entries from
    /// the contents.
    fn ask_remove_rows(&mut self, cx: &mut Context<Self>) {
        let ats = self.picked_chapters();
        let paths: Vec<String> = ats
            .iter()
            .filter_map(|&a| self.chapters.get(a).map(|c| c.path.clone()))
            .collect();
        // Entries of a chapter that goes go with it.
        let mut ks: Vec<usize> = self
            .picked_rows()
            .iter()
            .filter_map(|r| match r {
                ContentsRow::Entry(k) => Some(*k),
                _ => None,
            })
            .filter(|&k| self.toc.get(k).is_some_and(|e| !paths.contains(&e.path)))
            .collect();
        ks.sort_unstable();
        ks.dedup();
        if paths.is_empty() && ks.is_empty() {
            return;
        }
        if paths.len() >= self.chapters.len() {
            self.note = Some(("A book keeps at least one chapter.".into(), true));
            cx.notify();
            return;
        }
        // Entries alone are only taken out of the contents, as one is, without asking.
        if paths.is_empty() {
            self.remove_rows(vec![], ks, cx);
            return;
        }
        let (question, detail) = match (paths.len(), ks.len()) {
            (c, 0) => (
                format!("Remove {} from the book?", plural(c, "chapter", "chapters")),
                "Their files and their entries in the contents go too. Links to them from \
                 other chapters stop working."
                    .to_string(),
            ),
            (c, k) => (
                format!(
                    "Remove {} from the book, and take {} out of the contents?",
                    plural(c, "chapter", "chapters"),
                    plural(k, "entry", "entries")
                ),
                "The chapters' files go too. Links to them from other chapters stop working."
                    .to_string(),
            ),
        };
        let me = cx.entity().downgrade();
        crate::ask::Ask::new(question, detail, "Remove", move |_, cx| {
            let (paths, ks) = (paths.clone(), ks.clone());
            let _ = me.update(cx, |this, cx| this.remove_rows(paths, ks, cx));
        })
        .icon(Icon::Trash)
        .show(cx);
    }

    /// Removes these chapters from the book and takes the entries `ks` out of the contents.
    fn remove_rows(&mut self, paths: Vec<String>, ks: Vec<usize>, cx: &mut Context<Self>) {
        if !self.commit_chapter(cx) {
            return;
        }
        let done = if paths.is_empty() {
            format!(
                "Took {} out of the contents.",
                plural(ks.len(), "entry", "entries")
            )
        } else {
            "Removed.".to_string()
        };
        self.row = None;
        self.picks.clear();
        self.change_contents(
            done,
            |b| {
                // From the last, so the others keep their place in the list.
                for &k in ks.iter().rev() {
                    b.remove_toc(k)?;
                }
                for p in &paths {
                    b.remove_chapter(p)?;
                }
                Ok(())
            },
            cx,
        );
    }

    /// Shows a field for the name of a new bookmark or chapter, focused.
    fn start_adding(&mut self, what: Adding, window: &mut Window, cx: &mut Context<Self>) {
        let f = cx.new(|cx| {
            let mut f = TextField::new("", 0..0, cx);
            f.set_hint(match what {
                Adding::Bookmark(_) | Adding::Place(_) => {
                    "Bookmark name, as the contents will show it"
                }
                Adding::Chapter(_) => "The new chapter's name",
            });
            f
        });
        window.focus(&f.focus_handle(cx), cx);
        let sub = cx.subscribe(&f, move |this, _, ev: &FieldEvent, cx| match ev {
            FieldEvent::Submit(s) => {
                let label = s.trim().to_string();
                this.adding = None;
                if label.is_empty() {
                    cx.notify();
                    return;
                }
                match what {
                    Adding::Bookmark(at) => this.add_bookmark(at, label, cx),
                    Adding::Chapter(at) => this.add_chapter(at, label, cx),
                    Adding::Place(b) => this.add_bookmark_at(b, label, cx),
                }
            }
            FieldEvent::Cancel => {
                this.adding = None;
                cx.notify();
            }
            FieldEvent::Changed(_) => {}
        });
        self.renaming = None;
        self.name_swap = None;
        self.adding = Some((what, f, sub));
        cx.notify();
    }

    /// Adds an empty chapter called `title` after chapter `at`, and shows it.
    pub(super) fn add_chapter(&mut self, at: usize, title: String, cx: &mut Context<Self>) {
        let Some(after) = self.chapters.get(at).map(|c| c.path.clone()) else {
            return;
        };
        if !self.commit_chapter(cx) {
            return;
        }
        self.change_contents(
            format!("Added the chapter “{title}”."),
            |b| b.add_chapter(&after, &title).map(|_| ()),
            cx,
        );
        if self.note.as_ref().is_some_and(|n| !n.1) {
            self.pick_chapters(&[at + 1]);
            self.show(at + 1, cx);
        }
    }

    /// Set bookmark here, on the page: its name is typed in Contents, starting as the words
    /// selected in block `b`, else the block's first.
    pub(super) fn start_bookmark_at(
        &mut self,
        b: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let words = self
            .text
            .get(b)
            .map(|w| w.1.to_string())
            .unwrap_or_default();
        let name = self
            .typing_at()
            .filter(|(at, r)| *at == b && !r.is_empty())
            .and_then(|(_, r)| words.get(r))
            .unwrap_or(&words);
        let mut short = String::new();
        for w in name.split_whitespace() {
            if !short.is_empty() && short.chars().count() + w.chars().count() > 60 {
                break;
            }
            if !short.is_empty() {
                short.push(' ');
            }
            short.push_str(w);
        }
        self.open_pane(super::Pane::Contents, cx);
        self.start_adding(Adding::Place(b), window, cx);
        if let Some((_, f, _)) = &self.adding {
            f.update(cx, |f, cx| {
                f.set_text(&short, cx);
                f.choose_all(cx);
            });
        }
    }

    pub(super) fn add_bookmark_at(&mut self, b: usize, label: String, cx: &mut Context<Self>) {
        let (Some(path), Some(words)) = (
            self.chapters.get(self.at).map(|c| c.path.clone()),
            self.text.get(b).map(|w| w.1.clone()),
        ) else {
            return;
        };
        let nth = self.nth_same(b);
        if !self.commit_chapter(cx) {
            return;
        }
        self.change_contents(
            format!("Added the bookmark “{label}”."),
            |book| book.add_bookmark_at(&path, &words, nth, &label),
            cx,
        );
        if self.note.as_ref().is_some_and(|n| !n.1) {
            let (toc, rows) = (&self.toc, contents_rows(&self.chapters, &self.toc));
            let new = toc.iter().position(|e| e.path == path && e.label == label);
            self.picks.clear();
            self.row = rows.into_iter().find(|r| match r {
                ContentsRow::Chapter { entry, .. } => entry.is_some() && *entry == new,
                ContentsRow::Entry(k) => Some(*k) == new,
            });
        }
    }

    /// Shows the row's chapter, at the place in it the row's entry opens.
    pub(super) fn go_row(&mut self, row: &ContentsRow, cx: &mut Context<Self>) {
        let Some(at) = self.row_chapter(row) else {
            cx.notify();
            return;
        };
        let place = self.row_entry(row).and_then(|(k, _)| {
            let e = self.toc.get(k)?;
            let b = self.book.as_ref()?.borrow();
            let from = b.id_offset(&e.path, e.fragment.as_deref()?)?;
            let words = ferry_core::books::place::xhtml_words(&b.text(&e.path).ok()?);
            let n = words.iter().position(|(o, _)| *o >= from)?;
            Some(super::place::place_in(&e.path, &words, n))
        });
        // Raw content on the chapter already stays as it is: opened again, it would lose its Undo.
        if at != self.at || (place.is_some() && self.mode == Mode::Read) {
            self.show(at, cx);
        }
        if self.at == at {
            match (self.mode, place) {
                (Mode::Source, Some(p)) => self.source_at(&p, cx),
                (Mode::Read, p) => self.to_place = p,
                _ => {}
            }
        }
        cx.notify();
    }

    fn add_bookmark(&mut self, at: usize, label: String, cx: &mut Context<Self>) {
        let Some(path) = self.chapters.get(at).map(|c| c.path.clone()) else {
            return;
        };
        if !self.commit_chapter(cx) {
            return;
        }
        self.change_contents(
            format!("Added the bookmark “{label}”."),
            |b| b.add_bookmark(&path, &label),
            cx,
        );
        // The chapter's row now has the bookmark's name.
        if self.note.as_ref().is_some_and(|n| !n.1) {
            self.pick_chapters(&[at]);
        }
    }

    /// Adds the chapters the contents don't have to them, and makes the contents, and their page
    /// (toc.xhtml), when the book has none. The page goes among the chapters when it isn't there.
    pub(super) fn add_chapters(&mut self, cx: &mut Context<Self>) {
        if !self.commit_chapter(cx) {
            return;
        }
        let n = self.unlisted();
        let chapters = plural(n, "chapter", "chapters");
        let page = match &self.toc_page {
            Some(f) => ferry_core::device::basename(f).to_string(),
            None => "toc.xhtml".into(),
        };
        let done = match (self.toc.is_empty(), self.toc_page_shown()) {
            (true, _) => format!("Added a table of contents with {chapters}."),
            (false, true) => format!("Added {chapters} to the contents."),
            (false, false) if n == 0 => format!("Added the contents page, {page}."),
            (false, false) => {
                format!("Added {chapters} to the contents, and the contents page, {page}.")
            }
        };
        self.row = None;
        self.picks.clear();
        self.renaming = None;
        self.adding = None;
        self.change_contents(done, |b| b.add_chapters_to_toc().map(|_| ()), cx);
    }

    /// The contents page is one of the chapters listed.
    pub(super) fn toc_page_shown(&self) -> bool {
        self.toc_page
            .as_ref()
            .is_some_and(|f| self.chapters.iter().any(|c| c.path == *f))
    }

    /// How many chapters no entry of the contents opens, but for the contents page itself.
    pub(super) fn unlisted(&self) -> usize {
        self.chapters
            .iter()
            .filter(|c| Some(&c.path) != self.toc_page.as_ref())
            .filter(|c| !self.toc.iter().any(|e| e.path == c.path))
            .count()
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
        if self.row_chapter(row).is_some() {
            self.set_mode(Mode::Read, cx);
            self.go_row(row, cx);
        }
    }

    pub(super) fn contents_view(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let t = theme(cx);
        let rows = self.shown_rows(cx);
        let all: Vec<ContentsRow> = rows.iter().map(|r| r.0.clone()).collect();
        let picked = self.picked_rows();
        let renaming = self.renaming.as_ref().map(|r| r.0.clone());
        let adding = self.adding.as_ref().map(|(at, f, _)| (*at, f.clone()));
        let list = div()
            .id("book-contents")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .wheel_on_axis()
            .py_1()
            .children(
                rows.into_iter()
                    .enumerate()
                    .flat_map(|(i, (row, depth, fold))| {
                        let on = picked.contains(&row);
                        let alone = picked.len() == 1;
                        let all = all.clone();
                        // A row with rows under it can fold them away (⌥-click: every row).
                        // Close to the icon after it: the row's gap, less 4 px.
                        let chevron = div()
                            .flex_none()
                            .w(px(12.))
                            .mr(px(-4.))
                            .flex()
                            .justify_center()
                            .when_some(fold, |d, folded| {
                                let key = self.fold_key(&row);
                                d.cursor_pointer()
                                    .child(crate::widgets::sized_icon(
                                        if folded { Icon::Right } else { Icon::Down },
                                        10.,
                                        t.muted,
                                    ))
                                    .on_mouse_down(
                                        gpui::MouseButton::Left,
                                        cx.listener(
                                            move |this, ev: &gpui::MouseDownEvent, _, cx| {
                                                cx.stop_propagation();
                                                this.fold(&key, !folded, ev.modifiers.alt);
                                                cx.notify();
                                            },
                                        ),
                                    )
                            });
                        let is_chapter = matches!(row, ContentsRow::Chapter { .. });
                        let in_contents = self.row_entry(&row).is_some();
                        let label = self.row_label(&row);
                        // The new name is typed where the old one is.
                        let field = renaming.clone().filter(|_| on && alone);
                        let menu_row = row.clone();
                        // A new bookmark's name is typed in a row of its own, above its chapter's.
                        let bookmark = match (&adding, &row) {
                            (Some((Adding::Bookmark(a), f)), ContentsRow::Chapter { at, .. })
                                if a == at =>
                            {
                                Some(
                                    div()
                                        .pl(px(20. + 16. * depth.saturating_sub(1) as f32))
                                        .pr_3()
                                        .py_1()
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap_2()
                                        .child(crate::widgets::icon(Icon::List, t.muted))
                                        .child(div().flex_1().min_w_0().child(f.clone()))
                                        .into_any_element(),
                                )
                            }
                            _ => None,
                        };
                        let line = div()
                            .id(("toc-row", i))
                            .pl(px(4. + 16. * depth.saturating_sub(1) as f32))
                            .pr_3()
                            .py_1()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .when(on, |d| d.bg(t.selected))
                            .hover(|s| s.bg(t.hover))
                            .child(chevron)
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
                                    // A row of those picked keeps them all picked for the menu.
                                    if !this.picked_rows().contains(&menu_row) {
                                        this.row = Some(menu_row.clone());
                                        this.picks.clear();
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
                                let m = ev.modifiers();
                                if ev.click_count() >= 2 && !m.shift && !m.secondary(cx) {
                                    this.open_row(&row, cx);
                                } else {
                                    // Picked, and its chapter shown as it's shown now (read, or its raw
                                    // content).
                                    this.pick(&row, &all, m, cx);
                                    this.renaming = None;
                                    this.adding = None;
                                    this.go_row(&row, cx);
                                }
                            }))
                            .into_any_element();
                        bookmark.into_iter().chain(std::iter::once(line))
                    }),
            )
            .scrollbars();
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(self.contents_bar(cx))
            .children(self.name_swap_view(window, cx))
            .children(match &self.adding {
                Some((what @ (Adding::Chapter(_) | Adding::Place(_)), f, _)) => {
                    let words = match what {
                        Adding::Chapter(at) => self
                            .chapters
                            .get(*at)
                            .map(|c| format!("Goes after {}. Return adds it.", c.label)),
                        _ => Some("A bookmark at the place clicked. Return adds it.".into()),
                    };
                    Some(
                        div()
                            .flex_none()
                            .px_3()
                            .py_1()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(f.clone())
                            .children(
                                words.map(|w| {
                                    div().text_xs().truncate().text_color(t.muted).child(w)
                                }),
                            ),
                    )
                }
                _ => None,
            })
            .child(list)
            .children(self.toc_menu_view(cx))
            .into_any_element()
    }

    /// A row's menu (a right-click on it): what can be done to it.
    fn toc_menu_view(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let at = self.toc_menu?;
        let rows = self.picked_rows();
        let row = rows.first()?.clone();
        let t = theme(cx);
        let n = self.chapters.len();
        let one = rows.len() == 1;
        let chapters = self.picked_chapters();
        let entries: Vec<(usize, usize)> = rows.iter().filter_map(|r| self.row_entry(r)).collect();
        // Only entries: they're taken out of the contents, not the book.
        let only_entries = rows.iter().all(|r| matches!(r, ContentsRow::Entry(_)));
        let many = |what: &str, all: &str| {
            if chapters.len() > 1 {
                all.to_string()
            } else {
                what.to_string()
            }
        };
        let item = |id: &'static str,
                    i: Icon,
                    label: String,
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
        let bookmark_at = match &row {
            ContentsRow::Chapter { at, .. } if one => Some(*at),
            _ => None,
        };
        let menu = menu_box(t)
            .id("toc-menu")
            .role(gpui::Role::Menu)
            .occlude()
            // Rename ▸ and what names a row, in a group of their own.
            .child(self.rename_menu(&rows, cx))
            .when(bookmark_at.is_some(), |d| {
                d.child(item(
                    "toc-bookmark",
                    Icon::Plus,
                    "Set bookmark here…".into(),
                    true,
                    |this, window, cx| {
                        if let Some(a) = this.picked_chapter() {
                            this.start_adding(Adding::Bookmark(a), window, cx)
                        }
                    },
                    cx,
                ))
            })
            .child(separator(t))
            .when(!chapters.is_empty(), |d| {
                d.child(item(
                    "toc-up",
                    Icon::ArrowUp,
                    many("Move the chapter up", "Move the chapters up"),
                    chapters.first().is_some_and(|&a| a > 0),
                    |this, _, cx| this.move_chapters(false, cx),
                    cx,
                ))
                .child(item(
                    "toc-down",
                    Icon::ArrowDown,
                    many("Move the chapter down", "Move the chapters down"),
                    chapters.last().is_some_and(|&a| a + 1 < n),
                    |this, _, cx| this.move_chapters(true, cx),
                    cx,
                ))
            })
            .when(!entries.is_empty(), |d| {
                d.when(!chapters.is_empty(), |d| d.child(separator(t)))
                    .child(item(
                        "toc-out",
                        Icon::Left,
                        "Move a level out".into(),
                        entries.iter().all(|&(_, d)| d > 1),
                        |this, _, cx| this.shift_entries(false, cx),
                        cx,
                    ))
                    .child(item(
                        "toc-in",
                        Icon::Right,
                        "Move a level in".into(),
                        entries.iter().all(|&(k, _)| k > 0),
                        |this, _, cx| this.shift_entries(true, cx),
                        cx,
                    ))
            })
            .when(only_entries, |d| {
                d.child(separator(t)).child(item(
                    "toc-remove",
                    Icon::Close,
                    "Take out of the contents".into(),
                    true,
                    |this, _, cx| this.ask_remove_rows(cx),
                    cx,
                ))
            })
            .when(!chapters.is_empty(), |d| {
                d.child(separator(t))
                    .child(crate::widgets::danger_menu_item(
                        "toc-delete",
                        Icon::Trash,
                        "Remove from the book…",
                        "",
                        chapters.len() < n,
                        t,
                        cx.listener(move |this, _, _, cx| {
                            this.toc_menu = None;
                            if one {
                                this.ask_remove_chapter(cx);
                            } else {
                                this.ask_remove_rows(cx);
                            }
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

    /// Rename ▸, as Copy is in a pane's menu: a click renames the row in its place, and beside
    /// it, from its chevron, are the names in Title Case and in UPPERCASE, for every row picked.
    fn rename_menu(&self, rows: &[ContentsRow], cx: &mut Context<Self>) -> gpui::AnyElement {
        /// As wide as the submenu is likely to be, to tell whether it fits on the right.
        const SUB_W: f32 = 240.;
        let t = theme(cx);
        let room = self.toc_sub_room.clone();
        let me = cx.entity().downgrade();
        let one = rows.len() == 1;
        let trigger = menu_item(
            "toc-rename",
            Icon::Rename,
            if one { "Rename" } else { "Rename all" },
            "",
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
        .child(crate::widgets::submenu_button(
            "toc-rename-more",
            self.toc_sub,
            t,
            move |_, cx| {
                let _ = me.update(cx, |this, cx| {
                    if !this.toc_sub {
                        this.toc_sub = true;
                        cx.notify();
                    }
                });
            },
        ))
        .on_click(cx.listener(move |this, _, window, cx| {
            // Several rows have no one name to type over: the submenu is all there is.
            if one {
                this.toc_menu = None;
                this.toc_sub = false;
                this.start_rename(window, cx);
            } else {
                this.toc_sub = true;
            }
            cx.notify();
        }));
        if !self.toc_sub {
            return trigger.into_any_element();
        }
        let names: Vec<String> = rows.iter().map(|r| self.row_label(r)).collect();
        let case = |id: &'static str,
                    i: Icon,
                    label: &'static str,
                    to: fn(&str) -> String,
                    cx: &mut Context<Self>| {
            menu_item(
                id,
                i,
                label,
                "",
                names.iter().any(|n| to(n) != *n),
                t,
                cx.listener(move |this, _, _, cx| {
                    this.toc_menu = None;
                    this.toc_sub = false;
                    this.recase_rows(to, cx);
                    cx.notify();
                }),
            )
        };
        let sub_at = self.toc_sub_at.clone();
        let sub = menu_box(t)
            .id("toc-rename-sub")
            .occlude()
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
            .child(separator(t))
            .child(menu_item(
                "toc-swap",
                Icon::ReplaceAll,
                "Find and Replace…",
                "",
                true,
                t,
                cx.listener(|this, _, window, cx| {
                    this.toc_menu = None;
                    this.toc_sub = false;
                    let rows = this.picked_rows();
                    this.start_name_swap(rows, window, cx);
                }),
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

    /// Over the rows: expand and collapse every row, add the chapters the contents lack, and find and replace in the names (of the
    /// rows picked, when there are several; else of every row).
    fn contents_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        use crate::widgets::icon_button;
        let t = theme(cx);
        let rows = self.shown_rows(cx);
        let folds = rows.iter().any(|r| r.2.is_some());
        let some_folded = rows.iter().any(|r| r.2 == Some(true));
        let some_open = rows.iter().any(|r| r.2 == Some(false));
        let several = self.picked_rows().len() > 1;
        let unlisted = self.unlisted();
        let page_shown = self.toc_page_shown();
        div()
            .flex_none()
            .flex()
            .flex_row()
            .items_center()
            .gap_1()
            .px_2()
            .py_1()
            .border_b_1()
            .border_color(t.line)
            .child(icon_button(
                "toc-expand-all",
                Icon::ExpandAll,
                "Expand all",
                folds && some_folded,
                t,
                cx.listener(|this, _, _, cx| {
                    this.folded.clear();
                    cx.notify();
                }),
            ))
            .child(icon_button(
                "toc-collapse-all",
                Icon::CollapseAll,
                "Collapse all",
                folds && some_open,
                t,
                cx.listener(|this, _, _, cx| {
                    this.fold("", true, true);
                    cx.notify();
                }),
            ))
            .child(div().flex_1())
            .child(icon_button(
                "toc-add-chapter",
                Icon::FilePlus,
                "Add a chapter after the one picked…",
                !self.chapters.is_empty(),
                t,
                cx.listener(|this, _, window, cx| {
                    // None picked: after the one shown.
                    let at = this
                        .row
                        .as_ref()
                        .and_then(|r| this.row_chapter(r))
                        .unwrap_or(this.at);
                    this.start_adding(Adding::Chapter(at), window, cx);
                }),
            ))
            .child(icon_button(
                "toc-add-chapters",
                Icon::ContentsPlus,
                if self.toc.is_empty() {
                    "Add a table of contents, made from the chapters"
                } else if !page_shown && unlisted > 0 {
                    "Add the chapters that aren't in the contents, and the contents page"
                } else if !page_shown {
                    "Add the contents page"
                } else if unlisted > 0 {
                    "Add the chapters that aren't in the contents"
                } else {
                    "Every chapter is in the contents"
                },
                !self.chapters.is_empty() && (unlisted > 0 || !page_shown),
                t,
                cx.listener(|this, _, _, cx| this.add_chapters(cx)),
            ))
            .child(icon_button(
                "toc-swap-all",
                Icon::ReplaceAll,
                if several {
                    "Find and replace in the names picked…"
                } else {
                    "Find and replace in the names…"
                },
                !rows.is_empty(),
                t,
                cx.listener(move |this, _, window, cx| {
                    let rows = if several {
                        this.picked_rows()
                    } else {
                        contents_rows(&this.chapters, &this.toc)
                    };
                    this.start_name_swap(rows, window, cx);
                    cx.notify();
                }),
            ))
    }

    /// The rows listed, each with its level and, for one with rows under it, whether they're
    /// folded away; rows under a folded one aren't listed. While Find and Replace has words,
    /// only the rows they're in.
    fn shown_rows(&self, cx: &gpui::App) -> Vec<(ContentsRow, usize, Option<bool>)> {
        let hits = self.swap_hits(cx);
        let rows = contents_rows(&self.chapters, &self.toc);
        let depths: Vec<usize> = rows
            .iter()
            .map(|row| match row {
                ContentsRow::Chapter { at, entry } => entry
                    .and_then(|k| self.toc.get(k).map(|e| e.depth))
                    .or_else(|| self.chapters.get(*at).map(|c| c.depth))
                    .unwrap_or(1),
                ContentsRow::Entry(k) => self.toc.get(*k).map_or(1, |e| e.depth),
            })
            .collect();
        let mut out = vec![];
        let mut under: Option<usize> = None;
        for (i, row) in rows.into_iter().enumerate() {
            let d = depths[i];
            // While Find and Replace has words, only the rows they're in, unfolded.
            if let Some(hits) = &hits {
                if hits.contains(&row) {
                    out.push((row, d, None));
                }
                continue;
            }
            if under.is_some_and(|u| d > u) {
                continue;
            }
            under = None;
            let parent = depths.get(i + 1).is_some_and(|&n| n > d);
            let folded = parent && self.folded.contains(&self.fold_key(&row));
            if folded {
                under = Some(d);
            }
            out.push((row, d, parent.then_some(folded)));
        }
        out
    }

    /// What a row is known by for folding, so it stays folded as rows around it change: its
    /// chapter, or its entry's place and name.
    fn fold_key(&self, row: &ContentsRow) -> String {
        match row {
            ContentsRow::Chapter { at, .. } => self
                .chapters
                .get(*at)
                .map_or(String::new(), |c| c.path.clone()),
            ContentsRow::Entry(k) => self.toc.get(*k).map_or(String::new(), |e| {
                format!(
                    "{}#{}\n{}",
                    e.path,
                    e.fragment.as_deref().unwrap_or(""),
                    e.label
                )
            }),
        }
    }

    /// Folds the rows under the row `key` (`fold`), or shows them; `all`: under every row.
    fn fold(&mut self, key: &str, fold: bool, all: bool) {
        let keys: Vec<String> = if all {
            let rows = contents_rows(&self.chapters, &self.toc);
            rows.iter().map(|r| self.fold_key(r)).collect()
        } else {
            vec![key.to_string()]
        };
        for k in keys {
            if fold {
                self.folded.insert(k);
            } else {
                self.folded.remove(&k);
            }
        }
    }

    /// The chapter picked in Contents, when a chapter's row is picked.
    fn picked_chapter(&self) -> Option<usize> {
        match self.row {
            Some(ContentsRow::Chapter { at, .. }) => Some(at),
            _ => None,
        }
    }
}

/// Renames a row: its entry `entry` in the contents, else the chapter at `path`'s own name; a
/// heading in the chapter that read as the old name reads as the new one too (true when one did).
fn rename_in(
    b: &mut ferry_core::books::epub::Book,
    entry: Option<usize>,
    path: &str,
    old: &str,
    new: &str,
) -> ferry_core::books::epub::Result<bool> {
    match entry {
        Some(k) => b.rename_toc(k, new)?,
        None => b.rename_chapter(path, new)?,
    }
    b.rename_heading(path, old, new)
}
