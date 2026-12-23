//! A paragraph of a book, wrapped only between words. GPUI's own wrapping may break a line before
//! any letter it doesn't know as part of a word (Vietnamese "ệ", a combining accent, the
//! apostrophe in "don’t"), splitting words across lines; this breaks at spaces, and inside a word
//! only when the word alone is wider than the line.

use gpui::{
    App, AvailableSpace, Bounds, Element, ElementId, GlobalElementId, HighlightStyle,
    InspectorElementId, LayoutId, Pixels, Point, ShapedLine, SharedString, Size, TextRun, Window,
    px,
};
use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;

/// Text drawn as `StyledText` would be, with its highlights, wrapped between words.
pub struct Prose {
    text: SharedString,
    highlights: Vec<(Range<usize>, HighlightStyle)>,
    laid: Rc<RefCell<Option<Laid>>>,
}

/// The lines for the width they were laid out at.
struct Laid {
    width: Option<Pixels>,
    lines: Vec<ShapedLine>,
    /// Where each line starts in the text.
    starts: Vec<usize>,
    len: usize,
    line_height: Pixels,
    size: Size<Pixels>,
    /// Where the text was placed, once it is.
    bounds: Option<Bounds<Pixels>>,
}

/// A handle to a `Prose`'s lines once laid out, for finding the text under the mouse.
#[derive(Clone)]
pub struct ProseLayout(Rc<RefCell<Option<Laid>>>);

impl ProseLayout {
    /// The byte under `pos`, as `TextLayout::index_for_position`: `Ok` on a character, else
    /// `Err` with the nearest place between characters.
    pub fn index_for_position(&self, pos: Point<Pixels>) -> Result<usize, usize> {
        let laid = self.0.borrow();
        let Some((l, b)) = laid.as_ref().and_then(|l| Some((l, l.bounds?))) else {
            return Err(0);
        };
        if pos.y < b.top() {
            return Err(0);
        }
        for (i, line) in l.lines.iter().enumerate() {
            if pos.y > b.top() + l.line_height * (i + 1) as f32 {
                continue;
            }
            let x = pos.x - b.left();
            let start = l.starts[i];
            return match line.index_for_x(x).filter(|_| x >= px(0.)) {
                Some(j) => Ok(start + j),
                None => Err(start + line.closest_index_for_x(x)),
            };
        }
        Err(l.len)
    }
}

impl ProseLayout {
    /// Where a caret before byte `i` goes, as drawn last: a thin bar a line high. At a break
    /// between lines, the end of the line before.
    pub fn caret_at(&self, i: usize) -> Option<Bounds<Pixels>> {
        let laid = self.0.borrow();
        let l = laid.as_ref()?;
        let b = l.bounds?;
        let k = l.starts.partition_point(|&s| s <= i).saturating_sub(1);
        let line = l.lines.get(k)?;
        let x = line.x_for_index(i.saturating_sub(l.starts[k]).min(line.len));
        Some(Bounds::new(
            gpui::point(b.left() + x, b.top() + l.line_height * k as f32),
            gpui::size(px(1.5), l.line_height),
        ))
    }

    /// The line byte `i` is on (as `caret_at` draws it), its bytes, and how many lines there are.
    pub fn line_of(&self, i: usize) -> Option<(usize, Range<usize>, usize)> {
        let laid = self.0.borrow();
        let l = laid.as_ref()?;
        let k = l.starts.partition_point(|&s| s <= i).saturating_sub(1);
        let line = l.lines.get(k)?;
        Some((k, l.starts[k]..l.starts[k] + line.len, l.lines.len()))
    }

    /// What a double click at byte `i` of `text` selects (`clicks` 2): its word; three, the line
    /// it's on, as laid out.
    pub fn clicked(&self, text: &str, i: usize, clicks: usize) -> Range<usize> {
        if clicks == 2 {
            return crate::text_field::word_around(text, i);
        }
        self.line_of(i).map_or(0..text.len(), |(_, r, _)| {
            r.start.min(text.len())..r.end.min(text.len())
        })
    }

    /// The place on line `k` closest to `x` on the screen; the last line for `k` past the end.
    pub fn index_on_line(&self, k: usize, x: Pixels) -> Option<usize> {
        let laid = self.0.borrow();
        let l = laid.as_ref()?;
        let b = l.bounds?;
        let k = k.min(l.lines.len().checked_sub(1)?);
        Some(l.starts[k] + l.lines[k].closest_index_for_x(x - b.left()))
    }
}

