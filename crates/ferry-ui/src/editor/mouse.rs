//! The mouse, and where things are on the screen (for it and the system's text input).

use super::*;

impl Editor {
    /// The place under the mouse: on the line drawn there (or the nearest one drawn).
    pub(super) fn pos_at(&self, p: Point<Pixels>) -> Pos {
        let origin = self.text_at.get();
        let y: f32 = p.y.into();
        let (l, k) = {
            let drawn = self.drawn.borrow();
            drawn
                .iter()
                .find(|(_, _, top)| y >= *top && y < top + line_h())
                .or_else(|| {
                    drawn
                        .iter()
                        .min_by(|a, b| (a.2 - y).abs().total_cmp(&(b.2 - y).abs()))
                })
                .map_or(
                    (self.cursor.0, self.row_in_line(self.cursor)),
                    |(l, k, _)| (*l, *k),
                )
        };
        let l = l.min(self.lines.len() - 1);
        let x: f32 = (p.x - origin.x).into();
        let col = (x / self.char_w.get()).round().max(0.0) as usize;
        if self.wrapping() {
            return (l, self.byte_in_row(l, k, col));
        }
        (l, byte_at_column(&self.lines[l], col + self.hcol.get()))
    }

    /// Where the row place `p` is on is drawn, when it is.
    pub(super) fn top_of(&self, p: Pos) -> Option<f32> {
        let k = self.row_in_line(p);
        self.drawn
            .borrow()
            .iter()
            .find(|(i, r, _)| (*i, *r) == (p.0, k))
            .map(|(_, _, y)| *y)
    }

    pub(super) fn mouse_down(
        &mut self,
        ev: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.focus(window, cx);
        self.stop_choosing(cx);
        self.marked = None;
        self.goal = None;
        let at = self.pos_at(ev.position);
        self.select_unit = None;
        // Three clicks: the line, with its break; two: the word (or spaces, or signs) under it.
        // Dragging on from there goes by lines or words.
        if ev.click_count >= 2 && !ev.modifiers.shift {
            let clicks = ev.click_count.min(3);
            let (a, b) = self.unit_at(at, clicks);
            self.anchor = Some(a);
            self.cursor = b;
            self.select_unit = Some((a, b, clicks));
            self.selecting = true;
            cx.notify();
            return;
        }
        if ev.modifiers.shift {
            self.anchor.get_or_insert(self.cursor);
        } else {
            self.anchor = Some(at);
        }
        self.cursor = at;
        self.selecting = true;
        cx.notify();
    }

    pub(super) fn mouse_move(
        &mut self,
        ev: &MouseMoveEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.selecting && ev.pressed_button == Some(MouseButton::Left) {
            let p = self.pos_at(ev.position);
            if let Some((s, e, clicks)) = self.select_unit {
                // From the word (line) clicked to the whole word (line) under the mouse.
                let (ps, pe) = self.unit_at(p, clicks);
                if ps < s {
                    self.anchor = Some(e);
                    self.cursor = ps;
                } else {
                    self.anchor = Some(s);
                    self.cursor = pe.max(e);
                }
                self.reveal_x();
                cx.notify();
                return;
            }
            self.cursor = p;
            // Dragging past either side scrolls the lines that way.
            self.reveal_x();
            cx.notify();
        } else {
            self.selecting = false;
        }
    }

    /// The word (`clicks` 2) or the line with its break (3) at `p`: its start and end.
    fn unit_at(&self, (l, b): Pos, clicks: usize) -> (Pos, Pos) {
        if clicks >= 3 {
            let end = if l + 1 < self.lines.len() {
                (l + 1, 0)
            } else {
                (l, self.lines[l].len())
            };
            return ((l, 0), end);
        }
        let r = text::word_range(&self.lines[l], b);
        ((l, r.start), (l, r.end))
    }

    /// The text's flat UTF-16 offset of `p`, as input methods count.
    pub(super) fn utf16_of(&self, p: Pos) -> usize {
        let (l, b) = text::clamp_pos(&self.lines, p);
        let before: usize = self.lines[..l]
            .iter()
            .map(|s| s.encode_utf16().count() + 1)
            .sum();
        before + self.lines[l][..b].encode_utf16().count()
    }

    pub(super) fn pos_of_utf16(&self, mut at: usize) -> Pos {
        for (l, line) in self.lines.iter().enumerate() {
            let n = line.encode_utf16().count();
            if at <= n {
                let mut u = 0;
                for (i, c) in line.char_indices() {
                    if u >= at {
                        return (l, i);
                    }
                    u += c.len_utf16();
                }
                return (l, line.len());
            }
            at -= n + 1;
        }
        let l = self.lines.len() - 1;
        (l, self.lines[l].len())
    }
}
