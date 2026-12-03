//! Where the reader is: zoom, turning the pages, going to a page, and night.

use super::*;

impl PdfView {
    /// Page `i`'s width and height in points as shown: swapped when turned on its side.
    pub(super) fn shown(&self, i: usize) -> [f32; 2] {
        let [w, h] = self.sizes[i];
        if self.turns % 2 == 1 {
            [h, w]
        } else {
            [w, h]
        }
    }

    /// Pixels a point, for the zoom and the reader's size.
    pub(super) fn scale(&self) -> f32 {
        let (w, h) = self.area.get();
        // The widest and tallest page only change with the turns: kept, not found per call.
        let (widest, tallest) = match self.extent.get() {
            Some((t, wide, tall)) if t == self.turns => (wide, tall),
            _ => {
                let (wide, tall) = extent(&self.sizes, self.turns);
                self.extent.set(Some((self.turns, wide, tall)));
                (wide, tall)
            }
        };
        scale_for(self.zoom, (w, h), widest, tallest)
    }

    pub(super) fn set_zoom(&mut self, z: Zoom, cx: &mut Context<Self>) {
        // The reader stays on the page it was on.
        let top = self.list.logical_scroll_top();
        self.zoom = z;
        self.failed.clear();
        self.list.reset(self.sizes.len());
        self.list.scroll_to(top);
        cx.notify();
    }

    pub(super) fn zoom_by(&mut self, by: f32, cx: &mut Context<Self>) {
        let s = (self.scale() * by).clamp(0.1, 8.0);
        self.set_zoom(Zoom::Scale(s), cx);
    }

    /// The page shown at the top, from 1.
    pub(super) fn page_now(&self) -> usize {
        self.list.logical_scroll_top().item_ix + 1
    }

    pub(super) fn go_page(&mut self, n: usize, cx: &mut Context<Self>) {
        self.list.scroll_to(ListOffset {
            item_ix: n.saturating_sub(1).min(self.sizes.len().saturating_sub(1)),
            offset_in_item: px(0.),
        });
        cx.notify();
    }

    /// Lets go of every page drawn, to be drawn again (turned, or night turned on or off), on
    /// the page the reader was on.
    pub(super) fn redraw(&mut self) {
        let top = self.list.logical_scroll_top();
        self.redraws += 1;
        self.doomed
            .extend(self.pages.drain().map(|(_, (_, img))| img));
        self.wanted.clear();
        self.failed.clear();
        self.list.reset(self.sizes.len());
        self.list.scroll_to(top);
    }

    /// Hands over every page picture held, drawn or waiting to be freed, for the caller to free
    /// from the atlas when the reader is going away.
    pub fn take_images(&mut self) -> Vec<Arc<RenderImage>> {
        let mut out = std::mem::take(&mut self.doomed);
        out.extend(self.pages.drain().map(|(_, (_, img))| img));
        self.wanted.clear();
        out
    }

    pub(super) fn turn(&mut self, by: u8, cx: &mut Context<Self>) {
        self.turns = (self.turns + by) % 4;
        self.redraw();
        cx.notify();
    }

    pub(super) fn flip_night(&mut self, cx: &mut Context<Self>) {
        let mut p = crate::settings::prefs(cx);
        p.pdf_night = !p.pdf_night;
        cx.set_global(p);
        cx.emit(PdfPrefs);
        cx.notify();
    }
}

/// The widest and tallest page, in points, as shown turned `turns` quarter turns.
pub(super) fn extent(sizes: &[[f32; 2]], turns: u8) -> (f32, f32) {
    let side = turns % 2 == 1;
    sizes.iter().fold((1.0, 1.0), |(wide, tall), &[w, h]| {
        let (w, h) = if side { (h, w) } else { (w, h) };
        (wide.max(w), tall.max(h))
    })
}

