//! Wrapped lines: each line cut into rows that fit the width, after a space where there is one.
//! The font is monospaced, so a row is a run of columns and is drawn as the columns in view are
//! when the lines aren't wrapped (`row`). The list then has a row a line's piece, all the same
//! height.

use super::*;

/// A line's rows: each one's bytes and the column it starts at.
pub(super) type Rows = Vec<(Range<usize>, usize)>;

/// Where `line` breaks to fit `cols` columns: after the last space that fits, else where the
/// width runs out. Tabs keep the line's own tab stops. An empty line is one empty row.
pub(super) fn rows_of(line: &str, cols: usize) -> Rows {
    let cols = cols.max(1);
    let mut rows: Rows = vec![];
    let (mut start, mut start_col) = (0, 0);
    // Where the row can break: past a space, and the column there.
    let mut brk: Option<(usize, usize)> = None;
    for c in text::cells(line, 0, 0) {
        let end = c.col + c.width;
        if end > start_col + cols && c.start > start {
            let (b, bc) = brk.filter(|(b, _)| *b > start).unwrap_or((c.start, c.col));
            rows.push((start..b, start_col));
            (start, start_col) = (b, bc);
            brk = None;
        }
        if matches!(&line[c.start..c.end], " " | "\t") {
            brk = Some((c.end, end));
        }
    }
    rows.push((start..line.len(), start_col));
    rows
}

/// The row of `rows` byte `b` is on: at a break, the row it starts (where the caret goes).
pub(super) fn row_of(rows: &Rows, b: usize) -> usize {
    rows.iter().rposition(|(r, _)| r.start <= b).unwrap_or(0)
}

/// The rows of all the lines when they're wrapped at a width: worked out again when the text or
/// the width changes.
pub(super) struct Wrapped {
    /// What it was made for: the text (`Editor::text_key`) and the width in columns.
    pub key: (u64, usize, usize, usize),
    /// The first row of each line, and the count of all of them last.
    pub first: Vec<usize>,
    /// The rows of the lines that take more than one; the others are one row of all of it.
    pub more: std::collections::HashMap<usize, Rows>,
}

impl Wrapped {
    pub fn new(lines: &[String], cols: usize, key: (u64, usize, usize, usize)) -> Self {
        let mut first = Vec::with_capacity(lines.len() + 1);
        let mut more = std::collections::HashMap::new();
        let mut n = 0;
        for (l, line) in lines.iter().enumerate() {
            first.push(n);
            // Most lines fit: fewer bytes than columns, and no tab to widen them.
            if line.len() <= cols && !line.contains('\t') {
                n += 1;
                continue;
            }
            let rows = rows_of(line, cols);
            n += rows.len();
            if rows.len() > 1 {
                more.insert(l, rows);
            }
        }
        first.push(n);
        Wrapped { key, first, more }
    }

    /// How many rows there are.
    pub fn count(&self) -> usize {
        self.first.last().copied().unwrap_or(0)
    }

    /// Line `l`'s rows.
    pub fn rows(&self, lines: &[String], l: usize) -> Rows {
        match self.more.get(&l) {
            Some(r) => r.clone(),
            None => vec![(0..lines.get(l).map_or(0, String::len), 0)],
        }
    }

    /// The line and its row that row `r` of them all is.
    pub fn line_of(&self, r: usize) -> (usize, usize) {
        let l = self.first.partition_point(|&f| f <= r).saturating_sub(1);
        let l = l.min(self.first.len().saturating_sub(2));
        (l, r.saturating_sub(self.first[l]))
    }

    /// Which of them all is the row place `p` is on.
    pub fn row_at(&self, (l, b): Pos) -> usize {
        let k = self.more.get(&l).map_or(0, |rows| row_of(rows, b));
        self.first.get(l).copied().unwrap_or(0) + k
    }
}

impl Editor {
    /// Long lines wrap now: asked for, and the width known.
    pub(super) fn wrapping(&self) -> bool {
        self.wrap.get() && self.cols.get() > 0
    }

