//! Painting: the colours of the text, a line of it, and the status bar under it.

use super::*;

impl Editor {
    /// Colours the text again, in the background, a moment after the last edit.
    pub(super) fn recolour(&mut self, cx: &mut Context<Self>) {
        let size: usize = self.lines.iter().map(|l| l.len() + 1).sum();
        if size > COLOUR_MAX || !crate::settings::prefs(cx).colour {
            self.colours.clear();
            return;
        }
        let (key, name, edits) = (
            format!("{}\n{}", self.key, self.path),
            self.name.clone(),
            self.edits,
        );
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(250))
                .await;
            // The text is joined once typing has paused, not on every key.
            let Some(text) = this
                .update(cx, |this, _| (this.edits == edits).then(|| this.text()))
                .ok()
                .flatten()
            else {
                return;
            };
            let runs = cx
                .background_executor()
                .spawn(async move {
                    let c = highlight::colour(&key, &name, 0, &text, None);
                    crate::preview::lines(&text, c.runs.as_deref())
                        .into_iter()
                        .map(|(_, spans)| spans)
                        .collect::<Vec<_>>()
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.edits == edits {
                    this.colours = runs;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(super) fn row(&self, i: usize, cx: &mut Context<Self>) -> gpui::AnyElement {
        let t = theme(cx);
        let line = &self.lines[i];
        let (text, map) = shown(line);
        let cw = self.char_w.get();
        let mut highlights: Vec<(Range<usize>, gpui::HighlightStyle)> = self
            .colours
            .get(i)
            .map(|spans| {
                spans
                    .iter()
                    .filter(|(r, _)| r.end <= line.len())
                    .map(|(r, k)| (map[r.start]..map[r.end], crate::preview::style_of(*k, &t)))
                    .collect()
            })
            .unwrap_or_default();
        highlights.retain(|(r, _)| r.start < r.end);
        let x_of = |b: usize| column(line, b) as f32 * cw;
        let mut marks: Vec<(f32, f32, gpui::Rgba)> = self
            .hits
            .iter()
            .filter(|((l0, _), (l1, _))| *l0 <= i && i <= *l1)
            .map(|((l0, b0), (l1, b1))| {
                let a = if *l0 == i { x_of(*b0) } else { 0.0 };
                let b = if *l1 == i {
                    x_of(*b1)
                } else {
                    x_of(line.len()) + cw
                };
                (a, b, gpui::rgba(0xffd40055))
            })
            .collect();
        if let Some(((l0, b0), (l1, b1))) = self.selection() {
            if i >= l0 && i <= l1 {
                let a = if i == l0 { x_of(b0) } else { 0.0 };
                let b = if i == l1 {
                    x_of(b1)
                } else {
                    x_of(line.len()) + cw
                };
                marks.push((a, b, t.selected));
            }
        }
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
                    .child(StyledText::new(text).with_highlights(highlights))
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
        let (words, bad) = match &self.note {
            Some((w, bad)) => (w.clone(), *bad),
            None if self.dirty => ("Unsaved changes".to_string(), false),
            None => ("Saved".to_string(), false),
        };
        let (l, b) = self.cursor;
        let col = self
            .lines
            .get(l)
            .map_or(0, |s| s[..b.min(s.len())].chars().count());
        let picked = self.selected_text().map_or((0, 0), |s| selected(&s));
        let bom = self
            .lines
            .first()
            .is_some_and(|s| s.starts_with('\u{feff}'));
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
            .when(
                self.lines.iter().map(|l| l.len() + 1).sum::<usize>() > COLOUR_MAX,
                |d| {
                    d.child(seg(
                        "Plain: big file".into(),
                        Some("Colours are off for text over 1 MB"),
                        "ed-plain",
                    ))
                },
            )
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
    }
}
