//! The system's text input: what it asks of the editor (selection, marked text, replacing).

use super::edits::lf;
use super::history::Kind;
use super::*;

impl EntityInputHandler for Editor {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        actual: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let (text, r) = text::slice_utf16(&self.lines, range);
        actual.replace(r);
        Some(text)
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let (a, b) = self.selection().unwrap_or((self.cursor, self.cursor));
        Some(UTF16Selection {
            range: self.utf16_of(a)..self.utf16_of(b),
            reversed: self.anchor.is_some_and(|a| a > self.cursor),
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        let m = self.marked.clone()?;
        let l = self.cursor.0;
        Some(self.utf16_of((l, m.start))..self.utf16_of((l, m.end)))
    }

    fn unmark_text(&mut self, _: &mut Window, _: &mut Context<Self>) {
        self.marked = None;
        self.history.seal();
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.read_only {
            return;
        }
        let composing = self.marked.is_some();
        self.pick_for_input(range);
        self.marked = None;
        if composing {
            // What was composed, as one undo step with the composing that led to it.
            self.put(&lf(text), Kind::Composing, cx);
            self.history.seal();
        } else {
            self.type_text(text, cx);
        }
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        new_selected: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.read_only {
            return;
        }
        self.pick_for_input(range);
        let text = lf(text);
        let start = self.selection().map_or(self.cursor, |(a, _)| a);
        self.put(&text, Kind::Composing, cx);
        if text.is_empty() || text.contains('\n') {
            return;
        }
        self.marked = Some(start.1..start.1 + text.len());
        // The input method's caret (or selection) in what it's composing, in UTF-16 units of it.
        if let Some(sel) = new_selected {
            let at = |u: usize| {
                let mut n = 0;
                for (i, c) in text.char_indices() {
                    if n >= u {
                        return i;
                    }
                    n += c.len_utf16();
                }
                text.len()
            };
            let (a, b) = (start.1 + at(sel.start), start.1 + at(sel.end));
            self.anchor = (a != b).then_some((start.0, a));
            self.cursor = (start.0, b);
        }
    }

    fn bounds_for_range(
        &mut self,
        range: Range<usize>,
        _: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let (l, b) = self.pos_of_utf16(range.start);
        let origin = self.text_at.get();
        // Columns from the row's start: the view's left edge, or a wrapped row's first column.
        let from = if self.wrapping() {
            let k = self.row_in_line((l, b));
            self.rows_of_line(l).get(k).map_or(0, |r| r.1)
        } else {
            self.hcol.get()
        };
        let x = (column(&self.lines[l], b) as f32 - from as f32) * self.char_w.get();
        let y = self.top_of((l, b)).unwrap_or(origin.y.into());
        Some(Bounds::new(
            gpui::point(origin.x + px(x), px(y)),
            gpui::size(px(2.), px(line_h())),
        ))
    }

    fn character_index_for_point(
        &mut self,
        p: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        let at = self.pos_at(p);
        Some(self.utf16_of(at))
    }
}

impl Editor {
    /// Selects what the input method replaces: `range` (UTF-16), else the text it marked.
    fn pick_for_input(&mut self, range: Option<Range<usize>>) {
        if let Some(r) = range {
            self.anchor = Some(self.pos_of_utf16(r.start));
            self.cursor = self.pos_of_utf16(r.end);
        } else if let Some(m) = self.marked.take() {
            let l = self.cursor.0;
            self.anchor = Some((l, m.start));
            self.cursor = (l, m.end);
        }
    }
}
