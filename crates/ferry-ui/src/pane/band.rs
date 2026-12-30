//! Selecting with the mouse: a drag that starts off an item's name (or between tiles) draws a
//! rectangle, and the items it touches are selected. ⇧ adds them to what was selected before,
//! ⌘ (Ctrl elsewhere) flips them; a plain click on empty space selects nothing.

use super::*;
use gpui::{Bounds, DragMoveEvent, MouseUpEvent};

/// What a drag that selects carries: which pane it's in, as each pane hears every such drag.
pub(super) struct BandDrag(pub gpui::EntityId);

/// The rectangle being drawn, in the list's own coordinates (from the top of its first row, so
/// it stays put as the list scrolls), and what was selected when it began.
pub(super) struct Band {
    from: Point<Pixels>,
    to: Point<Pixels>,
    base: BTreeSet<usize>,
}

/// The items a rectangle from `a` to `b` touches, in a list of rows `row_h` high: the rows
/// between them, whatever the sideways position.
pub(super) fn rows_hit(a: f32, b: f32, row_h: f32, n: usize) -> std::ops::Range<usize> {
    let (top, bottom) = (a.min(b).max(0.), a.max(b).max(0.));
    let first = (top / row_h).floor() as usize;
    let last = (bottom / row_h).floor() as usize + 1;
    first.min(n)..last.min(n)
}

/// The tiles a rectangle touches, `per` in a row, each `w` by `h`.
pub(super) fn tiles_hit(
    a: Point<f32>,
    b: Point<f32>,
    (w, h): (f32, f32),
    per: usize,
    n: usize,
) -> Vec<usize> {
    let (left, right) = (a.x.min(b.x).max(0.), a.x.max(b.x).max(0.));
    let first_col = (left / w).floor() as usize;
    if first_col >= per {
        return vec![];
    }
    let last_col = ((right / w).floor() as usize).min(per - 1);
    let rows = rows_hit(a.y, b.y, h, n.div_ceil(per));
    rows.flat_map(|r| (first_col..=last_col).map(move |c| r * per + c))
        .filter(|&i| i < n)
        .collect()
}

impl Pane {
    /// Whether the folder shown can be selected by drawing a rectangle over it.
    pub(super) fn bands(&self) -> bool {
        matches!(self.view, View::List | View::Thumbs | View::Columns) && !self.entries.is_empty()
    }

    /// Where the list's content starts on screen: its bounds, moved by how far it's scrolled.
    fn content_origin(&self) -> (Bounds<Pixels>, Point<Pixels>) {
        let s = self.scroll.0.borrow();
        let bounds = s.base_handle.bounds();
        (bounds, bounds.origin + s.base_handle.offset())
    }

    /// The mouse went down in the list: where, in case a rectangle starts from there.
    pub(super) fn press(&mut self, ev: &MouseDownEvent, cx: &mut Context<Self>) {
        cx.emit(PaneEvent::Activated);
        let (_, origin) = self.content_origin();
        self.pressed = Some((ev.position - origin, ev.modifiers));
        self.band = None;
    }

    /// The items under `a`..`b` (the list's coordinates).
    fn hit(&self, a: Point<Pixels>, b: Point<Pixels>) -> Vec<usize> {
        let f = |p: Point<Pixels>| gpui::point(f32::from(p.x), f32::from(p.y));
        if let Some(slots) = self.tile_slots() {
            return super::view::thumbs::slots_hit(
                &slots,
                f(a),
                f(b),
                (self.tile_cell(), super::view::thumbs::unit()),
                self.per_row(),
            );
        }
        if self.view == View::Thumbs {
            return tiles_hit(
                f(a),
                f(b),
                (self.tile_cell(), TILE_STEP),
                self.per_row(),
                self.entries.len(),
            );
        }
        rows_hit(f(a).y, f(b).y, row_h(), self.rows.len())
            .filter_map(|r| match self.rows.get(r) {
                Some(Row::Item(j)) => Some(*j),
                _ => None,
            })
            .collect()
    }

