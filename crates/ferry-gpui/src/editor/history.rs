//! Undo and redo as diffs: each step keeps only the lines an edit changed (and what they became),
//! not the whole text, and typing one character after another is one step.

use super::Pos;

/// Steps kept for Undo.
const DEPTH: usize = 200;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Kind {
    /// One letter typed: joins the typing before it.
    Typing,
    Other,
}

struct Edit {
    /// The first line changed.
    start: usize,
    old: Vec<String>,
    new: Vec<String>,
    before: Pos,
    after: Pos,
    kind: Kind,
}

/// What an edit did to the lines: `removed` lines from `start` became `added` lines, taking
/// `old_bytes` and then `new_bytes` (counting each line's break). Colours and the size follow it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct Splice {
    pub start: usize,
    pub removed: usize,
    pub added: usize,
    pub old_bytes: usize,
    pub new_bytes: usize,
}

/// The bytes of `lines`, each with its line break.
pub(super) fn bytes_of(lines: &[String]) -> usize {
    lines.iter().map(|l| l.len() + 1).sum()
}

impl Edit {
    /// What undoing (`back`) or redoing this step did to the lines.
    fn splice(&self, back: bool) -> Splice {
        let (from, to) = if back {
            (&self.new, &self.old)
        } else {
            (&self.old, &self.new)
        };
        Splice {
            start: self.start,
            removed: from.len(),
            added: to.len(),
            old_bytes: bytes_of(from),
            new_bytes: bytes_of(to),
        }
    }
}

struct Pending {
    start: usize,
    old: Vec<String>,
    len_before: usize,
    before: Pos,
    kind: Kind,
}

#[derive(Default)]
pub(super) struct History {
    undo: Vec<Edit>,
    redo: Vec<Edit>,
    pending: Option<Pending>,
}

fn apply(lines: &mut Vec<String>, start: usize, remove: usize, with: &[String]) {
    let start = start.min(lines.len());
    let end = (start + remove).min(lines.len());
    lines.splice(start..end, with.iter().cloned());
}

impl History {
    /// Before an edit that can change lines `lo..=hi` (and add or remove lines among them).
    pub fn begin(&mut self, lines: &[String], lo: usize, hi: usize, cursor: Pos, kind: Kind) {
        let hi = hi.min(lines.len().saturating_sub(1));
        let lo = lo.min(hi);
        self.pending = Some(Pending {
            start: lo,
            old: lines[lo..=hi].to_vec(),
            len_before: lines.len(),
            before: cursor,
            kind,
        });
    }

    /// The edit begun turned out to change nothing.
    /// Whether an edit was begun and not finished.
    pub fn is_pending(&self) -> bool {
        self.pending.is_some()
    }

    pub fn cancel(&mut self) {
        self.pending = None;
    }

    /// After the edit: records what the lines it began with became, and says what it did to them
    /// (None when nothing changed).
    pub fn finish(&mut self, lines: &[String], cursor: Pos) -> Option<Splice> {
        let p = self.pending.take()?;
        let new_len = (p.old.len() + lines.len())
            .saturating_sub(p.len_before)
            .max(1);
        let end = (p.start + new_len).min(lines.len());
        let new = lines[p.start.min(end)..end].to_vec();
        if new == p.old {
            return None;
        }
        let splice = Splice {
            start: p.start,
            removed: p.old.len(),
            added: new.len(),
            old_bytes: bytes_of(&p.old),
            new_bytes: bytes_of(&new),
        };
        self.redo.clear();
        if p.kind == Kind::Typing {
            if let Some(prev) = self.undo.last_mut() {
                if prev.kind == Kind::Typing
                    && prev.start == p.start
                    && prev.new.len() == 1
                    && p.old.len() == 1
                    && new.len() == 1
                    && prev.after == p.before
                {
                    prev.new = new;
                    prev.after = cursor;
                    return Some(splice);
                }
            }
        }
        self.undo.push(Edit {
            start: p.start,
            old: p.old,
            new,
            before: p.before,
            after: cursor,
            kind: p.kind,
        });
        if self.undo.len() > DEPTH {
            self.undo.remove(0);
        }
        Some(splice)
    }

