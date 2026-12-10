//! A line's text as drawn: its code coloured as the editor colours it, the words changed in it
//! and what Find matched laid over that, each tab as four spaces.

use crate::theme::Theme;
use ferry_core::diff::{Kind, Row};
use ferry_core::preview::highlight;
use gpui::{HighlightStyle, StyledText};
use std::collections::HashMap;
use std::ops::Range;
use std::sync::atomic::{AtomicU64, Ordering};

/// Each line's colours (byte ranges in its text, and their kind), by row: the lines before the
/// change coloured as one text, and those after as another, so a comment or string over several
/// lines is coloured as the file's would be.
pub fn syntax(name: &str, rows: &[Row]) -> HashMap<usize, Vec<(Range<usize>, u8)>> {
    static N: AtomicU64 = AtomicU64::new(0);
    let mut out = HashMap::new();
    // The side after the change takes the lines the same on both.
    for before in [true, false] {
        let mut text = String::new();
        let mut at: Vec<(usize, usize)> = vec![];
        for (i, r) in rows.iter().enumerate() {
            let Row::Line { kind, text: t, .. } = r else {
                continue;
            };
            let mine = match kind {
                Kind::Same => !before,
                Kind::Gone => before,
                Kind::Added => !before,
            };
            if mine {
                at.push((i, text.len()));
                text.push_str(t);
                text.push('\n');
            }
        }
        if at.is_empty() || text.len() as u64 > highlight::COLOUR_MAX {
            continue;
        }
        let key = format!("diff\n{}", N.fetch_add(1, Ordering::Relaxed));
        let Some(runs) = highlight::colour(&key, name, 0, &text, None).runs else {
            continue;
        };
        let mut spans: Vec<(Range<usize>, u8)> = vec![];
        let mut pos = 0;
        for (kind, len) in runs {
            let end = pos + len as usize;
            if kind != 0 {
                spans.push((pos..end, kind));
            }
            pos = end;
        }
        let mut s = 0;
        for (n, &(row, start)) in at.iter().enumerate() {
            let end = at.get(n + 1).map_or(text.len(), |x| x.1) - 1;
            while s < spans.len() && spans[s].0.end <= start {
                s += 1;
            }
            let mut mine = vec![];
            let mut j = s;
            while j < spans.len() && spans[j].0.start < end {
                let r = &spans[j].0;
                let (a, b) = (r.start.max(start) - start, r.end.min(end) - start);
                if a < b {
                    mine.push((a..b, spans[j].1));
                }
                j += 1;
            }
            if !mine.is_empty() {
                out.insert(row, mine);
            }
        }
    }
    out
}

/// Where byte `pos` of `text` ends up once each tab is four spaces.
fn detabbed(text: &str, pos: usize) -> usize {
    let pos = pos.min(text.len());
    pos + 3 * text.as_bytes()[..pos]
        .iter()
        .filter(|&&b| b == b'\t')
        .count()
}

/// The layers of a line's looks, lowest first.
pub struct Looks<'a> {
    pub syntax: Option<&'a [(Range<usize>, u8)]>,
    pub words: Option<&'a [Range<usize>]>,
    /// What Find matched, and whether it's the match gone to.
    pub found: &'a [(Range<usize>, bool)],
    /// The words changed are marked in this.
    pub strong: gpui::Rgba,
    /// What's selected with the mouse.
    pub chosen: Option<Range<usize>>,
}

/// `text` drawn with its looks, each tab as four spaces.
pub fn styled(text: &str, l: Looks, t: &Theme) -> StyledText {
    let bg = |c: gpui::Rgba| HighlightStyle {
        background_color: Some(c.into()),
        ..Default::default()
    };
    let mut layers: Vec<(Range<usize>, HighlightStyle)> = vec![];
    for (r, k) in l.syntax.unwrap_or(&[]) {
        layers.push((r.clone(), crate::preview::style_of(*k, t)));
    }
    for r in l.words.unwrap_or(&[]) {
        layers.push((r.clone(), bg(l.strong)));
    }
    for (r, now) in l.found {
        let c = if *now { t.accent } else { t.warn };
        layers.push((r.clone(), bg(gpui::Rgba { a: 0.45, ..c })));
    }
    if let Some(r) = l.chosen {
        layers.push((r, bg(t.text_sel)));
    }
    let shown = text.replace('\t', "    ");
    let layers: Vec<(Range<usize>, HighlightStyle)> = layers
        .into_iter()
        .map(|(r, s)| (detabbed(text, r.start)..detabbed(text, r.end), s))
        .filter(|(r, _)| r.start < r.end && r.end <= shown.len())
        .collect();
    StyledText::new(shown.clone()).with_highlights(flatten(&shown, &layers))
}

/// Overlapping layers as runs one after the other, each with the layers over it merged (a later
/// layer over an earlier one). Runs start and end on character boundaries.
fn flatten(
    text: &str,
    layers: &[(Range<usize>, HighlightStyle)],
) -> Vec<(Range<usize>, HighlightStyle)> {
    let mut cuts: Vec<usize> = layers
        .iter()
        .flat_map(|(r, _)| [r.start, r.end])
        .filter(|&c| text.is_char_boundary(c))
        .collect();
    cuts.sort_unstable();
    cuts.dedup();
    let mut out = vec![];
    for w in cuts.windows(2) {
        let (a, b) = (w[0], w[1]);
        let mut style: Option<HighlightStyle> = None;
        for (r, s) in layers {
            if r.start <= a && b <= r.end {
                style = Some(match style {
                    Some(st) => st.highlight(*s),
                    None => *s,
                });
            }
        }
        if let Some(s) = style {
            out.push((a..b, s));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layers_become_runs() {
        let a = HighlightStyle {
            font_weight: Some(gpui::FontWeight::BOLD),
            ..Default::default()
        };
        let b = HighlightStyle {
            background_color: Some(gpui::red()),
            ..Default::default()
        };
        let runs = flatten("abcdef", &[(0..4, a), (2..6, b)]);
        let ranges: Vec<_> = runs.iter().map(|r| r.0.clone()).collect();
        assert_eq!(ranges, [0..2, 2..4, 4..6]);
        assert_eq!(runs[1].1, a.highlight(b));
        assert_eq!(detabbed("a\tb", 2), 5);
    }

    #[test]
    fn code_is_coloured_line_by_line() {
        let line = |kind, text: &str| Row::Line {
            kind,
            old: None,
            new: None,
            text: text.into(),
        };
        let rows = vec![
            line(Kind::Same, "fn main() {"),
            line(Kind::Gone, "    // old"),
            line(Kind::Added, "    let x = \"new\";"),
            line(Kind::Same, "}"),
        ];
        let s = syntax("main.rs", &rows);
        assert!(s.contains_key(&1) && s.contains_key(&2));
        // Every span is inside its own line.
        for (row, spans) in &s {
            let Row::Line { text, .. } = &rows[*row] else {
                panic!()
            };
            assert!(spans.iter().all(|(r, _)| r.end <= text.len()));
        }
    }
}