/// `text` as a paragraph: a line break starts a new line, as in `StyledText`; tabs and carriage
/// returns are spaces (same length, so highlights keep their ranges).
pub fn prose(text: impl Into<SharedString>) -> Prose {
    let text: SharedString = text.into();
    let text = if text.contains(['\r', '\t']) {
        text.replace(['\r', '\t'], " ").into()
    } else {
        text
    };
    Prose {
        text,
        highlights: vec![],
        laid: Rc::default(),
    }
}

impl Prose {
    /// Its lines, to ask where things are once it's drawn.
    pub fn layout(&self) -> ProseLayout {
        ProseLayout(self.laid.clone())
    }

    /// Highlights by byte range, in order and not overlapping, as `StyledText::with_highlights`.
    pub fn with_highlights(
        mut self,
        highlights: impl IntoIterator<Item = (Range<usize>, HighlightStyle)>,
    ) -> Self {
        self.highlights = highlights.into_iter().collect();
        self
    }
}

/// The lines `text` is wrapped into at `width`, as byte ranges (the space or line break at each
/// break left out). `x(i)` is how far along the unwrapped line byte `i` starts. Lines break at
/// line breaks and, to fit, at spaces; a word wider than the line is broken where it reaches the
/// edge.
pub fn wrap(text: &str, width: f32, x: impl Fn(usize) -> f32) -> Vec<Range<usize>> {
    wrap_indented(text, width, width, x)
}

/// As `wrap`, the first line `first` wide and the others `width`, as a paragraph whose first line
/// is indented.
pub fn wrap_indented(
    text: &str,
    first: f32,
    width: f32,
    x: impl Fn(usize) -> f32,
) -> Vec<Range<usize>> {
    let mut lines: Vec<Range<usize>> = vec![];
    let mut start = 0;
    let mut space: Option<usize> = None;
    for (i, c) in text.char_indices() {
        if c == ' ' {
            space = Some(i);
            continue;
        }
        if c == '\n' {
            lines.push(start..i);
            start = i + 1;
            space = None;
            continue;
        }
        let end = i + c.len_utf8();
        while x(end) - x(start) > if lines.is_empty() { first } else { width } && i > start {
            match space.take().filter(|s| *s >= start) {
                Some(s) => {
                    lines.push(start..s);
                    start = s + 1;
                }
                None => {
                    lines.push(start..i);
                    start = i;
                }
            }
        }
    }
    if start < text.len() || lines.is_empty() {
        lines.push(start..text.len());
    }
    lines
}

/// The runs of `runs` (covering the whole text) that fall in `r`, cut to it.
pub fn runs_in(runs: &[TextRun], r: &Range<usize>) -> Vec<TextRun> {
    let mut out = vec![];
    let mut at = 0;
    for run in runs {
        let (s, e) = (at.max(r.start), (at + run.len).min(r.end));
        if s < e {
            out.push(TextRun {
                len: e - s,
                ..run.clone()
            });
        }
        at += run.len;
    }
    out
}

/// Where each byte of a shaped line starts: (glyph's byte, its x), in order.
pub fn starts(line: &ShapedLine) -> Vec<(usize, f32)> {
    let mut out: Vec<(usize, f32)> = line
        .runs
        .iter()
        .flat_map(|r| r.glyphs.iter())
        .map(|g| (g.index, f32::from(g.position.x)))
        .collect();
    out.sort_by_key(|g| g.0);
    out
}

