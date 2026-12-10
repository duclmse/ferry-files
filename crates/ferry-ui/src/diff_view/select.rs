//! Selecting the changes' text with the mouse: a drag over the lines selects from one place to
//! another (⇧-click stretches it), ⌘C copies it as the lines' own text (tabs and all), ⌘A
//! selects every line. Side by side, a selection stays on the side it started on.

use super::*;
use gpui::{ClipboardItem, Pixels, Point};
use std::cell::RefCell;

gpui::actions!(diff_view, [CopyDiff, SelectAllDiff]);

pub fn bind_keys(cx: &mut App) {
    // Not in the find field, which copies its own.
    let at = Some("DiffView && !TextField");
    cx.bind_keys([
        gpui::KeyBinding::new("secondary-c", CopyDiff, at),
        gpui::KeyBinding::new("secondary-a", SelectAllDiff, at),
    ]);
}

/// A side of a row: 0 the only one (unified) or the old side, 1 the new side.
pub(super) type SideNo = u8;

/// A place in the text: an item of the list and a byte of its line's own text.
pub(super) type At = (usize, usize);

/// Where each line drawn is on screen and how its text is laid out, by item and side (those
/// drawn last frame); and the text it shows (tabs as spaces), to find bytes from the mouse.
pub(super) type Spots =
    Rc<RefCell<HashMap<(usize, SideNo), (gpui::Bounds<Pixels>, gpui::TextLayout)>>>;

#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) struct Sel {
    pub side: SideNo,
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

    /// The part of item `i`'s line on `side` (`len` bytes) that's selected.
    pub fn range(&self, i: usize, side: SideNo, len: usize) -> Option<Range<usize>> {
        if side != self.side {
            return None;
        }
        let (a, b) = self.ordered();
        if i < a.0 || i > b.0 {
            return None;
        }
        let from = if i == a.0 { a.1.min(len) } else { 0 };
        let to = if i == b.0 { b.1.min(len) } else { len };
        (from < to).then_some(from..to)
    }
}

/// The byte of `text` that byte `shown` of it drawn (each tab as four spaces) stands for.
pub(super) fn undetab(text: &str, shown: usize) -> usize {
    let mut at = 0;
    for (i, c) in text.char_indices() {
        let w = if c == '\t' { 4 } else { c.len_utf8() };
        if at + w > shown {
            return i;
        }
        at += w;
    }
    text.len()
}

impl DiffView {
    /// Item `i`'s line on `side`: its own text, when it has one to select.
    pub(super) fn line_text(&self, i: usize, side: SideNo) -> Option<&str> {
        let line = |f: usize, r: usize| match self.doc.files.get(f)?.rows.get(r)? {
            Row::Line { text, .. } => Some(text.as_str()),
            _ => None,
        };
        match *self.items.get(i)? {
            Item::Intro(n) => self.doc.intro.get(n).map(String::as_str),
            Item::Row(f, r) => line(f, r),
            Item::Side(f, Side::Pair(l, r)) => line(f, if side == 0 { l? } else { r? }),
            _ => None,
        }
    }

    /// The place in the text at `pos`: on a line exactly there, or (`near`) on the closest line
    /// of `side`.
    fn at_point(&self, pos: Point<Pixels>, near: Option<SideNo>) -> Option<(At, SideNo)> {
        let spots = self.spots.borrow();
        let mut best: Option<(f32, (usize, SideNo))> = None;
        for (&(i, side), (b, _)) in spots.iter() {
            if b.contains(&pos) {
                best = Some((0., (i, side)));
                break;
            }
            if near != Some(side) {
                continue;
            }
            let d = if pos.y < b.top() {
                f32::from(b.top() - pos.y)
            } else {
                f32::from((pos.y - b.bottom()).max(Pixels::ZERO))
            };
            if best.is_none_or(|(bd, _)| d < bd) {
                best = Some((d, (i, side)));
            }
        }
        let (_, (i, side)) = best?;
        let (b, layout) = spots.get(&(i, side))?;
        // Left of the text: its start; right of it: its end.
        let shown = if pos.x < b.left() {
            0
        } else {
            match layout.index_for_position(pos) {
                Ok(k) | Err(k) => k,
            }
        };
        let text = self.line_text(i, side).unwrap_or("");
        let shown = if pos.x > b.right() { usize::MAX } else { shown };
        Some(((i, undetab(text, shown).min(text.len())), side))
    }

    pub(super) fn press(&mut self, pos: Point<Pixels>, shift: bool, cx: &mut Context<Self>) {
        let side = self.sel.map(|s| s.side);
        let hit = self.at_point(pos, if shift { side } else { None });
        self.sel = match (shift, self.sel, hit) {
            (true, Some(s), Some((at, side))) if side == s.side => Some(Sel { focus: at, ..s }),
            (_, _, hit) => hit.map(|(at, side)| Sel {
                side,
                anchor: at,
                focus: at,
            }),
        };
        self.selecting = hit.is_some();
        cx.notify();
    }

    pub(super) fn drag(&mut self, pos: Point<Pixels>, cx: &mut Context<Self>) {
        if !self.selecting {
            return;
        }
        let Some(sel) = self.sel else { return };
        if let Some((at, side)) = self.at_point(pos, Some(sel.side)) {
            if side == sel.side && sel.focus != at {
                self.sel = Some(Sel { focus: at, ..sel });
                cx.notify();
            }
        }
    }

    pub(super) fn release(&mut self, cx: &mut Context<Self>) {
        if !std::mem::take(&mut self.selecting) {
            return;
        }
        if self.sel.is_some_and(|s| s.is_empty()) {
            self.sel = None;
        }
        cx.notify();
    }

    /// The text selected, a line a line.
    pub(super) fn selected(&self) -> Option<String> {
        let sel = self.sel.filter(|s| !s.is_empty())?;
        let (a, b) = sel.ordered();
        let mut out: Vec<&str> = vec![];
        for i in a.0..=b.0 {
            let Some(text) = self.line_text(i, sel.side) else {
                continue;
            };
            out.push(
                sel.range(i, sel.side, text.len())
                    .and_then(|r| text.get(r))
                    .unwrap_or(""),
            );
        }
        Some(out.join("\n"))
    }

    pub(super) fn copy(&mut self, _: &CopyDiff, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = self.selected() {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    pub(super) fn select_all(&mut self, _: &SelectAllDiff, _: &mut Window, cx: &mut Context<Self>) {
        // Side by side, the new side (or the one already being selected on).
        let side = self.sel.map_or(u8::from(self.split), |s| s.side);
        let last = (0..self.items.len())
            .rev()
            .find_map(|i| self.line_text(i, side).map(|t| (i, t.len())));
        if let Some(end) = last {
            self.sel = Some(Sel {
                side,
                anchor: (0, 0),
                focus: end,
            });
            cx.notify();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tabs_drawn_as_spaces_map_back() {
        assert_eq!(undetab("a\tb", 0), 0);
        assert_eq!(undetab("a\tb", 1), 1);
        assert_eq!(undetab("a\tb", 3), 1);
        assert_eq!(undetab("a\tb", 5), 2);
        assert_eq!(undetab("a\tb", 99), 3);
        let s = Sel {
            side: 0,
            anchor: (4, 2),
            focus: (2, 1),
        };
        assert_eq!(s.range(2, 0, 5), Some(1..5));
        assert_eq!(s.range(3, 0, 5), Some(0..5));
        assert_eq!(s.range(4, 0, 5), Some(0..2));
        assert_eq!(s.range(3, 1, 5), None);
    }
}
