//! Where the pages are, in plain numbers (no GPUI, so it's tested): the column of pages with
//! their gaps, the reader's place as an anchor (page, how far down it, how far across) that stays
//! put through zoom, turning and resizing, the piece of a big page to draw sharp, and the
//! fit scales.

use super::GAP;

/// A place in the PDF: the page (from 0) and where on it, as fractions of the page as shown
/// (turned): down from its top, across from its left.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Anchor {
    pub page: usize,
    pub down: f32,
    pub across: f32,
}

/// The pages laid down a column, each with half a gap above and below it. Sizes are pixels on
/// the screen as the pages are shown.
#[derive(Default)]
pub(super) struct Layout {
    /// Each page's item top, down the column.
    tops: Vec<f32>,
    widths: Vec<f32>,
    heights: Vec<f32>,
    /// The column's height.
    pub total: f32,
    widest: f32,
}

impl Layout {
    /// The layout of pages `sizes` (points, unturned) turned `turns` quarter turns, `scale`
    /// pixels a point.
    pub fn new(sizes: &[[f32; 2]], turns: u8, scale: f32) -> Layout {
        let side = turns % 2 == 1;
        let mut l = Layout::default();
        let mut y = 0.0;
        for &[w, h] in sizes {
            let (w, h) = if side { (h, w) } else { (w, h) };
            let (w, h) = (w * scale, h * scale);
            l.tops.push(y);
            l.widths.push(w);
            l.heights.push(h);
            l.widest = l.widest.max(w);
            y += h + GAP;
        }
        l.total = y;
        l
    }

    /// Where page `i`'s own box starts (below the half gap).
    pub fn page_top(&self, i: usize) -> f32 {
        self.tops.get(i).map_or(0.0, |t| t + GAP / 2.0)
    }

    /// Where page `i`'s item starts, gap included.
    pub fn item_top(&self, i: usize) -> f32 {
        self.tops.get(i).copied().unwrap_or(self.total)
    }

    /// The item at distance `y` down the column, and how far into it (clamped to the column).
    pub fn at_y(&self, y: f32) -> (usize, f32) {
        if self.tops.is_empty() {
            return (0, 0.0);
        }
        let y = y.clamp(0.0, self.total.max(0.0));
        let i = self
            .tops
            .partition_point(|t| *t <= y)
            .saturating_sub(1)
            .min(self.tops.len() - 1);
        (i, y - self.tops[i])
    }

    /// The distance down the column of `offset` into item `ix`.
    pub fn y_of(&self, ix: usize, offset: f32) -> f32 {
        self.item_top(ix) + offset
    }

    /// The column's width in a reader `area_w` wide: the widest page and its margins, or the
    /// reader if that's wider.
    pub fn col_w(&self, area_w: f32) -> f32 {
        (self.widest + 2.0 * GAP).max(area_w)
    }

    /// How far the column can be panned across.
    pub fn pan_max(&self, area_w: f32) -> f32 {
        (self.col_w(area_w) - area_w).max(0.0)
    }

    /// Where page `i` starts across the column (the pages sit in its middle).
    pub fn left(&self, i: usize, area_w: f32) -> f32 {
        (self.col_w(area_w) - self.widths.get(i).copied().unwrap_or(0.0)) / 2.0
    }

    /// The place at the middle of a reader `area` (width, height) whose column is panned `pan` and
    /// whose top is `y` down the column.
    pub fn anchor_at(&self, y: f32, pan: f32, area: (f32, f32)) -> Anchor {
        let (i, off) = self.at_y(y + area.1 / 2.0);
        let (w, h) = (self.widths.get(i), self.heights.get(i));
        let (Some(&w), Some(&h)) = (w, h) else {
            return Anchor {
                page: 0,
                down: 0.0,
                across: 0.5,
            };
        };
        Anchor {
            page: i,
            down: ((off - GAP / 2.0) / h.max(1.0)).clamp(0.0, 1.0),
            across: ((pan + area.0 / 2.0 - self.left(i, area.0)) / w.max(1.0)).clamp(0.0, 1.0),
        }
    }

