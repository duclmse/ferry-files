//! Rows of a comparison as they're drawn: side by side (each line gone beside the line added in
//! its place), and the words changed within a line that was changed rather than replaced.

use super::{Kind, Row};
use std::collections::HashMap;
use std::ops::Range;

/// A row side by side: a line on either side (by its index in the rows), or one row across
/// both (a fold, a hunk, a note).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Pair(Option<usize>, Option<usize>),
    Across(usize),
}

/// Each run of changed lines: the lines gone, then those added, by index in `rows`.
fn runs(rows: &[Row]) -> Vec<(Vec<usize>, Vec<usize>)> {
    let mut out = vec![];
    let mut run: (Vec<usize>, Vec<usize>) = (vec![], vec![]);
    for (i, r) in rows.iter().enumerate() {
        match r {
            Row::Line {
                kind: Kind::Gone, ..
            } => run.0.push(i),
            Row::Line {
                kind: Kind::Added, ..
            } => run.1.push(i),
            _ => {
                if !run.0.is_empty() || !run.1.is_empty() {
                    out.push(std::mem::take(&mut run));
                }
            }
        }
    }
    if !run.0.is_empty() || !run.1.is_empty() {
        out.push(run);
    }
    out
}

/// The rows side by side: a line the same on both sides, each run of changes as its lines gone
/// beside its lines added, the first beside the first.
pub fn side_by_side(rows: &[Row]) -> Vec<Side> {
    let mut out = vec![];
    let mut i = 0;
    while i < rows.len() {
        match &rows[i] {
            Row::Line {
                kind: Kind::Same, ..
            } => {
                out.push(Side::Pair(Some(i), Some(i)));
                i += 1;
            }
            Row::Line { .. } => {
                let (mut gone, mut added) = (vec![], vec![]);
                while let Some(Row::Line { kind, .. }) = rows.get(i) {
                    match kind {
                        Kind::Gone => gone.push(i),
                        Kind::Added => added.push(i),
                        Kind::Same => break,
                    }
                    i += 1;
                }
                for k in 0..gone.len().max(added.len()) {
                    out.push(Side::Pair(gone.get(k).copied(), added.get(k).copied()));
                }
            }
            _ => {
                out.push(Side::Across(i));
                i += 1;
            }
        }
    }
    out
}

/// Lines longer than this aren't compared word by word.
const WORDS_MAX: usize = 2000;

/// The words changed in each line gone that has a line added in its place, and in that line:
/// byte ranges of its text, by the row's index. Lines with too little in common are left
/// unmarked: marking nearly every word says less than the line's colour does.
pub fn changed_words(rows: &[Row]) -> HashMap<usize, Vec<Range<usize>>> {
    let text = |i: usize| match &rows[i] {
        Row::Line { text, .. } => text.as_str(),
        _ => "",
    };
    let mut out = HashMap::new();
    for (gone, added) in runs(rows) {
        for (&g, &a) in gone.iter().zip(&added) {
            let (old, new) = (text(g), text(a));
            if old.len() > WORDS_MAX || new.len() > WORDS_MAX {
                continue;
            }
            let d = similar::TextDiff::configure()
                .timeout(std::time::Duration::from_millis(50))
                .diff_words(old, new);
            // How much of the lines' words (spaces aside) is kept.
            let solid = |s: &str| s.chars().filter(|c| !c.is_whitespace()).count();
            let kept: usize = d
                .iter_all_changes()
                .filter(|c| c.tag() == similar::ChangeTag::Equal)
                .map(|c| solid(c.value()))
                .sum();
            if (kept as f32) < 0.4 * solid(old).max(solid(new)) as f32 {
                continue;
            }
            let (mut at_old, mut at_new) = (0, 0);
            let (mut in_old, mut in_new): (Vec<Range<usize>>, Vec<Range<usize>>) = (vec![], vec![]);
            let add = |v: &mut Vec<Range<usize>>, r: Range<usize>| match v.last_mut() {
                Some(last) if last.end == r.start => last.end = r.end,
                _ => v.push(r),
            };
            for c in d.iter_all_changes() {
                let n = c.value().len();
                match c.tag() {
                    similar::ChangeTag::Equal => {
                        at_old += n;
                        at_new += n;
                    }
                    similar::ChangeTag::Delete => {
                        if !c.value().trim().is_empty() {
                            add(&mut in_old, at_old..at_old + n);
                        }
                        at_old += n;
                    }
                    similar::ChangeTag::Insert => {
                        if !c.value().trim().is_empty() {
                            add(&mut in_new, at_new..at_new + n);
                        }
                        at_new += n;
                    }
                }
            }
            if !in_old.is_empty() {
                out.insert(g, in_old);
            }
            if !in_new.is_empty() {
                out.insert(a, in_new);
            }
        }
    }
    out
}

/// Where each run of changes starts, by row index: what Next change goes to.
pub fn change_starts(rows: &[Row]) -> Vec<usize> {
    (0..rows.len())
        .filter(|&i| rows[i].changed() && (i == 0 || !rows[i - 1].changed()))
        .collect()
}

#[cfg(test)]
#[allow(clippy::single_range_in_vec_init)]
mod tests {
    use super::*;

    fn line(kind: Kind, text: &str) -> Row {
        Row::Line {
            kind,
            old: None,
            new: None,
            text: text.into(),
        }
    }

    #[test]
    fn changes_go_side_by_side_with_their_words_marked() {
        let rows = vec![
            Row::Hunk("@@ -1,3 +1,3 @@".into()),
            line(Kind::Same, "a"),
            line(Kind::Gone, "let x = 1;"),
            line(Kind::Gone, "let y = 2;"),
            line(Kind::Added, "let x = 10;"),
            line(Kind::Same, "b"),
            line(Kind::Added, "c"),
        ];
        assert_eq!(
            side_by_side(&rows),
            [
                Side::Across(0),
                Side::Pair(Some(1), Some(1)),
                Side::Pair(Some(2), Some(4)),
                Side::Pair(Some(3), None),
                Side::Pair(Some(5), Some(5)),
                Side::Pair(None, Some(6)),
            ]
        );
        let words = changed_words(&rows);
        assert_eq!(words.get(&2), Some(&vec![8..10]));
        assert_eq!(words.get(&4), Some(&vec![8..11]));
        // Nothing to pair it with.
        assert!(!words.contains_key(&3) && !words.contains_key(&6));
        assert_eq!(change_starts(&rows), [2, 6]);
    }

    #[test]
    fn lines_with_little_in_common_are_not_marked() {
        let rows = vec![
            line(Kind::Gone, "completely different words here"),
            line(Kind::Added, "nothing alike at all"),
        ];
        assert!(changed_words(&rows).is_empty());
    }
}
