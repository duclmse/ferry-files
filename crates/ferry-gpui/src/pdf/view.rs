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
        let shown: Vec<[f32; 2]> = (0..self.sizes.len()).map(|i| self.shown(i)).collect();
        let widest = shown.iter().map(|s| s[0]).fold(1.0, f32::max);
        let tallest = shown.iter().map(|s| s[1]).fold(1.0, f32::max);
        match self.zoom {
            Zoom::Width => ((w - 2.0 * GAP) / widest).max(0.05),
            Zoom::Page => ((w - 2.0 * GAP) / widest)
                .min((h - 2.0 * GAP) / tallest)
                .max(0.05),
            Zoom::Scale(s) => s,
        }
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
    pub(super) fn redraw(&mut self, cx: &mut Context<Self>) {
        let top = self.list.logical_scroll_top();
        self.redraws += 1;
        for (_, (_, img)) in self.pages.drain() {
            cx.drop_image(img, None);
        }
        self.wanted.clear();
        self.failed.clear();
        self.list.reset(self.sizes.len());
        self.list.scroll_to(top);
    }

    pub(super) fn turn(&mut self, by: u8, cx: &mut Context<Self>) {
        self.turns = (self.turns + by) % 4;
        self.redraw(cx);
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