    /// Where the reader's top is and how far it's panned for `a` to be at the middle of `area`.
    pub fn place(&self, a: Anchor, area: (f32, f32)) -> (f32, f32) {
        let i = a.page.min(self.tops.len().saturating_sub(1));
        let (w, h) = (
            self.widths.get(i).copied().unwrap_or(0.0),
            self.heights.get(i).copied().unwrap_or(0.0),
        );
        let y = self.page_top(i) + a.down * h - area.1 / 2.0;
        let pan = self.left(i, area.0) + a.across * w - area.0 / 2.0;
        (
            y.clamp(0.0, (self.total - area.1).max(0.0)),
            pan.clamp(0.0, self.pan_max(area.0)),
        )
    }

    /// The part of page `i` in a reader `area` (as `anchor_at`, with its top `y` down the column
    /// and `pan`), as fractions of the page shown (left, top, width, height); None when none of
    /// it shows.
    pub fn visible(&self, i: usize, y: f32, pan: f32, area: (f32, f32)) -> Option<[f32; 4]> {
        let (&w, &h) = (self.widths.get(i)?, self.heights.get(i)?);
        let (left, top) = (self.left(i, area.0) - pan, self.page_top(i) - y);
        let (x0, y0) = ((-left).max(0.0), (-top).max(0.0));
        let (x1, y1) = ((area.0 - left).min(w), (area.1 - top).min(h));
        (x1 > x0 && y1 > y0).then(|| {
            [
                x0 / w.max(1.0),
                y0 / h.max(1.0),
                (x1 - x0) / w.max(1.0),
                (y1 - y0) / h.max(1.0),
            ]
        })
    }
}

/// A point on the unturned page (fractions of it) where it is on the page turned `turns`.
pub(super) fn turn_point(x: f32, y: f32, turns: u8) -> (f32, f32) {
    let [a, b, ..] = super::view::turn_box([x, y, 0.0, 0.0], turns);
    (a, b)
}

/// A page whose drawing, whole, takes more pixels than this is drawn a piece at a time.
const WHOLE_MAX: f32 = 6.0e6;
/// The most pixels a piece may have.
const PIECE_MAX: f32 = 14.0e6;
/// How much more than what shows a piece takes in, on each side (a fraction of what shows), so a
/// small scroll doesn't need another piece.
const MARGIN: f32 = 0.2;

/// What a drawing of a page covers: drawn `w` × `h` pixels across the whole page, the piece
/// `rect` of it (left, top, width, height in those pixels), or all of it when None.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Shot {
    pub w: u32,
    pub h: u32,
    pub rect: Option<[u32; 4]>,
}

impl Shot {
    /// What to draw of a page that is `w` × `h` pixels in all, `view` (fractions of the unturned
    /// page) showing: all of it when that's few enough pixels, else a piece round `view`.
    pub fn of(w: u32, h: u32, view: [f32; 4]) -> Shot {
        let (wf, hf) = (w as f32, h as f32);
        if wf * hf <= WHOLE_MAX {
            return Shot { w, h, rect: None };
        }
        let piece = |m: f32| {
            let [x, y, vw, vh] = view;
            let x0 = (x - vw * m).max(0.0);
            let y0 = (y - vh * m).max(0.0);
            let x1 = (x + vw * (1.0 + m)).min(1.0);
            let y1 = (y + vh * (1.0 + m)).min(1.0);
            let r = [
                (x0 * wf).floor() as u32,
                (y0 * hf).floor() as u32,
                (((x1 - x0) * wf).ceil() as u32).max(1),
                (((y1 - y0) * hf).ceil() as u32).max(1),
            ];
            (r[2] as f32 * r[3] as f32 <= PIECE_MAX).then_some(r)
        };
        // Past the limit with the margin: just what shows.
        let rect = piece(MARGIN).or_else(|| piece(0.0));
        Shot {
            w,
            h,
            rect: rect.or(Some([0, 0, 1, 1])),
        }
    }