    /// The rows of all the lines, made again when the text or the width changed.
    fn table(&self) -> std::cell::Ref<'_, Wrapped> {
        let cols = self.cols.get().max(1);
        let key = (self.edits, self.size, self.lines.len(), cols);
        let stale = self.wrapped.borrow().as_ref().is_none_or(|w| w.key != key);
        if stale {
            *self.wrapped.borrow_mut() = Some(Wrapped::new(&self.lines, cols, key));
        }
        std::cell::Ref::map(self.wrapped.borrow(), |w| {
            w.as_ref().expect("made just above")
        })
    }

    /// How many rows the list has: a row a line, or a row a wrapped line's piece.
    pub(super) fn row_count(&self) -> usize {
        if self.wrapping() {
            self.table().count()
        } else {
            self.lines.len()
        }
    }

    /// Line `l`'s rows: its pieces when wrapped, else all of it from the left edge.
    pub(super) fn rows_of_line(&self, l: usize) -> Rows {
        if self.wrapping() {
            self.table().rows(&self.lines, l)
        } else {
            vec![(0..self.lines.get(l).map_or(0, String::len), 0)]
        }
    }

    /// Which of line `l`'s rows place `p` is on (0 unless wrapped).
    pub(super) fn row_in_line(&self, (l, b): Pos) -> usize {
        if self.wrapping() {
            row_of(&self.rows_of_line(l), b)
        } else {
            0
        }
    }

    /// The list's row place `p` is on.
    pub(super) fn row_index(&self, p: Pos) -> usize {
        if self.wrapping() {
            self.table().row_at(p)
        } else {
            p.0
        }
    }

    /// The list's row that is line `l`'s row `k`.
    pub(super) fn row_index_of_row(&self, l: usize, k: usize) -> usize {
        if self.wrapping() {
            self.table().first.get(l).copied().unwrap_or(0) + k
        } else {
            l
        }
    }

    /// The line and its row that the list's row `r` is, wrapped.
    pub(super) fn table_line_of(&self, r: usize) -> (usize, usize) {
        self.table().line_of(r)
    }

    /// The list's row `r`: a line, or a wrapped line's piece.
    pub(super) fn row_at(&self, r: usize, cx: &mut Context<Self>) -> gpui::AnyElement {
        if !self.wrapping() {
            return self.row(r, None, 0, r, cx);
        }
        let (l, k) = self.table().line_of(r);
        let rows = self.rows_of_line(l);
        let span = rows.get(k).cloned();
        self.row(l, span, k, r, cx)
    }

    /// The place `col` columns across line `l`'s row `k` (wrapped), kept on that row: past its
    /// end, before the last character of a row the line goes on from.
    pub(super) fn byte_in_row(&self, l: usize, k: usize, col: usize) -> usize {
        let line = &self.lines[l];
        let rows = self.rows_of_line(l);
        let Some((r, start)) = rows.get(k).cloned() else {
            return line.len();
        };
        let b = byte_at_column(line, start + col).clamp(r.start, r.end);
        if k + 1 < rows.len() && b >= r.end && r.end > r.start {
            line[..r.end]
                .char_indices()
                .next_back()
                .map_or(r.start, |(i, _)| i)
        } else {
            b
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cut(line: &str, cols: usize) -> Vec<&str> {
        rows_of(line, cols)
            .into_iter()
            .map(|(r, _)| &line[r])
            .collect()
    }

    #[test]
    fn a_line_breaks_after_the_last_space_that_fits() {
        assert_eq!(cut("one two three", 8), ["one two ", "three"]);
        assert_eq!(cut("one two three", 100), ["one two three"]);
        assert_eq!(cut("", 8), [""]);
    }

    #[test]
    fn a_word_too_long_for_a_row_is_cut_where_the_width_runs_out() {
        assert_eq!(cut("abcdefghij", 4), ["abcd", "efgh", "ij"]);
        assert_eq!(cut("ab cdefghij", 4), ["ab ", "cdef", "ghij"]);
    }

    /// Rows are as wide as what's drawn: marks take no room, 中 takes two columns.
    #[test]
    fn rows_count_the_characters_seen() {
        assert_eq!(rows_of("e\u{301}e\u{301}e\u{301}", 3).len(), 1);
        assert_eq!(rows_of("中文中文", 4).len(), 2);
    }

    #[test]
    fn rows_start_at_their_columns_and_a_break_goes_with_the_row_after() {
        let rows = rows_of("one two three", 8);
        assert_eq!(rows, vec![(0..8, 0), (8..13, 8)]);
        assert_eq!(row_of(&rows, 7), 0);
        assert_eq!(row_of(&rows, 8), 1);
        assert_eq!(row_of(&rows, 13), 1);
    }

    #[test]
    fn rows_are_counted_across_the_lines() {
        let lines: Vec<String> = ["short", "one two three", "x"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let w = Wrapped::new(&lines, 8, (0, 0, 0, 8));
        assert_eq!(w.count(), 4);
        assert_eq!(w.line_of(0), (0, 0));
        assert_eq!(w.line_of(1), (1, 0));
        assert_eq!(w.line_of(2), (1, 1));
        assert_eq!(w.line_of(3), (2, 0));
        assert_eq!(w.row_at((1, 10)), 2);
        assert_eq!(w.row_at((2, 0)), 3);
    }
}