    /// The rectangle follows the mouse, selecting what it touches; past the list's top or
    /// bottom edge the list scrolls along.
    pub(super) fn band_moved(&mut self, ev: &DragMoveEvent<BandDrag>, cx: &mut Context<Self>) {
        let Some((from, mods)) = self.pressed else {
            return;
        };
        if ev.drag(cx).0 != cx.entity_id() {
            return;
        }
        let pos = ev.event.position;
        {
            let s = self.scroll.0.borrow();
            let h = &s.base_handle;
            let (b, mut at) = (h.bounds(), h.offset());
            let max = h.max_offset().y;
            if pos.y < b.top() {
                at.y = (at.y + (b.top() - pos.y) * 0.5).min(px(0.));
            } else if pos.y > b.bottom() {
                at.y = (at.y - (pos.y - b.bottom()) * 0.5).max(-max);
            }
            if at != h.offset() {
                h.set_offset(at);
            }
        }
        let (_, origin) = self.content_origin();
        let to = pos - origin;
        let base = match self.band.take() {
            Some(b) => b.base,
            None => self.selected.clone(),
        };
        let hit = self.hit(from, to);
        self.joined = None;
        self.selected = if mods.shift {
            base.iter().copied().chain(hit.iter().copied()).collect()
        } else if mods.secondary(cx) {
            let hit: BTreeSet<usize> = hit.iter().copied().collect();
            base.symmetric_difference(&hit).copied().collect()
        } else {
            hit.iter().copied().collect()
        };
        if let (Some(&a), Some(&b)) = (hit.first(), hit.last()) {
            (self.anchor, self.cursor) = (Some(a), Some(b));
        } else if self.selected.is_empty() {
            self.anchor = None;
        }
        self.band = Some(Band { from, to, base });
        cx.notify();
    }

    /// The mouse came up: the rectangle is put away, or a plain click on nothing selects nothing.
    pub(super) fn band_end(&mut self, _: &MouseUpEvent, cx: &mut Context<Self>) {
        let pressed = self.pressed.take();
        if self.band.take().is_some() {
            self.show_preview(cx);
            cx.notify();
            return;
        }
        let Some((at, mods)) = pressed else {
            return;
        };
        if !mods.shift && !mods.secondary(cx) && self.bands() && self.on_nothing(at) {
            self.pick_none();
            self.show_preview(cx);
            cx.notify();
        }
    }

    /// Whether `at` (the list's coordinates) is past every item: below the last row, or beside
    /// or below the tiles. A group's heading is something.
    fn on_nothing(&self, at: Point<Pixels>) -> bool {
        if self.view == View::Thumbs {
            return self.hit(at, at).is_empty();
        }
        let y = f32::from(at.y);
        y < 0. || rows_hit(y, y, row_h(), self.rows.len()).is_empty()
    }

    /// Whether a click on an item is the end of a rectangle, and so not a click.
    pub(super) fn banding(&self) -> bool {
        self.band.is_some()
    }

    /// The rectangle drawn over the list, placed as it's scrolled now.
    pub(super) fn band_box(&self, t: Theme) -> Option<gpui::Div> {
        let b = self.band.as_ref()?;
        let (bounds, origin) = self.content_origin();
        let shift = origin - bounds.origin;
        let (a, z) = (b.from + shift, b.to + shift);
        let tint = |alpha| gpui::Rgba {
            a: alpha,
            ..t.accent
        };
        let left = a.x.min(z.x);
        let top = a.y.min(z.y);
        Some(
            div()
                .absolute()
                .left(left)
                .top(top)
                .w((a.x - z.x).abs())
                .h((a.y - z.y).abs())
                .bg(tint(0.15))
                .border_1()
                .border_color(tint(0.6)),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_touched_either_way_down() {
        assert_eq!(rows_hit(5., 25., 10., 10), 0..3);
        assert_eq!(rows_hit(25., 5., 10., 10), 0..3);
        // Past the end, or above the first row.
        assert_eq!(rows_hit(85., 300., 10., 10), 8..10);
        assert_eq!(rows_hit(-40., 5., 10., 10), 0..1);
        assert_eq!(rows_hit(200., 300., 10., 10), 10..10);
    }

    #[test]
    fn tiles_touched_in_their_rows_and_columns() {
        let p = |x, y| gpui::point(x, y);
        // Three in a row, seven in all: the second and third of the first two rows.
        assert_eq!(
            tiles_hit(p(15., 5.), p(25., 15.), (10., 10.), 3, 7),
            vec![1, 2, 4, 5]
        );
        // Right of the last column: nothing.
        assert!(tiles_hit(p(35., 0.), p(50., 30.), (10., 10.), 3, 7).is_empty());
        // The last row has one tile.
        assert_eq!(
            tiles_hit(p(0., 25.), p(29., 25.), (10., 10.), 3, 7),
            vec![6]
        );
    }
}