    /// Whether this drawing is as sharp as `want` asks for and covers what `view` shows.
    pub fn serves(&self, w: u32, view: [f32; 4]) -> bool {
        // Drawn at the width shown, give or take the rounding: a drawing stretched even a few
        // percent wider is blurred all over (the pages drawn in a narrower reader stayed so).
        if self.w.abs_diff(w) > 1 {
            return false;
        }
        let Some([rx, ry, rw, rh]) = self.rect else {
            return true;
        };
        let (wf, hf) = (self.w as f32, self.h as f32);
        let [x, y, vw, vh] = view;
        let slack = 1.0;
        x * wf >= rx as f32 - slack
            && y * hf >= ry as f32 - slack
            && (x + vw) * wf <= (rx + rw) as f32 + slack
            && (y + vh) * hf <= (ry + rh) as f32 + slack
    }

    /// Where the drawing is on the unturned page, as fractions (left, top, width, height).
    pub fn frac(&self) -> [f32; 4] {
        match self.rect {
            None => [0.0, 0.0, 1.0, 1.0],
            Some([x, y, w, h]) => {
                let (wf, hf) = (self.w.max(1) as f32, self.h.max(1) as f32);
                [x as f32 / wf, y as f32 / hf, w as f32 / wf, h as f32 / hf]
            }
        }
    }
}