impl Element for Prose {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        _: &mut App,
    ) -> (LayoutId, ()) {
        let style = window.text_style();
        let font_size = style.font_size.to_pixels(window.rem_size());
        let line_height = style
            .line_height
            .to_pixels(font_size.into(), window.rem_size());
        // The runs, as StyledText makes them from its highlights.
        let mut runs = vec![];
        let mut at = 0;
        for (r, h) in &self.highlights {
            if at < r.start {
                runs.push(style.to_run(r.start - at));
            }
            runs.push(style.clone().highlight(*h).to_run(r.len()));
            at = r.end;
        }
        if at < self.text.len() {
            runs.push(style.to_run(self.text.len() - at));
        }
        let (text, laid) = (self.text.clone(), self.laid.clone());
        let id =
            window.request_measured_layout(Default::default(), move |known, space, window, _| {
                let width = known.width.or(match space.width {
                    AvailableSpace::Definite(w) => Some(w),
                    _ => None,
                });
                if let Some(l) = laid.borrow_mut().as_mut().filter(|l| l.width == width) {
                    l.bounds = None;
                    return l.size;
                }
                let ts = window.text_system();
                // Shaped as one line to measure; a line break is a space there (same length).
                let flat: SharedString = if text.contains('\n') {
                    text.replace('\n', " ").into()
                } else {
                    text.clone()
                };
                let whole = ts.shape_line(flat, font_size, &runs, None);
                let ranges = match width {
                    Some(w) => {
                        let starts = starts(&whole);
                        let full = f32::from(whole.width);
                        let x = |i: usize| {
                            let k = starts.partition_point(|g| g.0 < i);
                            starts.get(k).map_or(full, |g| g.1)
                        };
                        wrap(&text, f32::from(w), x)
                    }
                    None => wrap(&text, f32::INFINITY, |_| 0.),
                };
                let lines: Vec<ShapedLine> = if ranges.len() == 1 && ranges[0] == (0..text.len()) {
                    vec![whole]
                } else {
                    ranges
                        .iter()
                        .map(|r| {
                            let line = SharedString::from(text[r.clone()].to_string());
                            ts.shape_line(line, font_size, &runs_in(&runs, r), None)
                        })
                        .collect()
                };
                let size = Size {
                    width: lines
                        .iter()
                        .map(|l| l.width)
                        .fold(px(0.), Pixels::max)
                        .ceil(),
                    height: line_height * lines.len() as f32,
                };
                *laid.borrow_mut() = Some(Laid {
                    width,
                    lines,
                    starts: ranges.iter().map(|r| r.start).collect(),
                    len: text.len(),
                    line_height,
                    size,
                    bounds: None,
                });
                size
            });
        (id, ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        _: &mut Window,
        _: &mut App,
    ) {
        if let Some(l) = self.laid.borrow_mut().as_mut() {
            l.bounds = Some(bounds);
        }
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let laid = self.laid.borrow();
        let Some(laid) = laid.as_ref() else {
            return;
        };
        let mut origin = bounds.origin;
        for line in &laid.lines {
            let _ = line.paint_background(
                origin,
                laid.line_height,
                gpui::TextAlign::Left,
                None,
                window,
                cx,
            );
            let _ = line.paint(
                origin,
                laid.line_height,
                gpui::TextAlign::Left,
                None,
                window,
                cx,
            );
            origin.y += laid.line_height;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every character one unit wide.
    fn by_chars(text: &str, width: f32) -> Vec<&str> {
        let x = |i: usize| text[..i].chars().count() as f32;
        wrap(text, width, x).into_iter().map(|r| &text[r]).collect()
    }

    #[test]
    fn lines_break_between_words_only() {
        // GPUI would break before "ệ" or "’"; these lines break only at spaces.
        assert_eq!(
            by_chars("Tiếng Việt don’t ngắt giữa từ", 11.),
            ["Tiếng Việt", "don’t ngắt", "giữa từ"]
        );
        assert_eq!(by_chars("short", 20.), ["short"]);
        assert_eq!(by_chars("", 20.), [""]);
        // A no-break space keeps its words together.
        assert_eq!(by_chars("a b\u{a0}c", 3.), ["a", "b\u{a0}c"]);
        // A line break always starts a new line, as in preformatted text.
        assert_eq!(by_chars("a  b\nc\n\nd", 20.), ["a  b", "c", "", "d"]);
    }

    #[test]
    fn a_first_line_has_its_own_width() {
        let text = "aa bb cc dd";
        let x = |i: usize| i as f32;
        let lines: Vec<&str> = wrap_indented(text, 2., 5., x)
            .into_iter()
            .map(|r| &text[r])
            .collect();
        assert_eq!(lines, ["aa", "bb cc", "dd"]);
    }

    #[test]
    fn a_word_wider_than_the_line_breaks_at_the_edge() {
        assert_eq!(by_chars("ab cdefghij k", 4.), ["ab", "cdef", "ghij", "k"]);
    }

    #[test]
    fn highlights_are_cut_to_each_line() {
        let run = |len| TextRun {
            len,
            font: gpui::font("Helvetica"),
            color: gpui::black(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let runs = [run(3), run(4), run(5)];
        let lens = |r| runs_in(&runs, &r).iter().map(|r| r.len).collect::<Vec<_>>();
        assert_eq!(lens(0..12), [3, 4, 5]);
        assert_eq!(lens(2..8), [1, 4, 1]);
        assert_eq!(lens(4..6), [2]);
    }
}
