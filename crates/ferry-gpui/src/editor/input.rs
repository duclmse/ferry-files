//! The system's text input: what it asks of the editor (selection, marked text, replacing).

use super::*;

impl EntityInputHandler for Editor {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        actual: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let text: Vec<u16> = self.text().encode_utf16().collect();
        let r = range.start.min(text.len())..range.end.min(text.len());
        actual.replace(r.clone());
        Some(String::from_utf16_lossy(&text[r]))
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
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(r) = range {
            self.anchor = Some(self.pos_of_utf16(r.start));
            self.cursor = self.pos_of_utf16(r.end);
        } else if let Some(m) = self.marked.take() {
            let l = self.cursor.0;
            self.anchor = Some((l, m.start));
            self.cursor = (l, m.end);
        }
        self.marked = None;
        self.type_text(text, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        _: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(r) = range {
            self.anchor = Some(self.pos_of_utf16(r.start));
            self.cursor = self.pos_of_utf16(r.end);
        } else if let Some(m) = self.marked.take() {
            let l = self.cursor.0;
            self.anchor = Some((l, m.start));
            self.cursor = (l, m.end);
        }
        let start = self.selection().map_or(self.cursor, |(a, _)| a);
        self.type_text(text, cx);
        self.marked =
            (!text.is_empty() && !text.contains('\n')).then(|| start.1..start.1 + text.len());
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
        let x = column(&self.lines[l], b) as f32 * self.char_w.get();
        let y = self.top_of(l).unwrap_or(origin.y.into());
        Some(Bounds::new(
            gpui::point(origin.x + px(x), px(y)),
            gpui::size(px(2.), px(LINE_H)),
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
