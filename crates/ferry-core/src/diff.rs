//! Two texts compared line by line, for the editor's Timeline (a save against the text now):
//! each line kept, gone or added, with its numbers on either side, and long runs of lines that
//! are the same folded away but for a few around each change. A patch file's changes are read
//! into the same rows (`patch`), and both are drawn side by side with the words changed in a
//! line marked (`sides`).

pub mod apply;
pub mod patch;
pub mod sides;

/// What became of a line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Same,
    /// Only in the old text.
    Gone,
    /// Only in the new text.
    Added,
}

/// One line of the comparison.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Row {
    /// The line, its numbers in the old and new texts (from 1), and what became of it.
    Line {
        kind: Kind,
        old: Option<usize>,
        new: Option<usize>,
        text: String,
    },
    /// This many lines the same, folded away.
    Folded(usize),
    /// A patch's hunk starts: its `@@ -1,4 +1,5 @@ fn main` line.
    Hunk(String),
    /// Words about the file in place of lines ("Binary files differ", "No newline at end").
    Note(String),
}

impl Row {
    /// A line gone or added.
    pub fn changed(&self) -> bool {
        matches!(
            self,
            Row::Line {
                kind: Kind::Gone | Kind::Added,
                ..
            }
        )
    }
}

/// A comparison: its rows, and how many lines were added and gone.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Diff {
    pub rows: Vec<Row>,
    pub added: usize,
    pub gone: usize,
}

/// Lines kept around each change; runs of the same longer than twice this are folded.
pub const CONTEXT: usize = 3;

/// `old` against `new`, line by line, with `CONTEXT` lines around each change.
pub fn lines(old: &str, new: &str) -> Diff {
    lines_with(old, new, CONTEXT)
}

/// `old` against `new`, line by line, keeping `keep` unchanged lines around each change
/// (`usize::MAX`: every line). A comparison that would take long (two big, very different
/// texts) settles for a rougher answer after a couple of seconds.
pub fn lines_with(old: &str, new: &str, keep: usize) -> Diff {
    let d = similar::TextDiff::configure()
        .algorithm(similar::Algorithm::Patience)
        .timeout(std::time::Duration::from_secs(2))
        .diff_lines(old, new);
    let mut all = vec![];
    let (mut added, mut gone) = (0, 0);
    for c in d.iter_all_changes() {
        let kind = match c.tag() {
            similar::ChangeTag::Equal => Kind::Same,
            similar::ChangeTag::Delete => {
                gone += 1;
                Kind::Gone
            }
            similar::ChangeTag::Insert => {
                added += 1;
                Kind::Added
            }
        };
        let text = c.value().trim_end_matches(['\n', '\r']).to_string();
        all.push((
            kind,
            c.old_index().map(|i| i + 1),
            c.new_index().map(|i| i + 1),
            text,
        ));
    }
    Diff {
        rows: folded(all, keep),
        added,
        gone,
    }
}

type Plain = (Kind, Option<usize>, Option<usize>, String);

/// Runs of unchanged lines folded, but for `keep` beside each change.
fn folded(all: Vec<Plain>, keep: usize) -> Vec<Row> {
    let changed: Vec<bool> = all.iter().map(|l| l.0 != Kind::Same).collect();
    let near = |i: usize| {
        let lo = i.saturating_sub(keep);
        let hi = i.saturating_add(keep).saturating_add(1).min(changed.len());
        changed[lo..hi].iter().any(|&c| c)
    };
    let mut rows = vec![];
    let mut hidden = 0;
    for (i, (kind, old, new, text)) in all.into_iter().enumerate() {
        if kind == Kind::Same && !near(i) {
            hidden += 1;
            continue;
        }
        if hidden > 0 {
            rows.push(Row::Folded(hidden));
            hidden = 0;
        }
        rows.push(Row::Line {
            kind,
            old,
            new,
            text,
        });
    }
    if hidden > 0 {
        rows.push(Row::Folded(hidden));
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(d: &Diff) -> Vec<String> {
        d.rows
            .iter()
            .map(|r| match r {
                Row::Line { kind, text, .. } => format!("{kind:?} {text}"),
                Row::Folded(n) => format!("{n} folded"),
                other => format!("{other:?}"),
            })
            .collect()
    }

    #[test]
    fn changes_are_shown_with_the_lines_around_them() {
        let old: String = (1..=20).map(|i| format!("line {i}\n")).collect();
        let new = old.replace("line 10\n", "line ten\n");
        let d = lines(&old, &new);
        let all = lines_with(&old, &new, usize::MAX);
        assert_eq!((d.added, d.gone), (1, 1));
        assert_eq!(
            kinds(&d),
            [
                "6 folded",
                "Same line 7",
                "Same line 8",
                "Same line 9",
                "Gone line 10",
                "Added line ten",
                "Same line 11",
                "Same line 12",
                "Same line 13",
                "7 folded",
            ]
        );
        let Row::Line { old, new, .. } = &d.rows[5] else {
            panic!()
        };
        assert_eq!((*old, *new), (None, Some(10)));
        // The whole file: nothing folded.
        assert_eq!(all.rows.len(), 21);
        assert!(!all.rows.iter().any(|r| matches!(r, Row::Folded(_))));
    }

    #[test]
    fn the_same_text_is_one_fold() {
        let d = lines("a\nb\n", "a\nb\n");
        assert_eq!(kinds(&d), ["2 folded"]);
        assert_eq!(kinds(&lines("", "x")), ["Added x"]);
    }
}
