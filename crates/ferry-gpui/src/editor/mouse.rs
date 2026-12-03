//! The mouse, and where things are on the screen (for it and the system's text input).

use super::*;

impl Editor {
    /// The place under the mouse: on the line drawn there (or the nearest one drawn).
    pub(super) fn pos_at(&self, p: Point<Pixels>) -> Pos {
        let origin = self.text_at.get();
        let y: f32 = p.y.into();
        let drawn = self.drawn.borrow();
        let l = drawn
            .iter()
            .find(|(_, top)| y >= *top && y < top + LINE_H)
            .or_else(|| {
                drawn
                    .iter()
                    .min_by(|a, b| (a.1 - y).abs().total_cmp(&(b.1 - y).abs()))
            })
            .map_or(self.cursor.0, |(l, _)| *l)
            .min(self.lines.len() - 1);
        let x: f32 = (p.x - origin.x).into();
        let col = (x / self.char_w.get()).round().max(0.0) as usize + self.hcol.get();
        (l, byte_at_column(&self.lines[l], col))
    }

    /// Where line `l` is drawn, when it is.
    pub(super) fn top_of(&self, l: usize) -> Option<f32> {
        self.drawn
            .borrow()
            .iter()
            .find(|(i, _)| *i == l)
            .map(|(_, y)| *y)
    }

    pub(super) fn mouse_down(
        &mut self,
        ev: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.focus(window);
        self.marked = None;
        let at = self.pos_at(ev.position);
        if ev.click_count >= 2 {
            self.anchor = Some(self.word_edge(at, false));
            self.cursor = self.word_edge(at, true);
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
            self.cursor = self.pos_at(ev.position);
            // Dragging past either side scrolls the lines that way.
            self.reveal_x();
            cx.notify();
        } else {
            self.selecting = false;
        }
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
