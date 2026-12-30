//! Moving the caret and the selection, with the keys.

use super::*;
use unicode_segmentation::GraphemeCursor;

impl Editor {
    /// The place one character (as it's seen: é made of e and an accent is one) back.
    pub(super) fn prev_char(&self, (l, b): Pos) -> Pos {
        if b > 0 {
            let line = &self.lines[l];
            let p = GraphemeCursor::new(b, line.len(), true)
                .prev_boundary(line, 0)
                .ok()
                .flatten()
                .unwrap_or_else(|| line[..b].char_indices().next_back().map_or(0, |(i, _)| i));
            (l, p)
        } else if l > 0 {
            (l - 1, self.lines[l - 1].len())
        } else {
            (0, 0)
        }
    }

    pub(super) fn next_char(&self, (l, b): Pos) -> Pos {
        let line = &self.lines[l];
        if b < line.len() {
            let n = GraphemeCursor::new(b, line.len(), true)
                .next_boundary(line, 0)
                .ok()
                .flatten()
                .unwrap_or_else(|| b + line[b..].chars().next().map_or(0, char::len_utf8));
            (l, n)
        } else if l + 1 < self.lines.len() {
            (l + 1, 0)
        } else {
            (l, b)
        }
    }

    /// The next word's end (forward) or the start of the word before: what's not a word is passed
    /// over first, line breaks too.
    pub(super) fn word_edge(&self, from: Pos, forward: bool) -> Pos {
        let mut p = from;
        let is_word = |c: char| c.is_alphanumeric() || c == '_';
        let char_at = |p: Pos, this: &Self| -> Option<char> {
            if forward {
                this.lines[p.0][p.1..].chars().next()
            } else {
                this.lines[p.0][..p.1].chars().next_back()
            }
        };
        let step = |p: Pos, this: &Self| {
            if forward {
                this.next_char(p)
            } else {
                this.prev_char(p)
            }
        };
        // Spaces, signs and line breaks before the word.
        loop {
            if char_at(p, self).is_some_and(is_word) {
                break;
            }
            let n = step(p, self);
            if n == p {
                return p;
            }
            p = n;
        }
        while let Some(c) = char_at(p, self) {
            if !is_word(c) {
                break;
            }
            p = step(p, self);
        }
        p
    }

    /// Selects the bytes `cols` of line `line` (from 0), in the middle of the view when it isn't
    /// in it already: what Find in folder found there.
    pub fn select_at(&mut self, line: usize, cols: Range<usize>, cx: &mut Context<Self>) {
        let from = text::clamp_pos(&self.lines, (line, cols.start));
        let to = text::clamp_pos(&self.lines, (line, cols.end));
        self.history.seal();
        self.move_to(from, false, cx);
        self.move_to(to, true, cx);
        self.reveal_center();
    }

    /// The cursor moved to `to`; with `extend`, the selection grows to it.
    pub(super) fn move_to(&mut self, to: Pos, extend: bool, cx: &mut Context<Self>) {
        if extend {
            self.anchor.get_or_insert(self.cursor);
        } else {
            self.anchor = None;
        }
        self.cursor = to;
        self.marked = None;
        self.goal = None;
        self.reveal();
        cx.notify();
    }

    /// Moves `rows` lines up or down, to the column the caret was in before going up and down
    /// (a short line on the way doesn't pull it left); past the first or last line, to its start
    /// or end.
    pub(super) fn vertical(&mut self, rows: isize, extend: bool, cx: &mut Context<Self>) {
        if self.wrapping() {
            return self.vertical_wrapped(rows, extend, cx);
        }
        let (l, b) = self.cursor;
        let col = self.goal.unwrap_or_else(|| column(&self.lines[l], b));
        let last = self.lines.len() - 1;
        let want = l as isize + rows;
        let to = if want < 0 {
            (0, 0)
        } else if want as usize > last {
            (last, self.lines[last].len())
        } else {
            let nl = want as usize;
            (nl, byte_at_column(&self.lines[nl], col))
        };
        self.move_to(to, extend, cx);
        self.goal = Some(col);
    }

    /// As `vertical`, a wrapped row at a time: the column kept is the one across the row.
    fn vertical_wrapped(&mut self, rows: isize, extend: bool, cx: &mut Context<Self>) {
        let (l, b) = self.cursor;
        let k = self.row_in_line(self.cursor);
        let start = self.rows_of_line(l).get(k).map_or(0, |r| r.1);
        let col = self
            .goal
            .unwrap_or_else(|| column(&self.lines[l], b).saturating_sub(start));
        let want = self.row_index(self.cursor) as isize + rows;
        let last = self.lines.len() - 1;
        let to = if want < 0 {
            (0, 0)
        } else if want as usize >= self.row_count() {
            (last, self.lines[last].len())
        } else {
            let (nl, nk) = self.table_line_of(want as usize);
            (nl, self.byte_in_row(nl, nk, col))
        };
        self.move_to(to, extend, cx);
        self.goal = Some(col);
    }