/// Pixels a point for `zoom` in a reader `area` (width, height), the widest page being `widest`
/// points across and the page a whole-page fit is for `page` (width, height) points.
pub(super) fn fit_scale(fit: Fit, area: (f32, f32), widest: f32, page: [f32; 2]) -> f32 {
    let (w, h) = area;
    let by_width = (w - 2.0 * GAP) / widest.max(1.0);
    let s = match fit {
        Fit::Width => by_width,
        Fit::Page => by_width.min((h - 2.0 * GAP) / page[1].max(1.0)),
    };
    s.clamp(super::MIN_SCALE, super::MAX_SCALE)
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Fit {
    Width,
    Page,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pages() -> Layout {
        // Three pages 100 × 200 points at 1 pixel a point.
        Layout::new(&[[100.0, 200.0]; 3], 0, 1.0)
    }

    #[test]
    fn items_are_found_by_distance_and_back() {
        let l = pages();
        // Each item is the page and a gap: 208 pixels.
        assert_eq!(l.total, 624.0);
        assert_eq!(l.at_y(0.0), (0, 0.0));
        assert_eq!(l.at_y(210.0), (1, 2.0));
        assert_eq!(l.at_y(9999.0).0, 2);
        assert_eq!(l.y_of(1, 2.0), 210.0);
        assert_eq!(l.page_top(1), 212.0);
    }

    #[test]
    fn an_anchor_survives_a_zoom() {
        let area = (300.0, 400.0);
        let a = Anchor {
            page: 1,
            down: 0.25,
            across: 0.5,
        };
        for scale in [0.5, 1.0, 2.0, 3.0] {
            let l = Layout::new(&[[100.0, 200.0]; 3], 0, scale);
            let (y, pan) = l.place(a, area);
            let back = l.anchor_at(y, pan, area);
            // Unless the column's end or edge got in the way, it comes back to the same place.
            let (ymax, pmax) = ((l.total - area.1).max(0.0), l.pan_max(area.0));
            if y > 0.0 && y < ymax {
                assert!(
                    (back.down - a.down).abs() < 0.01 && back.page == 1,
                    "{scale}"
                );
            }
            if pan > 0.0 && pan < pmax {
                assert!((back.across - a.across).abs() < 0.01, "{scale}");
            }
        }
    }

    #[test]
    fn a_page_narrower_than_the_reader_is_centred_and_not_panned() {
        let l = pages();
        assert_eq!(l.pan_max(300.0), 0.0);
        assert_eq!(l.left(0, 300.0), 100.0);
        // Wider than the reader: the column can be panned by the difference.
        let big = Layout::new(&[[100.0, 200.0]], 0, 4.0);
        assert_eq!(big.pan_max(300.0), 400.0 + 16.0 - 300.0);
    }

    #[test]
    fn what_shows_of_a_page_is_a_fraction_of_it() {
        let l = pages();
        // The reader 300 × 100 at the column's top: half the first page's height is not in view.
        let v = l.visible(0, 0.0, 0.0, (300.0, 100.0)).unwrap();
        assert!((v[0] - 0.0).abs() < 1e-6 && (v[2] - 1.0).abs() < 1e-6);
        assert!((v[1] - 0.0).abs() < 1e-6 && (v[3] - 96.0 / 200.0).abs() < 1e-6);
        assert!(l.visible(2, 0.0, 0.0, (300.0, 100.0)).is_none());
    }

    #[test]
    fn turning_moves_a_point_with_its_page() {
        for t in 0..4u8 {
            let (x, y) = turn_point(0.2, 0.7, t);
            let (bx, by) = super::super::view::unturn_point(x, y, t);
            assert!((bx - 0.2).abs() < 1e-6 && (by - 0.7).abs() < 1e-6, "{t}");
        }
    }

    #[test]
    fn small_pages_draw_whole_and_big_ones_a_piece() {
        let whole = Shot::of(1000, 1400, [0.0, 0.0, 1.0, 0.3]);
        assert_eq!(whole.rect, None);
        // A page 20000 px across: only round what shows.
        let shot = Shot::of(20_000, 28_000, [0.4, 0.4, 0.1, 0.05]);
        let [x, y, w, h] = shot.rect.unwrap();
        assert!(w as f32 * h as f32 <= PIECE_MAX);
        assert!(x < 8000 && y < 11_200 && x + w > 8000 + 2000 - 1);
        assert!(shot.serves(20_000, [0.4, 0.4, 0.1, 0.05]));
        // Moved off the piece: not served; the width changed much: not served.
        assert!(!shot.serves(20_000, [0.8, 0.8, 0.1, 0.05]));
        assert!(!shot.serves(10_000, [0.4, 0.4, 0.1, 0.05]));
        // Shown a little wider than drawn: blurred, so not served either.
        assert!(!whole.serves(1040, [0.0, 0.0, 1.0, 0.3]));
        assert!(whole.serves(1001, [0.0, 0.0, 1.0, 0.3]));
        // Everything showing at once is drawn as small as what shows allows.
        let all = Shot::of(20_000, 28_000, [0.0, 0.0, 1.0, 1.0]);
        let [_, _, w, h] = all.rect.unwrap();
        assert!(w as f32 * h as f32 <= PIECE_MAX || (w, h) == (1, 1));
    }

    #[test]
    fn a_piece_clamps_to_the_page_and_is_found_as_fractions() {
        let s = Shot::of(20_000, 20_000, [0.9, 0.9, 0.1, 0.1]);
        let [x, y, w, h] = s.rect.unwrap();
        assert!(x + w <= 20_000 && y + h <= 20_000);
        let f = s.frac();
        assert!(f[0] + f[2] <= 1.0001 && f[1] + f[3] <= 1.0001);
        assert_eq!(Shot::of(100, 100, [0.0; 4]).frac(), [0.0, 0.0, 1.0, 1.0]);
    }

    #[test]
    fn fits_follow_the_reader_and_the_page() {
        let area = (316.0, 216.0);
        assert_eq!(fit_scale(Fit::Width, area, 300.0, [300.0, 400.0]), 1.0);
        // A page 400 high doesn't fit 216 at that scale.
        assert_eq!(fit_scale(Fit::Page, area, 300.0, [300.0, 400.0]), 0.5);
        // Never below the floor.
        assert_eq!(
            fit_scale(Fit::Width, area, 30_000.0, [1.0, 1.0]),
            super::super::MIN_SCALE
        );
    }
}