/// Pixels a point for `zoom` in a reader `area` (width, height) wide, the widest and tallest page
/// being `widest` and `tallest` points.
pub(super) fn scale_for(zoom: Zoom, area: (f32, f32), widest: f32, tallest: f32) -> f32 {
    let (w, h) = area;
    match zoom {
        Zoom::Width => ((w - 2.0 * GAP) / widest).max(0.05),
        Zoom::Page => ((w - 2.0 * GAP) / widest)
            .min((h - 2.0 * GAP) / tallest)
            .max(0.05),
        Zoom::Scale(s) => s,
    }
}

/// Which drawn pages to let go of: those not in `visible`, furthest from `near` first, till what
/// is left is within `budget` bytes. `pages` gives each page and its bytes.
pub(super) fn to_let_go(
    pages: &[(usize, u64)],
    visible: &HashSet<usize>,
    near: usize,
    budget: u64,
) -> Vec<usize> {
    let mut total: u64 = pages.iter().map(|p| p.1).sum();
    let mut far: Vec<&(usize, u64)> = pages.iter().filter(|p| !visible.contains(&p.0)).collect();
    far.sort_by_key(|p| std::cmp::Reverse(p.0.abs_diff(near)));
    let mut out = vec![];
    for &(p, bytes) in far {
        if total <= budget {
            break;
        }
        total -= bytes;
        out.push(p);
    }
    out
}

/// A box on an unturned page (left, top, width, height, as fractions of it) where it is on the
/// page turned `turns` quarter turns to the right.
pub(super) fn turn_box([x, y, w, h]: [f32; 4], turns: u8) -> [f32; 4] {
    match turns % 4 {
        1 => [1.0 - y - h, x, h, w],
        2 => [1.0 - x - w, 1.0 - y - h, w, h],
        3 => [y, 1.0 - x - w, h, w],
        _ => [x, y, w, h],
    }
}

/// A point on the turned page (fractions of it) where it is on the unturned page.
pub(super) fn unturn_point(fx: f32, fy: f32, turns: u8) -> (f32, f32) {
    match turns % 4 {
        1 => (fy, 1.0 - fx),
        2 => (1.0 - fx, 1.0 - fy),
        3 => (1.0 - fy, fx),
        _ => (fx, fy),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_far_pages_go_first_and_those_in_view_stay() {
        let pages: Vec<(usize, u64)> = (0..6).map(|p| (p, 100)).collect();
        let visible: HashSet<usize> = [2, 3].into();
        // Room for three: the furthest from 3 go first (0, then 1 and 5), never 2 or 3.
        assert_eq!(to_let_go(&pages, &visible, 3, 300), vec![0, 1, 5]);
        assert_eq!(to_let_go(&pages, &visible, 3, 600), Vec::<usize>::new());
        // Over budget with all in view: nothing can go.
        let all: HashSet<usize> = (0..6).collect();
        assert!(to_let_go(&pages, &all, 3, 100).is_empty());
    }

    #[test]
    fn the_scale_follows_zoom_and_turns() {
        let sizes = [[100.0, 200.0], [300.0, 100.0]];
        assert_eq!(extent(&sizes, 0), (300.0, 200.0));
        assert_eq!(extent(&sizes, 1), (200.0, 300.0));
        let area = (316.0, 216.0);
        assert_eq!(scale_for(Zoom::Width, area, 300.0, 200.0), 1.0);
        assert_eq!(scale_for(Zoom::Page, area, 300.0, 400.0), 0.5);
        assert_eq!(scale_for(Zoom::Scale(2.0), area, 300.0, 200.0), 2.0);
    }

    #[test]
    fn boxes_and_clicks_turn_with_the_page() {
        let b = [0.1, 0.2, 0.3, 0.4];
        for t in 0..4u8 {
            let [x, y, w, h] = turn_box(b, t);
            // The box's middle, turned, comes back to the unturned middle.
            let (mx, my) = unturn_point(x + w / 2.0, y + h / 2.0, t);
            assert!(
                (mx - 0.25).abs() < 1e-5 && (my - 0.4).abs() < 1e-5,
                "turn {t}"
            );
        }
        assert_eq!(turn_box(b, 1), [1.0 - 0.2 - 0.4, 0.1, 0.4, 0.3]);
    }
}
