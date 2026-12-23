//! Find and replace.

use super::history::Kind;
use super::text::clamp_pos;
use super::*;
use crate::widgets::{Tip, sized_icon};

/// How wide the find and replace boxes are.
const BOX_W: f32 = 248.;
/// The narrowest they get, in a narrow editor.
const BOX_MIN: f32 = 64.;
/// The match count's room, so the buttons after it don't move as it changes.
const COUNT_W: f32 = 72.;

impl Editor {
    /// ⌘F: the find widget; Enter goes to the next match.
    pub(super) fn open_find(&mut self, _: &Find, window: &mut Window, cx: &mut Context<Self>) {
        self.start_find(false, window, cx);
    }

    /// A Find button outside the editor: opens the find widget, or closes it (as Esc does).
    pub fn toggle_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.find.is_some() {
            self.close(&Close, window, cx);
        } else {
            self.start_find(false, window, cx);
        }
    }

    /// ⌥⌘F (Ctrl+H): the find widget with its replace row.
    pub(super) fn open_replace(
        &mut self,
        _: &FindReplace,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.start_find(true, window, cx);
    }

    /// Shows or hides the replace row (the widget's arrow).
    fn toggle_replace(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.replace_open = !self.replace_open;
        if let Some((f, w, _)) = &self.find {
            let to = if self.replace_open { w } else { f };
            window.focus(&to.focus_handle(cx), cx);
        }
        cx.notify();
    }

    /// Opens the find widget (with the replace row when `replace`), with the words selected in
    /// the find box, and gives the keyboard to the find box, or to the replace box when asked
    /// for with something to find.
    fn start_find(&mut self, replace: bool, window: &mut Window, cx: &mut Context<Self>) {
        if replace {
            self.replace_open = true;
        } else if self.find.is_none() {
            self.replace_open = false;
        }
        let picked = self
            .selected_text()
            .filter(|t| !t.contains('\n'))
            .unwrap_or_default();
        if let Some((f, _, _)) = &self.find {
            // Open already: ⌘F with words selected looks for them instead.
            let f = f.clone();
            if !picked.is_empty() && f.read(cx).text() != picked {
                f.update(cx, |f, cx| f.set_text(&picked, cx));
                self.find_all(cx);
            }
            let to = match &self.find {
                Some((_, w, _)) if replace && !f.read(cx).text().is_empty() => w.clone(),
                _ => f,
            };
            window.focus(&to.focus_handle(cx), cx);
            cx.notify();
            return;
        }
        let find = cx.new(|cx| {
            let mut f = TextField::new(&picked, 0..picked.len(), cx);
            f.set_hint("Find");
            f.set_bare();
            f
        });
        let with = cx.new(|cx| {
            let mut f = TextField::new("", 0..0, cx);
            f.set_hint("Replace");
            f.set_bare();
            f
        });
        let subs = vec![
            cx.subscribe_in(
                &find,
                window,
                |this, _, ev: &FieldEvent, window, cx| match ev {
                    FieldEvent::Changed(_) => this.find_typed(cx),
                    FieldEvent::Submit(_) => this.next_hit(cx),
                    FieldEvent::Cancel => this.close(&Close, window, cx),
                },
            ),
            cx.subscribe_in(
                &with,
                window,
                |this, _, ev: &FieldEvent, window, cx| match ev {
                    FieldEvent::Submit(_) => this.replace_one(cx),
                    FieldEvent::Cancel => this.close(&Close, window, cx),
                    FieldEvent::Changed(_) => {}
                },
            ),
        ];
        let to = if replace && !picked.is_empty() {
            &with
        } else {
            &find
        };
        window.focus(&to.focus_handle(cx), cx);
        let room = self.room_top();
        self.find = Some((find, with, subs));
        self.keep_place(room);
        self.find_all(cx);
    }

    pub(super) fn find_text(&self, cx: &App) -> String {
        self.find
            .as_ref()
            .map(|(f, _, _)| f.read(cx).text().to_string())
            .unwrap_or_default()
    }

    /// Flips one of the find options (case, whole word, regex; preserve case), then finds again.
    pub(super) fn set_find_opt(
        &mut self,
        flip: fn(&mut FindOpts, &mut bool),
        cx: &mut Context<Self>,
    ) {
        flip(&mut self.find_opts, &mut self.keep_case);
        self.find_all(cx);
    }

    /// The byte of `text()` where `p` is.
    fn byte_of(&self, (l, b): Pos) -> usize {
        self.lines[..l].iter().map(|s| s.len() + 1).sum::<usize>() + b
    }

    /// The places of the matches `found` (byte ranges) in `text`.
    pub(super) fn places(text: &str, found: Vec<(usize, usize)>) -> Vec<(Pos, Pos)> {
        let mut starts = vec![0];
        starts.extend(text.match_indices('\n').map(|(i, _)| i + 1));
        let pos_of = |b: usize| {
            let l = starts.partition_point(|&s| s <= b).saturating_sub(1);
            (l, b - starts[l])
        };
        found
            .into_iter()
            .map(|(a, b)| (pos_of(a), pos_of(b)))
            .collect()
    }

    /// Finds every match of what's typed in the find box, with the options set, in the
    /// background: the matches come when the search is done, if the text and the words are still
    /// the ones searched.
    pub(super) fn find_all(&mut self, cx: &mut Context<Self>) {
        let q = self.find_text(cx);
        self.find_gen += 1;
        self.hits.clear();
        self.find_err = None;
        if q.is_empty() {
            self.find_stale = false;
            self.searching = false;
            self.want_hit = None;
            cx.notify();
            return;
        }
        self.find_stale = true;
        self.searching = true;
        let (find_gen, text, opts) = (self.find_gen, self.text(), self.find_opts);
        cx.spawn(async move |this, cx| {
            let done = cx
                .background_executor()
                .spawn(async move {
                    ferry_core::find::find(&text, &q, opts, FIND_MAX)
                        .map(|found| Self::places(&text, found))
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.find_gen != find_gen {
                    return;
                }
                this.find_stale = false;
                this.searching = false;
                match done {
                    Ok(h) => this.hits = h,
                    Err(e) => this.find_err = Some(e),
                }
                match this.want_hit.take() {
                    Some(true) => this.next_hit(cx),
                    Some(false) => this.prev_hit(cx),
                    None => {}
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Typed in the find box: as in VS Code, the match at or after the selection's start is
    /// selected once found, so it's the same one while a word is typed.
    fn find_typed(&mut self, cx: &mut Context<Self>) {
        if let Some((a, _)) = self.selection() {
            self.cursor = a;
            self.anchor = None;
        }
        self.find_soon(cx);
        self.want_hit = Some(true);
    }

    /// After the text changed or something was typed in the find box: the matches are dropped
    /// now (their places are out of date) and found again once typing pauses, so each key doesn't
    /// search the whole text.
    pub(super) fn find_soon(&mut self, cx: &mut Context<Self>) {
        self.hits.clear();
        self.find_stale = true;
        self.searching = false;
        self.find_gen += 1;
        let find_gen = self.find_gen;
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(200))
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.find_gen == find_gen {
                    this.find_all(cx);
                }
            });
        })
        .detach();
    }

    /// As VS Code counts: "3 of 12" when a match is selected, else "? of 12".
    pub(super) fn hit_count(&self) -> String {
        if self.find_stale {
            return "Finding…".into();
        }
        let n = self.hits.len();
        let more = if n >= FIND_MAX { "+" } else { "" };
        let at = self
            .selection()
            .and_then(|s| self.hits.iter().position(|h| *h == s));
        match (n, at) {
            (0, _) => "No results".into(),
            (_, Some(i)) => format!("{} of {n}{more}", i + 1),
            _ => format!("? of {n}{more}"),
        }
    }

    /// The find widget, as in VS Code: it floats over the text's top right corner. An arrow
    /// on its left shows the replace row; the options are buttons in the boxes.
    pub(super) fn find_widget(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let (f, w, _) = self.find.as_ref()?;
        let t = theme(cx);
        let o = self.find_opts;
        let k = crate::pane::keys;
        let opt = |id: &'static str,
                   glyph: &'static str,
                   label: &'static str,
                   on: bool,
                   flip: fn(&mut FindOpts, &mut bool)| {
            let label: gpui::SharedString = label.into();
            div()
                .id(id)
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(20.))
                .rounded(crate::theme::size::r4())
                .text_xs()
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(if on { t.text } else { t.muted })
                .when(on, |d| d.bg(t.selected).border_1().border_color(t.accent))
                .hover(|s| s.bg(t.hover_strong).text_color(t.text))
                .child(glyph)
                .tooltip(move |_, cx| Tip::view(label.clone(), cx))
                .on_click(cx.listener(move |this, _, _, cx| this.set_find_opt(flip, cx)))
        };
        // A box with the field and its option buttons, edged in the accent when typed in.
        let field_box = |field: &Entity<TextField>, opts: Vec<gpui::AnyElement>, red: bool| {
            let edge = if red {
                t.danger
            } else if field.read(cx).focused(window) {
                t.accent
            } else {
                t.line_strong
            };
            // As wide as BOX_W, narrower in a narrow editor.
            div()
                .flex()
                .flex_row()
                .items_center()
                .w(px(BOX_W))
                .min_w(px(BOX_MIN))
                .h(px(crate::theme::size::CTL_SM))
                .pr_0p5()
                .gap_0p5()
                .bg(t.bg)
                .border_1()
                .border_color(edge)
                .rounded(crate::theme::size::r8())
                .child(div().flex_1().min_w_0().child(field.clone()))
                .children(opts)
        };
        let typed = !f.read(cx).text().is_empty();
        let none = typed && !self.find_stale && self.hits.is_empty() && self.find_err.is_none();
        let count = match &self.find_err {
            Some(e) => {
                let e: gpui::SharedString = format!("Not a pattern: {e}").into();
                div()
                    .id("find-count")
                    .w(px(COUNT_W))
                    .min_w(px(36.))
                    .text_xs()
                    .text_color(t.danger)
                    .truncate()
                    .child("Not a pattern")
                    .tooltip(move |_, cx| Tip::view(e.clone(), cx))
            }
            None => div()
                .id("find-count")
                .w(px(COUNT_W))
                .min_w(px(36.))
                .text_xs()
                .text_color(if none { t.danger } else { t.muted })
                .truncate()
                .child(self.hit_count()),
        };
        let find_row = div()
            .flex()
            .flex_row()
            .min_w_0()
            .items_center()
            .gap_0p5()
            .child(field_box(
                f,
                vec![
                    opt(
                        "find-case",
                        "Aa",
                        k("Match case (⌥⌘C)", "Match case (Ctrl+Alt+C)"),
                        o.case,
                        |o, _| o.case = !o.case,
                    )
                    .into_any_element(),
                    opt(
                        "find-word",
                        "ab",
                        k("Match whole word (⌥⌘W)", "Match whole word (Ctrl+Alt+W)"),
                        o.word,
                        |o, _| o.word = !o.word,
                    )
                    .into_any_element(),
                    opt(
                        "find-regex",
                        ".*",
                        k(
                            "Use regular expression (⌥⌘R)",
                            "Use regular expression (Ctrl+Alt+R)",
                        ),
                        o.regex,
                        |o, _| o.regex = !o.regex,
                    )
                    .into_any_element(),
                ],
                none || self.find_err.is_some(),
            ))
            .child(div().w(px(4.)))
            .child(count)
            .child(crate::widgets::prev_next_stacked(
                "find-steps",
                (Icon::Up, Icon::Down),
                ("Previous match (⇧Enter)", "Next match (Enter)"),
                (!self.hits.is_empty(), !self.hits.is_empty()),
                t,
                cx.listener(|this, _, _, cx| this.prev_hit(cx)),
                cx.listener(|this, _, _, cx| this.next_hit(cx)),
            ))
            .child(icon_button(
                "find-close",
                Icon::Close,
                "Close (Escape)",
                true,
                t,
                cx.listener(|this, _, w, cx| this.close(&Close, w, cx)),
            ));
        let replace_row = self.replace_open.then(|| {
            let can = !self.hits.is_empty() || self.find_stale;
            div()
                .key_context(REPLACE_CONTEXT)
                .flex()
                .flex_row()
                .min_w_0()
                .items_center()
                .gap_0p5()
                .child(field_box(
                    w,
                    vec![
                        opt(
                            "find-keep",
                            "AB",
                            k(
                                "Preserve case: Foo becomes Bar, FOO becomes BAR (⌥⌘P)",
                                "Preserve case: Foo becomes Bar, FOO becomes BAR (Ctrl+Alt+P)",
                            ),
                            self.keep_case,
                            |_, k| *k = !*k,
                        )
                        .into_any_element(),
                    ],
                    false,
                ))
                .child(div().w(px(4.)))
                .child(icon_button(
                    "replace-one",
                    Icon::Replace,
                    "Replace (Enter)",
                    can,
                    t,
                    cx.listener(|this, _, _, cx| this.replace_one(cx)),
                ))
                .child(icon_button(
                    "replace-all",
                    Icon::ReplaceAll,
                    k("Replace all (⌘Enter)", "Replace all (Ctrl+Enter)"),
                    can,
                    t,
                    cx.listener(|this, _, _, cx| this.replace_all(cx)),
                ))
        });
        let open = self.replace_open;
        let toggle = div()
            .id("find-toggle-replace")
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .w(px(18.))
            .rounded(crate::theme::size::r4())
            .child(sized_icon(
                if open { Icon::Down } else { Icon::Right },
                12.,
                t.muted,
            ))
            .hover(|s| s.bg(t.hover_strong))
            .tooltip(move |_, cx| {
                Tip::view(
                    k("Toggle replace (⌥⌘F)", "Toggle replace (Ctrl+H)").into(),
                    cx,
                )
            })
            .on_click(cx.listener(|this, _, w, cx| this.toggle_replace(w, cx)));
        // Tab goes between the two boxes.
        let fields = if open {
            vec![f.clone(), w.clone()]
        } else {
            vec![f.clone()]
        };
        let widget = div()
            .id("find-widget")
            .debug_selector(|| "find-widget".into())
            .key_context(FIND_CONTEXT)
            .min_w_0()
            .flex()
            .flex_row()
            .gap_1()
            .p_1()
            .bg(t.overlay)
            .border_1()
            .border_t_0()
            .border_color(t.line)
            .rounded_b(crate::theme::size::r8())
            .shadow(t.floating())
            .occlude()
            .child(toggle)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .gap_1()
                    .child(find_row)
                    .children(replace_row),
            );
        // Kept to the right, inside the text's width: the boxes shrink when it's narrow. Only
        // the widget takes clicks; the room left of it is the text's.
        Some(
            div()
                .absolute()
                .top_0()
                .left(px(8.))
                .right(px(18.))
                .flex()
                .flex_row()
                .justify_end()
                .child(crate::text_field::tab_between(widget, fields))
                .into_any_element(),
        )
    }

    fn go_to_hit(&mut self, h: Option<(Pos, Pos)>, cx: &mut Context<Self>) {
        if let Some((a, b)) = h {
            // The places are checked against the text now, whatever they were found in.
            self.anchor = Some(clamp_pos(&self.lines, a));
            self.cursor = clamp_pos(&self.lines, b);
            self.marked = None;
            self.goal = None;
            self.reveal_center();
            cx.notify();
        }
    }

    /// When the matches aren't current, searches now (or waits for the search going) and goes
    /// to a match when it's done; true then.
    fn wait_for_hits(&mut self, forward: bool, cx: &mut Context<Self>) -> bool {
        if !self.find_stale {
            return false;
        }
        self.want_hit = Some(forward);
        if !self.searching {
            self.find_all(cx);
        }
        true
    }

    /// Marks matches found outside the editor (byte ranges in its text, as Find in a book finds
    /// them), going to the `go`th (`usize::MAX`: the last). Its own find widget's matches come first: while that's open,
    /// these aren't shown. An edit drops them, as their places are out of date.
    pub fn mark_places(
        &mut self,
        found: Vec<(usize, usize)>,
        go: Option<usize>,
        cx: &mut Context<Self>,
    ) {
        if self.find.is_some() {
            return;
        }
        self.hits = Self::places(&self.text(), found);
        let last = self.hits.len().saturating_sub(1);
        let h = go.and_then(|k| {
            self.hits
                .get(if k == usize::MAX { last } else { k })
                .copied()
        });
        self.go_to_hit(h, cx);
        cx.notify();
    }

    /// Goes to the next (or previous) match marked, after (before) the selection; false when
    /// there's none that way, without going round.
    pub fn step_places(&mut self, forward: bool, cx: &mut Context<Self>) -> bool {
        let next = if forward {
            let after = self.cursor;
            self.hits.iter().find(|(a, _)| *a >= after).copied()
        } else {
            let before = self.selection().map_or(self.cursor, |(a, _)| a);
            self.hits.iter().rev().find(|(a, _)| *a < before).copied()
        };
        self.go_to_hit(next, cx);
        next.is_some()
    }

    pub(super) fn next_hit(&mut self, cx: &mut Context<Self>) {
        if self.wait_for_hits(true, cx) {
            return;
        }
        let after = self.cursor;
        let next = self
            .hits
            .iter()
            .find(|(a, _)| *a >= after)
            .or_else(|| self.hits.first())
            .copied();
        self.go_to_hit(next, cx);
    }

    pub(super) fn prev_hit(&mut self, cx: &mut Context<Self>) {
        if self.wait_for_hits(false, cx) {
            return;
        }
        let before = self.selection().map_or(self.cursor, |(a, _)| a);
        let prev = self
            .hits
            .iter()
            .rev()
            .find(|(a, _)| *a < before)
            .or_else(|| self.hits.last())
            .copied();
        self.go_to_hit(prev, cx);
    }

    fn with_text(&self, cx: &App) -> Option<String> {
        self.find
            .as_ref()
            .map(|(_, w, _)| w.read(cx).text().to_string())
    }

    /// Replaces the match selected, then goes to the next; when none is selected, goes to it.
    pub(super) fn replace_one(&mut self, cx: &mut Context<Self>) {
        let Some(with) = self.with_text(cx) else {
            return;
        };
        let q = self.find_text(cx);
        if let Some(s) = self.selection().filter(|s| self.hits.contains(s)) {
            let a = self.byte_of(s.0);
            let put = ferry_core::find::replacement_at(
                &self.text(),
                &q,
                self.find_opts,
                &with,
                self.keep_case,
                a,
            );
            if let Some(put) = put {
                self.type_text(&put, cx);
                // The next match is looked for in the new text, not after a pause; it's gone to
                // when the search is done.
                self.find_all(cx);
            }
        }
        self.next_hit(cx);
    }

    pub(super) fn replace_all(&mut self, cx: &mut Context<Self>) {
        let Some(with) = self.with_text(cx) else {
            return;
        };
        let q = self.find_text(cx);
        // While the matches are being found again (after typing), it replaces what's there now.
        if q.is_empty() || (self.hits.is_empty() && !self.find_stale) {
            return;
        }
        let (text, n) = match ferry_core::find::replace_all(
            &self.text(),
            &q,
            self.find_opts,
            &with,
            self.keep_case,
        ) {
            Ok(r) => r,
            Err(e) => {
                self.find_err = Some(e);
                cx.notify();
                return;
            }
        };
        if n == 0 {
            self.note = Some(("No matches to replace.".into(), false));
            cx.notify();
            return;
        }
        self.before_edit(0, self.lines.len() - 1, Kind::Other);
        self.lines = text.split('\n').map(str::to_string).collect();
        // The cursor stays on its line, or the last one, at a character's start.
        let l = self.cursor.0.min(self.lines.len() - 1);
        let mut b = self.cursor.1.min(self.lines[l].len());
        while !self.lines[l].is_char_boundary(b) {
            b -= 1;
        }
        self.cursor = (l, b);
        self.note = Some((
            format!("Replaced {n} {}.", if n == 1 { "match" } else { "matches" }),
            false,
        ));
        self.after_edit(cx);
    }
}