    /// Takes back the last step; where the cursor was before it.
    pub fn undo(&mut self, lines: &mut Vec<String>) -> Option<(Pos, Splice)> {
        self.pending = None;
        let e = self.undo.pop()?;
        apply(lines, e.start, e.new.len(), &e.old);
        let at = (e.before, e.splice(true));
        self.redo.push(e);
        Some(at)
    }

    /// Does the step taken back again; where the cursor was after it.
    pub fn redo(&mut self, lines: &mut Vec<String>) -> Option<(Pos, Splice)> {
        self.pending = None;
        let e = self.redo.pop()?;
        apply(lines, e.start, e.old.len(), &e.new);
        let at = (e.after, e.splice(false));
        self.undo.push(e);
        Some(at)
    }

    #[cfg(test)]
    pub fn depth(&self) -> (usize, usize) {
        (self.undo.len(), self.redo.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(s: &[&str]) -> Vec<String> {
        s.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn a_step_keeps_only_the_lines_it_changed() {
        let mut lines = v(&["a", "b", "c", "d"]);
        let mut h = History::default();
        h.begin(&lines, 1, 2, (1, 0), Kind::Other);
        lines[1] = "b".into();
        lines.splice(1..3, ["x".to_string(), "y".into(), "z".into()]);
        h.finish(&lines, (3, 1));
        assert_eq!(lines, v(&["a", "x", "y", "z", "d"]));
        assert_eq!(h.undo.last().map(|e| e.old.len()), Some(2));
        assert_eq!(
            h.undo(&mut lines),
            Some((
                (1, 0),
                Splice {
                    start: 1,
                    removed: 3,
                    added: 2,
                    old_bytes: 6,
                    new_bytes: 4
                }
            ))
        );
        assert_eq!(lines, v(&["a", "b", "c", "d"]));
        assert_eq!(h.redo(&mut lines).map(|r| r.0), Some((3, 1)));
        assert_eq!(lines, v(&["a", "x", "y", "z", "d"]));
        assert_eq!(h.depth(), (1, 0));
    }

    #[test]
    fn typing_in_a_row_is_one_step_and_a_new_edit_clears_redo() {
        let mut lines = v(&["", "end"]);
        let mut h = History::default();
        for (i, c) in "abc".chars().enumerate() {
            h.begin(&lines, 0, 0, (0, i), Kind::Typing);
            lines[0].push(c);
            h.finish(&lines, (0, i + 1));
        }
        assert_eq!(h.depth(), (1, 0));
        assert_eq!(h.undo(&mut lines).map(|r| r.0), Some((0, 0)));
        assert_eq!(lines, v(&["", "end"]));
        assert_eq!(h.redo(&mut lines).map(|r| r.0), Some((0, 3)));
        assert_eq!(lines[0], "abc");
        assert_eq!(h.undo(&mut lines).map(|r| r.0), Some((0, 0)));
        h.begin(&lines, 1, 1, (1, 0), Kind::Other);
        lines[1].push('!');
        h.finish(&lines, (1, 4));
        assert_eq!(h.depth(), (1, 0));
    }

    #[test]
    fn typing_after_moving_the_cursor_is_a_new_step() {
        let mut lines = v(&["ab"]);
        let mut h = History::default();
        h.begin(&lines, 0, 0, (0, 2), Kind::Typing);
        lines[0].push('c');
        h.finish(&lines, (0, 3));
        h.begin(&lines, 0, 0, (0, 0), Kind::Typing);
        lines[0].insert(0, 'x');
        h.finish(&lines, (0, 1));
        assert_eq!(h.depth(), (2, 0));
    }

    #[test]
    fn nothing_changed_nothing_kept_and_depth_is_capped() {
        let mut lines = v(&["a"]);
        let mut h = History::default();
        h.begin(&lines, 0, 0, (0, 0), Kind::Other);
        h.finish(&lines, (0, 0));
        assert_eq!(h.depth(), (0, 0));
        for i in 0..DEPTH + 20 {
            h.begin(&lines, 0, 0, (0, 0), Kind::Other);
            lines[0] = format!("{i}");
            h.finish(&lines, (0, 0));
        }
        assert_eq!(h.depth().0, DEPTH);
    }
}
