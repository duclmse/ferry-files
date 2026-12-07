//! Picking text in the preview: what's selected, the text it copies, and how a line is split to
//! draw the selection as a background.

use super::*;

/// A selection in the lines: where the press began and where the pointer is now, each as a line
/// and a byte in it.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) struct Sel {
    pub anchor: (usize, usize),
    pub head: (usize, usize),
}

impl Sel {
    /// The two ends, the first one first.
    pub fn ordered(&self) -> ((usize, usize), (usize, usize)) {
        if self.anchor <= self.head {
            (self.anchor, self.head)
        } else {
            (self.head, self.anchor)
        }
    }

    pub fn is_empty(&self) -> bool {
        self.anchor == self.head
    }
}

/// The bytes of line `i` (`len` long) that are selected.
pub(super) fn line_range(sel: &Sel, i: usize, len: usize) -> Option<Range<usize>> {
    let (a, b) = sel.ordered();
    if i < a.0 || i > b.0 {
        return None;
    }
    let from = if i == a.0 { a.1.min(len) } else { 0 };
    let to = if i == b.0 { b.1.min(len) } else { len };
    (from < to).then_some(from..to)
}

/// `text` from byte `a` to `b`, each moved back to the start of its character.
fn cut(text: &str, a: usize, b: usize) -> &str {
    let snap = |mut x: usize| {
        x = x.min(text.len());
        while !text.is_char_boundary(x) {
            x -= 1;
        }
        x
    };
    let (a, b) = (snap(a), snap(b));
    &text[a..b.max(a)]
}

/// The text a selection copies: its lines' text (not their numbers), a new line between.
pub(super) fn selected_text(lines: &[Line], sel: &Sel) -> String {
    let (a, b) = sel.ordered();
    let mut out = String::new();
    for i in a.0..=b.0.min(lines.len().saturating_sub(1)) {
        let Some((text, _)) = lines.get(i) else {
            break;
        };
        let from = if i == a.0 { a.1 } else { 0 };
        let to = if i == b.0 { b.1 } else { text.len() };
        if i > a.0 {
            out.push('\n');
        }
        out.push_str(cut(text, from, to));
    }
    out
}

/// All the lines, when there are any.
pub(super) fn all(lines: &[Line]) -> Option<Sel> {
    let last = lines.last()?;
    Some(Sel {
        anchor: (0, 0),
        head: (lines.len() - 1, last.0.len()),
    })
}

/// The word at byte `ix` of `text` (letters, digits and _), or the one character there.
pub(super) fn word_at(text: &str, ix: usize) -> Range<usize> {
    let mut ix = ix.min(text.len());
    while !text.is_char_boundary(ix) {
        ix -= 1;
    }
    let word = |c: char| c.is_alphanumeric() || c == '_';
    let at = text[ix..].chars().next();
    let before = text[..ix].chars().next_back();
    // On a word's end, the word before it is meant.
    if !at.is_some_and(word) && !before.is_some_and(word) {
        return ix..ix + at.map_or(0, |c| c.len_utf8());
    }
    let mut start = ix;
    for (i, c) in text[..ix].char_indices().rev() {
        if !word(c) {
            break;
        }
        start = i;
    }
    let end = text[ix..]
        .char_indices()
        .find(|&(_, c)| !word(c))
        .map_or(text.len(), |(i, _)| ix + i);
    start..end
}

#[cfg(test)]
mod tests {
    use super::*;

    fn l(s: &str) -> Line {
        (s.to_string().into(), vec![])
    }

    #[test]
    fn a_selection_copies_its_text_across_lines() {
        let lines = [l("one"), l("two"), l("three")];
        let sel = Sel {
            anchor: (0, 1),
            head: (2, 2),
        };
        assert_eq!(selected_text(&lines, &sel), "ne\ntwo\nth");
        // Dragged upwards: the same.
        let back = Sel {
            anchor: sel.head,
            head: sel.anchor,
        };
        assert_eq!(selected_text(&lines, &back), "ne\ntwo\nth");
        let inside = Sel {
            anchor: (1, 1),
            head: (1, 3),
        };
        assert_eq!(selected_text(&lines, &inside), "wo");
        assert_eq!(
            selected_text(&lines, &all(&lines).unwrap()),
            "one\ntwo\nthree"
        );
    }

    #[test]
    fn a_cut_inside_a_character_is_moved_back() {
        let lines = [l("aéb")];
        let sel = Sel {
            anchor: (0, 0),
            head: (0, 2),
        };
        assert_eq!(selected_text(&lines, &sel), "a");
    }

    #[test]
    fn each_line_gets_its_part() {
        let sel = Sel {
            anchor: (1, 2),
            head: (3, 1),
        };
        assert_eq!(line_range(&sel, 0, 5), None);
        assert_eq!(line_range(&sel, 1, 5), Some(2..5));
        assert_eq!(line_range(&sel, 2, 4), Some(0..4));
        assert_eq!(line_range(&sel, 2, 0), None);
        assert_eq!(line_range(&sel, 3, 5), Some(0..1));
        assert_eq!(line_range(&sel, 4, 5), None);
    }

    #[test]
    fn a_double_click_picks_the_word() {
        assert_eq!(word_at("let foo_1 = 2;", 5), 4..9);
        assert_eq!(word_at("let foo_1 = 2;", 4), 4..9);
        // On the end of a word: that word.
        assert_eq!(word_at("let foo_1 = 2;", 9), 4..9);
        // On a symbol, just it.
        assert_eq!(word_at("a == b", 3), 3..4);
        assert_eq!(word_at("", 0), 0..0);
        assert_eq!(word_at("ab", 2), 0..2);
    }
}