    pub(super) fn left(&mut self, _: &Left, _: &mut Window, cx: &mut Context<Self>) {
        let to = match self.selection() {
            Some((a, _)) => a,
            None => self.prev_char(self.cursor),
        };
        self.move_to(to, false, cx);
    }

    pub(super) fn right(&mut self, _: &Right, _: &mut Window, cx: &mut Context<Self>) {
        let to = match self.selection() {
            Some((_, b)) => b,
            None => self.next_char(self.cursor),
        };
        self.move_to(to, false, cx);
    }

    pub(super) fn up(&mut self, _: &Up, _: &mut Window, cx: &mut Context<Self>) {
        self.vertical(-1, false, cx);
    }

    pub(super) fn down(&mut self, _: &Down, _: &mut Window, cx: &mut Context<Self>) {
        self.vertical(1, false, cx);
    }

    pub(super) fn home(&mut self, _: &Home, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.line_start(), false, cx);
    }

    pub(super) fn end(&mut self, _: &End, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.line_end(), false, cx);
    }

    /// Home goes to where the line's text starts, then to its very start. On a wrapped line's
    /// later row it goes to the row's start first.
    pub(super) fn line_start(&self) -> Pos {
        let (l, b) = self.cursor;
        let k = self.row_in_line(self.cursor);
        if k > 0 {
            let start = self.rows_of_line(l)[k].0.start;
            if b != start {
                return (l, start);
            }
        }
        let indent = self.lines[l].len() - self.lines[l].trim_start().len();
        (l, if b == indent { 0 } else { indent })
    }

    /// End goes to the end of the caret's row on a wrapped line (the place before its last
    /// character, as the row's end is the next row's start), then to the line's end.
    pub(super) fn line_end(&self) -> Pos {
        let (l, b) = self.cursor;
        let k = self.row_in_line(self.cursor);
        if k + 1 < self.rows_of_line(l).len() {
            let e = self.byte_in_row(l, k, usize::MAX / 2);
            if b != e {
                return (l, e);
            }
        }
        (l, self.lines[l].len())
    }

    pub(super) fn doc_start(&mut self, _: &DocStart, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to((0, 0), false, cx);
    }

    pub(super) fn doc_end(&mut self, _: &DocEnd, _: &mut Window, cx: &mut Context<Self>) {
        let l = self.lines.len() - 1;
        self.move_to((l, self.lines[l].len()), false, cx);
    }

    pub(super) fn page_up(&mut self, _: &PageUp, _: &mut Window, cx: &mut Context<Self>) {
        let n = self.rows.get().max(2) as isize - 1;
        self.vertical(-n, false, cx);
    }

    pub(super) fn page_down(&mut self, _: &PageDown, _: &mut Window, cx: &mut Context<Self>) {
        let n = self.rows.get().max(2) as isize - 1;
        self.vertical(n, false, cx);
    }

    pub(super) fn select_left(&mut self, _: &SelectLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.prev_char(self.cursor), true, cx);
    }

    pub(super) fn select_right(&mut self, _: &SelectRight, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.next_char(self.cursor), true, cx);
    }

    pub(super) fn select_up(&mut self, _: &SelectUp, _: &mut Window, cx: &mut Context<Self>) {
        self.vertical(-1, true, cx);
    }

    pub(super) fn select_down(&mut self, _: &SelectDown, _: &mut Window, cx: &mut Context<Self>) {
        self.vertical(1, true, cx);
    }

    pub(super) fn select_home(&mut self, _: &SelectHome, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.line_start(), true, cx);
    }

    pub(super) fn select_end(&mut self, _: &SelectEnd, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.line_end(), true, cx);
    }

    pub(super) fn word_left(&mut self, _: &WordLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.word_edge(self.cursor, false), false, cx);
    }

    pub(super) fn word_right(&mut self, _: &WordRight, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.word_edge(self.cursor, true), false, cx);
    }

    pub(super) fn select_word_left(
        &mut self,
        _: &SelectWordLeft,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.move_to(self.word_edge(self.cursor, false), true, cx);
    }

    pub(super) fn select_word_right(
        &mut self,
        _: &SelectWordRight,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.move_to(self.word_edge(self.cursor, true), true, cx);
    }

    pub(super) fn select_doc_start(
        &mut self,
        _: &SelectDocStart,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.move_to((0, 0), true, cx);
    }

    pub(super) fn select_doc_end(
        &mut self,
        _: &SelectDocEnd,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let l = self.lines.len() - 1;
        self.move_to((l, self.lines[l].len()), true, cx);
    }

    pub(super) fn select_all(&mut self, _: &SelectAll, _: &mut Window, cx: &mut Context<Self>) {
        let l = self.lines.len() - 1;
        self.anchor = Some((0, 0));
        self.marked = None;
        self.cursor = (l, self.lines[l].len());
        cx.notify();
    }
}
