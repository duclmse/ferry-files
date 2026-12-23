//! Selecting the reading page's text with the mouse, as in the book's preview: dragging over
//! paragraphs (and headings) selects from one place to another, ⌘C copies it, ⌘A selects the
//! whole chapter. Pictures aren't selected. A click without a drag leaves a caret there, for
//! typing.

use super::{BookView, PICTURE};
use gpui::{Bounds, ClipboardItem, Context, Pixels, Point, SharedString};
use std::cell::RefCell;
use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;

/// A place in the chapter: a block and a byte in its words.
pub(super) type At = (usize, usize);

/// Where each block drawn is on screen, and its text's layout (those drawn last frame).
pub(super) type Spots = Rc<RefCell<HashMap<usize, (Bounds<Pixels>, super::ProseLayout)>>>;

/// The text selected: where the mouse went down, and where it is.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) struct Sel {
    pub anchor: At,
    pub focus: At,
}

impl Sel {
    fn ordered(&self) -> (At, At) {
        if self.anchor <= self.focus {
            (self.anchor, self.focus)
        } else {
            (self.focus, self.anchor)
        }
    }

    pub fn is_empty(&self) -> bool {
        self.anchor == self.focus
    }

    /// The part of block `b` (`len` bytes) that's selected.
    pub fn range(&self, b: usize, len: usize) -> Option<Range<usize>> {
        let (s, e) = self.ordered();
        if b < s.0 || b > e.0 {
            return None;
        }
        let from = if b == s.0 { s.1.min(len) } else { 0 };
        let to = if b == e.0 { e.1.min(len) } else { len };
        (from < to).then_some(from..to)
    }
}

/// The words between two places, each block on a line of its own; pictures left out.
pub(super) fn selected(text: &[(u8, SharedString)], sel: Sel) -> String {
    let (s, e) = sel.ordered();
    let mut out: Vec<&str> = vec![];
    for (b, (kind, words)) in text.iter().enumerate().take(e.0 + 1).skip(s.0) {
        if *kind == PICTURE {
            continue;
        }
        if let Some(r) = sel.range(b, words.len()) {
            out.push(words.get(r).unwrap_or(""));
        } else if b > s.0 && b < e.0 {
            out.push("");
        }
    }
    out.join("\n")
}

impl BookView {
    /// The place in the text at `pos`: exactly under it, or (`near`) in the closest block.
    fn at_point(&self, pos: Point<Pixels>, near: bool) -> Option<At> {
        let spots = self.spots.borrow();
        let mut best: Option<(f32, usize)> = None;
        for (&b, (r, _)) in spots.iter() {
            if r.contains(&pos) {
                best = Some((0., b));
                break;
            }
            let d = if pos.y < r.top() {
                f32::from(r.top() - pos.y)
            } else {
                f32::from((pos.y - r.bottom()).max(Pixels::ZERO))
            };
            if best.is_none_or(|(bd, _)| d < bd) {
                best = Some((d, b));
            }
        }
        let (d, b) = best?;
        if d > 0. && !near {
            return None;
        }
        let (_, layout) = spots.get(&b)?;
        Some(match layout.index_for_position(pos) {
            Ok(i) | Err(i) => (b, i),
        })
    }

    /// The block of words at `pos`, or the closest to it.
    pub(super) fn block_at(&self, pos: Point<Pixels>) -> Option<usize> {
        self.at_point(pos, true).map(|a| a.0)
    }

    pub(super) fn press(
        &mut self,
        pos: Point<Pixels>,
        shift: bool,
        clicks: usize,
        cx: &mut Context<Self>,
    ) {
        let at = self.at_point(pos, shift);
        // A double click selects the word there, a triple click its line.
        if let (false, 2.., Some((b, i))) = (shift, clicks, at) {
            let range = self
                .spots
                .borrow()
                .get(&b)
                .zip(self.text.get(b))
                .map(|((_, layout), (_, words))| layout.clicked(words, i, clicks));
            if let Some(r) = range {
                let (a, e) = ((b, r.start), (b, r.end));
                self.sel = Some(Sel {
                    anchor: a,
                    focus: e,
                });
                self.select_unit = Some((a, e, clicks));
                self.selecting = true;
                cx.notify();
                return;
            }
        }
        self.select_unit = None;
        self.sel = match (shift, self.sel, at) {
            // Shift-click stretches the selection there.
            (true, Some(s), Some(a)) => Some(Sel {
                anchor: s.anchor,
                focus: a,
            }),
            (_, _, at) => at.map(|a| Sel {
                anchor: a,
                focus: a,
            }),
        };
        self.selecting = at.is_some();
        cx.notify();
    }

    pub(super) fn drag(&mut self, pos: Point<Pixels>, cx: &mut Context<Self>) {
        if !self.selecting {
            return;
        }
        let at = self.at_point(pos, true);
        // After a double (triple) click: from the word (line) clicked to the one under the mouse.
        if let (Some((s, e, clicks)), Some(at)) = (self.select_unit, at) {
            let (ps, pe) = {
                let spots = self.spots.borrow();
                match (spots.get(&at.0), self.text.get(at.0)) {
                    (Some((_, layout)), Some((_, words))) => {
                        let r = layout.clicked(words, at.1, clicks);
                        ((at.0, r.start), (at.0, r.end))
                    }
                    _ => (at, at),
                }
            };
            let sel = if ps < s {
                Sel {
                    anchor: e,
                    focus: ps,
                }
            } else {
                Sel {
                    anchor: s,
                    focus: pe.max(e),
                }
            };
            if self.sel != Some(sel) {
                self.sel = Some(sel);
                cx.notify();
            }
            return;
        }
        if let (Some(sel), Some(at)) = (self.sel.as_mut(), at)
            && sel.focus != at
        {
            sel.focus = at;
            cx.notify();
        }
    }

    pub(super) fn release(&mut self, cx: &mut Context<Self>) {
        if !std::mem::take(&mut self.selecting) {
            return;
        }
        // An empty selection is the caret, for typing (`typing.rs`).
        cx.notify();
    }

    pub(super) fn copy(&mut self, cx: &mut Context<Self>) {
        if let Some(sel) = self.sel.filter(|s| !s.is_empty()) {
            cx.write_to_clipboard(ClipboardItem::new_string(selected(&self.text, sel)));
        }
    }

    pub(super) fn select_all(&mut self, cx: &mut Context<Self>) {
        let Some(last) = self.text.len().checked_sub(1) else {
            return;
        };
        self.sel = Some(Sel {
            anchor: (0, 0),
            focus: (last, self.text[last].1.len()),
        });
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_selection_copies_its_blocks_on_lines() {
        let text: Vec<(u8, SharedString)> = vec![
            (1, "Title".into()),
            (0, "One two".into()),
            (PICTURE, "img.png".into()),
            (0, "Three".into()),
        ];
        let s = Sel {
            anchor: (3, 2),
            focus: (0, 2),
        };
        assert_eq!(selected(&text, s), "tle\nOne two\nTh");
        assert_eq!(s.range(1, 7), Some(0..7));
        assert_eq!(s.range(3, 5), Some(0..2));
        assert!(
            Sel {
                anchor: (1, 1),
                focus: (1, 1)
            }
            .is_empty()
        );
    }
}
