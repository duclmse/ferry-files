//! Painting: the colours of the text, a line of it, and the status bar under it.

use super::*;

impl Editor {
    /// Follows the pointer onto and off the status bar's `id`, drawn brighter under it.
    fn hovering(
        id: &'static str,
        cx: &mut Context<Self>,
    ) -> impl Fn(&bool, &mut gpui::Window, &mut gpui::App) + 'static {
        let me = cx.entity().downgrade();
        move |on: &bool, _: &mut gpui::Window, cx: &mut gpui::App| {
            let _ = me.update(cx, |this, cx| {
                if this.hot.follow(id.into(), *on) {
                    cx.notify()
                }
            });
        }
    }

    /// Colours the text again, in the background, a moment after the last edit: from the first
    /// line that may have changed, a piece at a time (each shown as it's done), and only until a
    /// line past the edits is parsed as it was before.
    /// The name it's coloured by: its own, or one saying the language picked.
    fn hl_name(&self) -> String {
        highlight::named_as(&self.name, self.lang)
    }

    /// Colours it as the language with extension `lang` (`None`: as its name says).
    pub fn set_language(&mut self, lang: Option<&'static str>, cx: &mut Context<Self>) {
        self.lang = lang;
        self.colours.clear();
        self.states.clear();
        self.tree = None;
        self.stale = Some((0, usize::MAX));
        self.recolour(cx);
        cx.notify();
    }

    /// The status bar's list of languages: as its name says, then each there is.
    fn language_menu(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let at = self.lang_menu?;
        let t = theme(cx);
        let own = format!(
            "As its name says ({})",
            language(&self.name).unwrap_or("Text")
        );
        let mut options: Vec<gpui::SharedString> = vec![own.into()];
        options.extend(
            highlight::LANGUAGES
                .iter()
                .map(|(l, _)| gpui::SharedString::from(*l)),
        );
        let current = self
            .lang
            .and_then(|x| highlight::LANGUAGES.iter().position(|(_, e)| *e == x))
            .map_or(0, |i| i + 1);
        let (me, me2) = (cx.entity().downgrade(), cx.entity().downgrade());
        Some(crate::widgets::dropdown(
            "ed-language-menu",
            at,
            options,
            current,
            t,
            3,
            move |i, _, cx| {
                let lang = i.checked_sub(1).map(|i| highlight::LANGUAGES[i].1);
                let _ = me.update(cx, |this, cx| this.set_language(lang, cx));
            },
            move |_, cx| {
                let _ = me2.update(cx, |this, cx| {
                    this.lang_menu = None;
                    cx.notify();
                });
            },
        ))
    }

    /// The status bar's list of encodings to read the file in.
    fn encoding_menu(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        use ferry_core::encoding::Encoding;
        let at = self.encoding_menu?;
        let options = Encoding::all().map(|e| e.label().into()).collect();
        let current = Encoding::all().position(|e| e == self.encoding);
        let (me, me2) = (cx.entity().downgrade(), cx.entity().downgrade());
        Some(crate::widgets::dropdown(
            "ed-encoding-menu",
            at,
            options,
            current.unwrap_or(usize::MAX),
            theme(cx),
            3,
            move |i, _, cx| {
                if let Some(e) = Encoding::all().nth(i) {
                    let _ = me.update(cx, |_, cx| cx.emit(EditorEvent::ReadAs(e)));
                }
            },
            move |_, cx| {
                let _ = me2.update(cx, |this, cx| {
                    this.encoding_menu = None;
                    cx.notify();
                });
            },
        ))
    }

    pub(super) fn recolour(&mut self, cx: &mut Context<Self>) {
        if self.size > COLOUR_MAX || !crate::settings::prefs(cx).colour {
            // All of it is coloured when colours are on again.
            self.colours.clear();
            self.states.clear();
            self.tree = None;
            self.stale = Some((0, usize::MAX));
            return;
        }
        if let Some(g) = highlight::grammar(&self.hl_name()) {
            self.recolour_tree(g, cx);
            return;
        }
        let edits = self.edits;
        // A text opened is coloured at once; an edit, once typing has paused.
        let wait = if self.edits == 0 { 0 } else { 120 };
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(wait))
                .await;
            loop {
                let Some(job) = this
                    .update(cx, |this, _| this.colour_job(edits))
                    .ok()
                    .flatten()
                else {
                    return;
                };
                let (from, start, lines, old, changed) = job;
                let done = cx
                    .background_executor()
                    .spawn(async move { highlight::colour_lines(start, &lines, &old, changed) })
                    .await;
                let go = this
                    .update(cx, |this, cx| this.coloured(edits, from, done, cx))
                    .unwrap_or(false);
                if !go {
                    return;
                }
            }
        })
        .detach();
    }

    /// `recolour` for a language tree-sitter parses: the whole text is parsed again from its
    /// tree (only what the edits touched is parsed anew), and the lines that changed are coloured.
    fn recolour_tree(&mut self, g: &'static highlight::Grammar, cx: &mut Context<Self>) {
        let edits = self.edits;
        let wait = if self.edits == 0 { 0 } else { 120 };
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(wait))
                .await;
            let Some((old, lines, edited)) = this
                .update(cx, |this, _| this.tree_job(edits))
                .ok()
                .flatten()
            else {
                return;
            };
            let done = cx
                .background_executor()
                .spawn(async move { highlight::colour_tree(g, old, &lines, edited) })
                .await;
            let _ = this.update(cx, |this, cx| this.tree_coloured(edits, done, cx));
        })
        .detach();
    }

    /// The tree to go on from, the lines, and those edited, for the text after `edits` edits.
    #[allow(clippy::type_complexity)]
    fn tree_job(
        &mut self,
        edits: u64,
    ) -> Option<(Option<highlight::Parsed>, Vec<String>, Range<usize>)> {
        if self.edits != edits {
            return None;
        }
        let (first, last) = self.stale?;
        let n = self.lines.len();
        Some((
            self.tree.clone(),
            self.lines.clone(),
            first.min(n)..last.saturating_add(1).min(n),
        ))
    }

    /// Takes in the lines a tree coloured.
    fn tree_coloured(
        &mut self,
        edits: u64,
        done: Option<highlight::TreeColoured>,
        cx: &mut Context<Self>,
    ) {
        if self.edits != edits {
            // Edited meanwhile: the kept tree has been told of the edits, and goes on from there.
            return;
        }
        self.stale = None;
        self.states.clear();
        let Some(done) = done else {
            self.colours.clear();
            self.tree = None;
            cx.notify();
            return;
        };
        self.tree = Some(done.parsed);
        self.colours.resize_with(self.lines.len(), Vec::new);
        for (i, runs) in done.runs.into_iter().enumerate() {
            if let Some(c) = self.colours.get_mut(done.from + i) {
                *c = spans(runs);
            }
        }
        cx.notify();
    }

    /// The next piece to colour, for the text after `edits` edits: its first line, the state
    /// before it, its lines, the states kept after each of them, and the last of them that may
    /// have changed.
    #[allow(clippy::type_complexity)]
    fn colour_job(
        &mut self,
        edits: u64,
    ) -> Option<(
        usize,
        highlight::LineState,
        Vec<String>,
        Vec<Option<highlight::LineState>>,
        usize,
    )> {
        if self.edits != edits {
            return None;
        }
        let (first, last) = self.stale?;
        let n = self.lines.len();
        if n == 0 {
            return None;
        }
        self.states.resize_with(n, || None);
        self.colours.resize_with(n, Vec::new);
        // From the nearest line above with its state known, or the top.
        let from = (0..=first.min(n - 1))
            .rev()
            .find(|&i| self.states[i].is_some())
            .unwrap_or(0);
        let start = match self.states[from].clone() {
            Some(s) => s,
            None => match highlight::first_state(&self.hl_name(), &self.lines[0]) {
                Some(s) => s,
                None => {
                    // Plain text.
                    self.colours.clear();
                    self.states.clear();
                    self.stale = None;
                    return None;
                }
            },
        };
        self.states[from] = Some(start.clone());
        let end = piece_end(&self.lines, from, PIECE);
        let lines = self.lines[from..end].to_vec();
        let old = (from + 1..=end)
            .map(|i| self.states.get(i).cloned().flatten())
            .collect();
        Some((from, start, lines, old, last.saturating_sub(from)))
    }

    /// Takes in a piece's colours; true while there's more to colour.
    fn coloured(
        &mut self,
        edits: u64,
        from: usize,
        done: highlight::LinesColoured,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.edits != edits {
            return false;
        }
        let n = self.lines.len();
        let count = done.runs.len();
        for (i, runs) in done.runs.into_iter().enumerate() {
            self.colours[from + i] = spans(runs);
        }
        for (i, s) in done.after.into_iter().enumerate() {
            if from + i + 1 < n {
                self.states[from + i + 1] = Some(s);
            }
        }
        let end = from + count;
        self.stale = match self.stale {
            _ if done.met || end >= n => None,
            Some((_, last)) => Some((end, last)),
            None => None,
        };
        cx.notify();
        self.stale.is_some()
    }

    /// Line `i`, or (`span`: its bytes and first column) its row `k` when it's wrapped; `id` is
    /// the list's row.
    pub(super) fn row(
        &self,
        i: usize,
        span: Option<(Range<usize>, usize)>,
        k: usize,
        id: usize,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let t = theme(cx);
        // Only the columns in view are drawn, so a line of megabytes costs no more than a short
        // one; and the map of where each byte is shown is made only for a part with tabs.
        let full = self.lines[i].as_str();
        let wrapped_row = span.is_some();
        let (from, (vis, first_col)) = match span {
            // A wrapped row: its own bytes, from the column it starts at.
            Some((r, c)) => (c, (r, c)),
            None => {
                let from = self.hcol.get();
                (from, visible(full, from, self.cols.get().max(1)))
            }
        };
        let line = &full[vis.clone()];
        let pieces = text::pieces(full, vis.clone(), first_col);
        let (text, map) = if line.contains('\t') {
            let (t, m) = shown(line, first_col);
            (t, Some(m))
        } else {
            (line.to_string(), None)
        };
        let at = |b: usize| map.as_ref().map_or(b, |m| m[b]);
        let cw = self.char_w.get();
        let mut highlights: Vec<(Range<usize>, gpui::HighlightStyle)> = self
            .colours
            .get(i)
            .map(|spans| {
                spans
                    .iter()
                    .filter(|(r, _)| {
                        r.end <= full.len()
                            && full.is_char_boundary(r.start)
                            && full.is_char_boundary(r.end)
                    })
                    .filter_map(|(r, k)| {
                        let (a, b) = (r.start.max(vis.start), r.end.min(vis.end));
                        (a < b).then(|| {
                            let r = at(a - vis.start)..at(b - vis.start);
                            (r, crate::preview::style_of(*k, &t))
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        highlights.retain(|(r, _)| r.start < r.end);
        // The text starts at its first whole character, and each piece of it at its own column,
        // as marks and the caret do.
        let ends = pieces.iter().skip(1).map(|p| p.0).chain([vis.end]);
        let pieces: Vec<gpui::Div> = pieces
            .iter()
            .zip(ends)
            .map(|(&(start, col), end)| {
                let r = at(start - vis.start)..at(end - vis.start);
                let runs: Vec<_> = highlights
                    .iter()
                    .filter(|(h, _)| h.start < r.end && r.start < h.end)
                    .map(|(h, s)| {
                        let h = h.start.max(r.start) - r.start..h.end.min(r.end) - r.start;
                        (h, *s)
                    })
                    .collect();
                div()
                    .absolute()
                    .top_0()
                    .left(px(col.saturating_sub(from) as f32 * cw))
                    .child(StyledText::new(text[r].to_string()).with_highlights(runs))
            })
            .collect();
        // Columns are counted from the first byte drawn, not the line's start; places before it
        // are left of the view, and after it right of it.
        let x_of = |b: usize| {
            if b < vis.start {
                return -cw;
            }
            let c = text::column_from(full, vis.start, first_col, b.min(vis.end));
            let past = usize::from(b > vis.end);
            (c as f32 + past as f32 - from as f32) * cw
        };
        // Where a part of line `i` from byte `a` to `b` shows on this row: one character past
        // the end too for its line break (`on`: the part goes on to the next line). A wrapped
        // row has only its own bytes, so a part on another row of the line gets nothing here.
        let last_row = vis.end >= full.len();
        let part = |a: usize, b: usize, on: bool| -> Option<(f32, f32)> {
            if !wrapped_row {
                let x1 = if on { x_of(full.len()) + cw } else { x_of(b) };
                return Some((x_of(a), x1));
            }
            // Cut to this row's bytes; the line break's place is on the line's last row only.
            let (s, e) = (a.max(vis.start), b.min(vis.end));
            let x0 = x_of(s);
            let x1 = if on && last_row {
                x_of(full.len()) + cw
            } else {
                x_of(e)
            };
            (s <= e && x1 > x0).then_some((x0, x1))
        };
        let mut run = t.accent;
        run.a = 0.22;
        let chosen = self.chosen.iter().map(|m| (m, run));
        let hits = self.hits.iter().map(|m| (m, gpui::rgba(0xffd40055)));
        let mut marks: Vec<(f32, f32, gpui::Rgba)> = chosen
            .chain(hits)
            .filter(|(((l0, _), (l1, _)), _)| *l0 <= i && i <= *l1)
            .filter_map(|(((l0, b0), (l1, b1)), c)| {
                let a = if *l0 == i { *b0 } else { 0 };
                let (b, on) = if *l1 == i {
                    (*b1, false)
                } else {
                    (full.len(), true)
                };
                part(a, b, on).map(|(x0, x1)| (x0, x1, c))
            })
            .collect();
        if let Some(((l0, b0), (l1, b1))) = self.selection()
            && i >= l0
            && i <= l1
        {
            let a = if i == l0 { b0 } else { 0 };
            let (b, on) = if i == l1 {
                (b1, false)
            } else {
                (full.len(), true)
            };
            if let Some((x0, x1)) = part(a, b, on) {
                marks.push((x0, x1, t.text_sel));
            }
        }
        // Marks wholly out of view aren't drawn; the text area clips the rest.
        marks.retain(|(_, b, _)| *b > 0.0);
        // Left of the view (scrolled past) it isn't drawn; wrapped, only on the caret's row.
        // Out of the text's box either side (scrolled past) it isn't drawn.
        let cols = self.cols.get();
        let caret = (self.cursor.0 == i && (!wrapped_row || self.row_in_line(self.cursor) == k))
            .then(|| x_of(self.cursor.1))
            .filter(|x| *x >= 0.0 && (cols == 0 || *x <= (cols + 1) as f32 * cw));
        let current = self.cursor.0 == i;
        let drawn = self.drawn.clone();
        div()
            .id(("line", id))
            // As wide as the list, not as the text: the caret past a line's end (and on an empty
            // line) is inside the text's clipped box.
            .w_full()
            .h(px(line_h()))
            .relative()
            .flex()
            .flex_row()
            .when(current, |d| d.bg(t.hover))
            .child(
                canvas(
                    move |b, _, _| {
                        let mut d = drawn.borrow_mut();
                        d.retain(|(l, r, _)| (*l, *r) != (i, k));
                        d.push((i, k, b.origin.y.into()));
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .child(
                div()
                    .relative()
                    .w(px(self.gutter()))
                    .h(px(line_h()))
                    .flex_none()
                    .pr_3()
                    .text_right()
                    .text_color(if current { t.muted } else { t.subtle })
                    // A wrapped line's number is on its first row only.
                    .when(k == 0, |d| d.child((i + 1).to_string()))
                    .children(self.change_marks(i, k, last_row, &t))
                    .children(self.run_button(i, k, t, cx)),
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .h(px(line_h()))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .children(marks.into_iter().map(|(a, b, c)| {
                        div()
                            .absolute()
                            .top_0()
                            .left(px(a))
                            .w(px((b - a).max(2.0)))
                            .h(px(line_h()))
                            .bg(c)
                    }))
                    .children(pieces),
            )
            // The caret is the row's, not the text's: the text is clipped to its box, which would
            // cut the caret's 2 px over the line above and below, and at a line's start the
            // pixel it stands left of the column.
            .when_some(caret, |d, x| {
                // On whole device pixels and as wide everywhere (2 at 1×, 3 at 2×), as
                // `text_field::caret_bounds` has it; a div, as the marks are.
                let s = self.scale.get().max(0.5);
                let w = (1.5 * s).round().max(1.0) / s;
                // 1 px left of the column, so it sits in the gap before the character rather
                // than on it.
                d.child(
                    div()
                        .absolute()
                        .top(px(-2.))
                        .left(px(self.gutter() + (x * s).round() / s - 1.))
                        .w(px(w))
                        .h(px(line_h() + 4.))
                        .bg(t.accent),
                )
            })
            .into_any_element()
    }

    /// Under the text: the status line in a bar.
    pub(super) fn status_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex_none()
            .flex()
            .flex_row()
            .items_center()
            .px_3()
            .h(px(24.))
            .border_t_1()
            .border_color(theme(cx).line)
            .text_xs()
            .child(self.status_line(cx))
    }

    /// What happened last (or whether it's saved), what's selected, where the caret is, the line
    /// endings, the encoding and the language, across the bar it's put in.
    pub fn status_line(&self, cx: &mut Context<Self>) -> gpui::Div {
        let t = theme(cx);
        let actions = self.actions.clone().map(|f| f(cx));
        let who = self.who(cx);
        let (words, bad) = match &self.note {
            Some((w, bad)) => (w.clone(), *bad),
            None if self.is_dirty() => ("Unsaved changes".to_string(), false),
            None => ("Saved".to_string(), false),
        };
        let (l, b) = self.cursor;
        // Counted once per place and text, not on every frame (a line can be megabytes).
        let col = match self.caret_col.get() {
            Some((p, e, c)) if p == self.cursor && e == self.edits => c,
            _ => {
                let c = self
                    .lines
                    .get(l)
                    .map_or(0, |s| text::cells(&s[..b.min(s.len())], 0, 0).count());
                self.caret_col.set(Some((self.cursor, self.edits, c)));
                c
            }
        };
        let picked = self.picked_counts();
        let bom = self.bom;
        // Digits all as wide (tabular figures): the numbers change on every move while
        // selecting, and proportional ones made them and what's beside them shake.
        let digits = gpui::FontFeatures(std::sync::Arc::new(vec![("tnum".into(), 1)]));
        let seg = |text: String, tip: Option<&'static str>, id: &'static str| {
            div()
                .id(id)
                .map(|mut d| {
                    d.text_style().font_features = Some(digits.clone());
                    d
                })
                .text_color(if self.hot.is(&id.into()) {
                    t.text
                } else {
                    t.muted
                })
                .child(text)
                .when_some(tip, |d, tip| {
                    d.tooltip(move |_, cx| crate::widgets::Tip::view(tip.into(), cx))
                })
        };
        div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_row()
            .items_center()
            .gap_3()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(if bad { t.danger } else { t.muted })
                    .child(words),
            )
            .children(actions)
            .children(who.map(|who| {
                let more = who.more;
                div()
                    .id("ed-who")
                    .debug_selector(|| "ed-who".into())
                    // Shares the room with what happened last: a long message pushes nothing.
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_right()
                    .text_color(t.muted)
                    .child(who.words)
                    .tooltip(move |_, cx| crate::widgets::Tip::view(more.clone().into(), cx))
            }))
            .when(self.size > COLOUR_MAX, |d| {
                d.child(seg(
                    "Plain: big file".into(),
                    Some("Colours are off for text over 1 MB"),
                    "ed-plain",
                ))
            })
            .when(picked.0 > 0, |d| {
                let (pl, pc) = picked;
                d.child(seg(
                    format!(
                        "{pl} {}, {pc} {} selected",
                        if pl == 1 { "line" } else { "lines" },
                        if pc == 1 { "character" } else { "characters" },
                    ),
                    None,
                    "ed-picked",
                ))
            })
            .child(
                // Room for a few more digits, held to the right, so a longer number doesn't
                // push what's before it.
                seg(
                    format!("{}:{}", l + 1, col + 1),
                    Some("Line:column"),
                    "ed-caret",
                )
                .min_w(px(56.))
                .text_right(),
            )
            .child(seg(
                self.eol.label().into(),
                Some(if self.mixed {
                    "Line endings. The file had more than one kind: it's saved with this one."
                } else {
                    "Line endings"
                }),
                "ed-endings",
            ))
            // The encoding it's in: in a file's editor, a click picks another to read it in.
            .child(
                seg(
                    self.encoding.label().to_string() + if bom { " with BOM" } else { "" },
                    Some(if self.encodings {
                        "The encoding it's read and saved in. Wrong letters? Pick another."
                    } else {
                        "The encoding it's read and saved in"
                    }),
                    "ed-encoding",
                )
                .when(self.encodings, |d| {
                    d.cursor_pointer()
                        .on_hover(Self::hovering("ed-encoding", cx))
                        .on_mouse_down(
                            gpui::MouseButton::Left,
                            cx.listener(|this, ev: &gpui::MouseDownEvent, _, cx| {
                                cx.stop_propagation();
                                this.encoding_menu = Some(ev.position);
                                cx.notify();
                            }),
                        )
                }),
            )
            .children(self.encoding_menu(cx))
            // The language it's coloured as: a click picks another.
            .child(
                seg(
                    match self.lang {
                        Some(x) => highlight::LANGUAGES
                            .iter()
                            .find(|(_, e)| *e == x)
                            .map_or(x, |(l, _)| *l)
                            .to_string(),
                        None => language(&self.name).unwrap_or("Text").to_string(),
                    },
                    Some("Colour it as another language"),
                    "ed-language",
                )
                .cursor_pointer()
                .on_hover(Self::hovering("ed-language", cx))
                .on_mouse_down(
                    gpui::MouseButton::Left,
                    cx.listener(|this, ev: &gpui::MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        this.lang_menu = Some(ev.position);
                        cx.notify();
                    }),
                ),
            )
            .children(self.language_menu(cx))
            .child(
                div()
                    .flex_none()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_0p5()
                    .children(self.layout_buttons(cx))
                    // Long lines wrapped, or scrolled sideways: it switches in every editor.
                    .child(crate::widgets::icon_toggle(
                        "ed-wrap",
                        Icon::Wrap,
                        if self.wrap.get() {
                            "Wrap long lines: on"
                        } else {
                            "Wrap long lines: off"
                        },
                        self.wrap.get(),
                        t,
                        cx.listener(|_, _, _, cx| {
                            let mut p = crate::settings::prefs(cx);
                            p.wrap_code = !p.wrap_code;
                            cx.set_global(p);
                            cx.notify();
                        }),
                    )),
            )
    }
}

/// A line's (kind, bytes) runs as the byte ranges of its coloured ones.
fn spans(runs: Vec<(u8, u32)>) -> Vec<(Range<usize>, u8)> {
    let mut at = 0;
    runs.into_iter()
        .filter_map(|(k, len)| {
            let r = at..at + len as usize;
            at = r.end;
            (k != 0).then_some((r, k))
        })
        .collect()
}
