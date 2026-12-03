//! Undo and redo as diffs: each step keeps only the lines an edit changed (and what they became),
//! not the whole text, and typing one character after another is one step.

use super::Pos;

/// Steps kept for Undo.
const DEPTH: usize = 200;
/// At most about this many bytes of text kept for Undo and Redo: a step that changed a line of
/// megabytes keeps all of it, so fewer such steps are kept (the last one always is).
const BYTES_MAX: usize = if cfg!(test) { 1 << 20 } else { 64 << 20 };

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Kind {
    /// One letter typed: joins the typing before it.
    Typing,
    /// Text an input method is composing: each change joins the one before, until it's done.
    Composing,
    Other,
}

struct Edit {
    /// Names the text this step leaves (`History::state`).
    id: u64,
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
/// When one line became one, `inline` is where in it the change began and how many bytes it
/// grew by, so its colours after that point move with the text.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct Splice {
    pub start: usize,
    pub removed: usize,
    pub added: usize,
    pub old_bytes: usize,
    pub new_bytes: usize,
    pub inline: Option<(usize, isize)>,
}

impl Splice {
    fn of(start: usize, from: &[String], to: &[String]) -> Splice {
        let inline = match (from, to) {
            ([a], [b]) => {
                let same = a.bytes().zip(b.bytes()).take_while(|(x, y)| x == y).count();
                Some((same, b.len() as isize - a.len() as isize))
            }
            _ => None,
        };
        Splice {
            start,
            removed: from.len(),
            added: to.len(),
            old_bytes: bytes_of(from),
            new_bytes: bytes_of(to),
            inline,
        }
    }
}

/// The bytes of `lines`, each with its line break.
pub(super) fn bytes_of(lines: &[String]) -> usize {
    lines.iter().map(|l| l.len() + 1).sum()
}

impl Edit {
    /// What undoing (`back`) or redoing this step did to the lines.
    fn splice(&self, back: bool) -> Splice {
        if back {
            Splice::of(self.start, &self.new, &self.old)
        } else {
            Splice::of(self.start, &self.old, &self.new)
        }
    }

    fn bytes(&self) -> usize {
        bytes_of(&self.old) + bytes_of(&self.new)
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
    /// The last step's id given out.
    ids: u64,
    /// The state of the text when nothing is left to undo (a step dropped off the end had it).
    base: u64,
    /// The next edit doesn't join the last step (it was saved, or composing ended).
    sealed: bool,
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

    /// Whether an edit was begun and not finished.
    pub fn is_pending(&self) -> bool {
        self.pending.is_some()
    }

    /// The edit begun turned out to change nothing.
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
        let splice = Splice::of(p.start, &p.old, &new);
        self.redo.clear();
        let sealed = std::mem::take(&mut self.sealed);
        if let Some(prev) = self.undo.last_mut().filter(|_| !sealed) {
            let one_line =
                prev.start == p.start && prev.new.len() == 1 && p.old.len() == 1 && new.len() == 1;
            let joins = match p.kind {
                Kind::Typing => prev.kind == Kind::Typing && prev.after == p.before,
                // The input method replaces what it marked, wherever its caret is in it.
                Kind::Composing => prev.kind == Kind::Composing,
                Kind::Other => false,
            };
            if one_line && joins {
                prev.new = new;
                prev.after = cursor;
                // A step changed in place leaves another text: it's named again.
                self.ids += 1;
                prev.id = self.ids;
                return Some(splice);
            }
        }
        self.ids += 1;
        self.undo.push(Edit {
            id: self.ids,
            start: p.start,
            old: p.old,
            new,
            before: p.before,
            after: cursor,
            kind: p.kind,
        });
        self.trim();
        Some(splice)
    }

    /// Drops the oldest steps past `DEPTH`, or past `BYTES_MAX` (keeping the last).
    fn trim(&mut self) {
        let mut bytes: usize = self.undo.iter().map(Edit::bytes).sum();
        let mut drop = 0;
        while drop + 1 < self.undo.len() && (self.undo.len() - drop > DEPTH || bytes > BYTES_MAX) {
            bytes -= self.undo[drop].bytes();
            drop += 1;
        }
        if drop > 0 {
            self.base = self.undo[drop - 1].id;
            self.undo.drain(..drop);
        }
    }

    /// Names the text as the steps have left it: the same name means the same text, so a text
    /// saved and then changed and changed back is known to be the one saved.
    pub fn state(&self) -> u64 {
        self.undo.last().map_or(self.base, |e| e.id)
    }

    /// The next edit is a step of its own, even typing after typing.
    pub fn seal(&mut self) {
        self.sealed = true;
    }

    /// Takes back the last step; where the cursor was before it.
    pub fn undo(&mut self, lines: &mut Vec<String>) -> Option<(Pos, Splice)> {
        self.pending = None;
        self.sealed = true;
        let e = self.undo.pop()?;
        apply(lines, e.start, e.new.len(), &e.old);
        let at = (e.before, e.splice(true));
        self.redo.push(e);
        Some(at)
    }

    /// Does the step taken back again; where the cursor was after it.
    pub fn redo(&mut self, lines: &mut Vec<String>) -> Option<(Pos, Splice)> {
        self.pending = None;
        self.sealed = true;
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
                    new_bytes: 4,
                    inline: None,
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

    #[test]
    fn the_state_names_the_text() {
        let mut lines = v(&["a"]);
        let mut h = History::default();
        assert_eq!(h.state(), 0);
        h.begin(&lines, 0, 0, (0, 1), Kind::Typing);
        lines[0].push('b');
        h.finish(&lines, (0, 2));
        let saved = h.state();
        h.seal();
        // Typing on after a save is a step of its own, so undoing it comes back to the saved text.
        h.begin(&lines, 0, 0, (0, 2), Kind::Typing);
        lines[0].push('c');
        assert!(h.finish(&lines, (0, 3)).is_some());
        assert_ne!(h.state(), saved);
        h.undo(&mut lines);
        assert_eq!((h.state(), lines[0].as_str()), (saved, "ab"));
        h.undo(&mut lines);
        assert_eq!(h.state(), 0);
    }

    #[test]
    fn composing_joins_and_a_line_edit_says_where() {
        let mut lines = v(&["xy"]);
        let mut h = History::default();
        for (i, t) in ["k", "ka", "か"].iter().enumerate() {
            h.begin(&lines, 0, 0, (0, 1 + i), Kind::Composing);
            lines[0] = format!("x{t}y");
            let sp = h.finish(&lines, (0, 9)).unwrap();
            assert!(sp.inline.is_some_and(|(at, _)| at >= 1));
        }
        assert_eq!(h.depth(), (1, 0));
        let (_, sp) = h.undo(&mut lines).unwrap();
        assert_eq!(sp.inline, Some((1, -3)));
        assert_eq!(lines, v(&["xy"]));
    }

    #[test]
    fn big_steps_are_dropped_first_by_bytes() {
        let big = "x".repeat(BYTES_MAX / 3);
        let mut lines = v(&[""]);
        let mut h = History::default();
        for i in 0..4 {
            h.begin(&lines, 0, 0, (0, 0), Kind::Other);
            lines[0] = format!("{i}{big}");
            h.finish(&lines, (0, 0));
        }
        // Each step keeps two copies of the line: only one fits.
        assert_eq!(h.depth().0, 1);
        assert_ne!(h.base, 0);
    }
}
