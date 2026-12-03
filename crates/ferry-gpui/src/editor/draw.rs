//! Painting: the colours of the text, a line of it, and the status bar under it.

use super::*;

impl Editor {
    /// Colours the text again, in the background, a moment after the last edit.
    pub(super) fn recolour(&mut self, cx: &mut Context<Self>) {
        if self.size > COLOUR_MAX || !crate::settings::prefs(cx).colour {
            self.colours.clear();
            self.colour_stopped = false;
            return;
        }
        // Each run has a key of its own: the parser's state is kept between the pieces of a run,
        // and a run that's dropped for a newer edit mustn't hand its state to the next one.
        let (key, name, edits) = (
            format!("{}\n{}\n{}", self.key, self.path, self.edits),
            self.name.clone(),
            self.edits,
        );
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(250))
                .await;
            // The text is joined once typing has paused, not on every key. Lines in view come
            // from the top: the text is coloured a piece at a time, each shown as it's done, and
            // the colours already there (moved with their lines) stay until their piece is.
            let Some((text, pieces)) = this
                .update(cx, |this, _| {
                    (this.edits == edits)
                        .then(|| (Arc::new(this.text()), chunk_lines(&this.lines, PIECE)))
                })
                .ok()
                .flatten()
            else {
                return;
            };
            let count = pieces.len();
            for (n, (first, bytes)) in pieces.into_iter().enumerate() {
                let next = (n + 1 < count).then_some(bytes.end as u64);
                let (key, name, text) = (key.clone(), name.clone(), text.clone());
                let (runs, stopped) = cx
                    .background_executor()
                    .spawn(async move {
                        let piece = &text[bytes.clone()];
                        let c = highlight::colour(&key, &name, bytes.start as u64, piece, next);
                        let runs = crate::preview::lines(piece, c.runs.as_deref())
                            .into_iter()
                            .map(|(_, spans)| spans)
                            .collect::<Vec<_>>();
                        (runs, c.stopped)
                    })
                    .await;
                let go = this
                    .update(cx, |this, cx| {
                        if this.edits != edits {
                            return false;
                        }
                        let end = (first + runs.len()).min(this.lines.len());
                        if this.colours.len() < end {
                            this.colours.resize_with(end, Vec::new);
                        }
                        for (slot, spans) in this.colours[first..end].iter_mut().zip(runs) {
                            *slot = spans;
                        }
                        this.colour_stopped = stopped;
                        cx.notify();
                        !stopped
                    })
                    .unwrap_or(false);
                if !go {
                    return;
                }
            }
        })
        .detach();
    }

    pub(super) fn row(&self, i: usize, cx: &mut Context<Self>) -> gpui::AnyElement {
        let t = theme(cx);
        // Only the columns in view are drawn, so a line of megabytes costs no more than a short
        // one; and the map of where each byte is shown is made only for a part with tabs.
        let full = self.lines[i].as_str();
        let from = self.hcol.get();
        let (vis, first_col) = visible(full, from, self.cols.get().max(1));
        let line = &full[vis.clone()];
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
        // The text starts at its first whole character; marks and the caret go by column.
        let pad = first_col.saturating_sub(from) as f32 * cw;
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
        let mut marks: Vec<(f32, f32, gpui::Rgba)> = self
            .hits
            .iter()
            .filter(|((l0, _), (l1, _))| *l0 <= i && i <= *l1)
            .map(|((l0, b0), (l1, b1))| {
                let a = if *l0 == i { x_of(*b0) } else { x_of(0) };
                let b = if *l1 == i {
                    x_of(*b1)
                } else {
                    x_of(full.len()) + cw
                };
                (a, b, gpui::rgba(0xffd40055))
            })
            .collect();
        if let Some(((l0, b0), (l1, b1))) = self.selection() {
            if i >= l0 && i <= l1 {
                let a = if i == l0 { x_of(b0) } else { x_of(0) };
                let b = if i == l1 {
                    x_of(b1)
                } else {
                    x_of(full.len()) + cw
                };
                marks.push((a, b, t.selected));
            }
        }
        // Marks wholly out of view aren't drawn; the text area clips the rest.
        marks.retain(|(_, b, _)| *b > 0.0);
        let caret = (self.cursor.0 == i).then(|| x_of(self.cursor.1));
        let current = self.cursor.0 == i;
        let drawn = self.drawn.clone();
        div()
            .id(("line", i))
            .h(px(LINE_H))
            .relative()
            .flex()
            .flex_row()
            .when(current, |d| d.bg(t.hover))
            .child(
                canvas(
                    move |b, _, _| {
                        let mut d = drawn.borrow_mut();
                        d.retain(|(l, _)| *l != i);
                        d.push((i, b.origin.y.into()));
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .child(
                div()
                    .w(px(GUTTER))
                    .flex_none()
                    .pr_3()
                    .text_right()
                    .text_color(if current { t.muted } else { t.subtle })
                    .child((i + 1).to_string()),
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .h(px(LINE_H))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .children(marks.into_iter().map(|(a, b, c)| {
                        div()
                            .absolute()
                            .top_0()
                            .left(px(a))
                            .w(px((b - a).max(2.0)))
                            .h(px(LINE_H))
                            .bg(c)
                    }))
                    .child(
                        div()
                            .pl(px(pad))
                            .child(StyledText::new(text).with_highlights(highlights)),
                    )
                    .when_some(caret, |d, x| {
                        d.child(
                            div()
                                .absolute()
                                .top_0()
                                .left(px(x))
                                .w(px(1.5))
                                .h(px(LINE_H))
                                .bg(t.accent),
                        )
                    }),
            )
            .into_any_element()
    }

    /// Under the text: what happened last (or whether it's saved), what's selected, where the
    /// caret is, the line endings, the encoding and the language.
    pub(super) fn status_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let trailer = self.trailer.clone().map(|f| f(cx));
        let (words, bad) = match &self.note {
            Some((w, bad)) => (w.clone(), *bad),
            None if self.dirty() => ("Unsaved changes".to_string(), false),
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
                    .map_or(0, |s| s[..b.min(s.len())].chars().count());
                self.caret_col.set(Some((self.cursor, self.edits, c)));
                c
            }
        };
        let picked = self.picked_counts();
        let bom = self.bom;
        let seg = |text: String, tip: Option<&'static str>, id: &'static str| {
            div()
                .id(id)
                .text_color(t.muted)
                .child(text)
                .when_some(tip, |d, tip| {
                    d.tooltip(move |_, cx| crate::widgets::Tip::view(tip.into(), cx))
                })
        };
        div()
            .flex_none()
            .flex()
            .flex_row()
            .items_center()
            .gap_3()
            .px_3()
            .h(px(24.))
            .border_t_1()
            .border_color(t.line)
            .text_xs()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(if bad { t.danger } else { t.muted })
                    .child(words),
            )
            .when(self.conflict, |d| {
                d.child(word_button(
                    "ed-overwrite",
                    None,
                    "Overwrite",
                    false,
                    t,
                    cx.listener(|this, _, _, cx| this.write(false, cx)),
                ))
                .child(word_button(
                    "ed-reload",
                    None,
                    "Reload",
                    false,
                    t,
                    cx.listener(|this, _, _, cx| this.reload(cx)),
                ))
            })
            .when(self.size > COLOUR_MAX, |d| {
                d.child(seg(
                    "Plain: big file".into(),
                    Some("Colours are off for text over 1 MB"),
                    "ed-plain",
                ))
            })
            .when(self.colour_stopped && self.size <= COLOUR_MAX, |d| {
                d.child(seg(
                    "Colours stopped".into(),
                    Some("Colouring took too long, so the rest of the text is plain"),
                    "ed-stopped",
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
            .child(seg(
                format!("{}:{}", l + 1, col + 1),
                Some("Line:column"),
                "ed-caret",
            ))
            .child(seg(
                self.eol.label().into(),
                Some(if self.mixed {
                    "Line endings. The file had more than one kind: it's saved with this one."
                } else {
                    "Line endings"
                }),
                "ed-endings",
            ))
            .child(seg(
                if bom { "UTF-8 with BOM" } else { "UTF-8" }.into(),
                None,
                "ed-encoding",
            ))
            .child(seg(
                language(&self.name).unwrap_or("Text").into(),
                None,
                "ed-language",
            ))
            .children(trailer)
    }
}
