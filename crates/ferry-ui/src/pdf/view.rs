//! Where the reader is: laying the pages out, zoom, panning, turning the pages, going to a page,
//! night, and where the PDF is left.

use super::geom::{Fit, fit_scale, turn_point};
use super::places::{How, Place};
use super::*;
use std::time::Duration;

impl PdfView {
    /// Page `i`'s width and height in points as shown: swapped when turned on its side.
    pub(super) fn shown(&self, i: usize) -> [f32; 2] {
        let [w, h] = self.sizes[i];
        if self.turns % 2 == 1 { [h, w] } else { [w, h] }
    }

    /// The widest page in points as shown; only the turns change it, so it's kept.
    fn widest(&self) -> f32 {
        match self.widest.get() {
            Some((t, w)) if t == self.turns => w,
            _ => {
                let w = (0..self.sizes.len())
                    .map(|i| self.shown(i)[0])
                    .fold(1.0, f32::max);
                self.widest.set(Some((self.turns, w)));
                w
            }
        }
    }

    /// Pixels a point, for the zoom and the reader's size.
    pub(super) fn scale(&self) -> f32 {
        let area = self.area.get();
        match self.zoom {
            Zoom::Scale(s) => s.clamp(MIN_SCALE, MAX_SCALE),
            Zoom::Width => fit_scale(Fit::Width, area, self.widest(), [0.0, 0.0]),
            Zoom::Page => {
                let i = self.fit_ref.min(self.sizes.len().saturating_sub(1));
                let page = if self.sizes.is_empty() {
                    [1.0, 1.0]
                } else {
                    self.shown(i)
                };
                fit_scale(Fit::Page, area, self.widest(), page)
            }
        }
    }

    /// Lays the pages out for the zoom and the reader's size, and keeps the place at the middle of
    /// the reader through any change (zoom, turn, resize, restoring): done at every render, before
    /// the pages are made.
    pub(super) fn lay_out(&mut self, cx: &mut Context<Self>) {
        let area = self.area.get();
        if area.0 < 1.0 || area.1 < 1.0 || self.sizes.is_empty() {
            return;
        }
        let scale = self.scale();
        let key = (
            area.0.round() as i32,
            area.1.round() as i32,
            scale.to_bits(),
            self.turns,
        );
        if self.laid != Some(key) {
            self.layout = Layout::new(&self.sizes, self.turns, scale);
            self.laid = Some(key);
            self.list.reset(self.sizes.len());
            if let Some(a) = self.anchor {
                let (y, pan) = self.layout.place(a, area);
                self.pan = pan;
                self.set_y(y);
            } else {
                self.view_y = 0.0;
            }
            self.failed.clear();
            if self.look.is_some_and(|at| at.found) {
                // Not while drawing: it moves the pages.
                cx.spawn(async move |this, cx| {
                    let _ = this.update(cx, |this, cx| this.land(cx));
                })
                .detach();
            }
        } else {
            let top = self.list.logical_scroll_top();
            self.view_y = self.layout.y_of(top.item_ix, top.offset_in_item.into());
            self.pan = self.pan.clamp(0.0, self.layout.pan_max(area.0));
            self.anchor = Some(self.layout.anchor_at(self.view_y, self.pan, area));
        }
        self.top = self.list.logical_scroll_top().item_ix;
        // Moving until it has kept still for a moment: then the pages are drawn sharp and the
        // place is kept.
        let seen = (self.view_y.round() as i32, self.pan.round() as i32, key);
        if self.seen != Some(seen) {
            self.seen = Some(seen);
            self.moving = true;
            self.settle += 1;
            let stamp = self.settle;
            cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(SETTLE_MS))
                    .await;
                let _ = this.update(cx, |this, cx| {
                    if this.settle == stamp {
                        this.moving = false;
                        this.save_place();
                        cx.notify();
                    }
                });
            })
            .detach();
        }
    }

    /// Scrolls to `y` down the column (no render in between: what `lay_out` laid out is used).
    fn set_y(&mut self, y: f32) {
        let area = self.area.get();
        let y = y.clamp(0.0, (self.layout.total - area.1).max(0.0));
        let (ix, off) = self.layout.at_y(y);
        self.list.scroll_to(ListOffset {
            item_ix: ix,
            offset_in_item: px(off),
        });
        self.view_y = y;
    }

    pub(super) fn scroll_y_to(&mut self, y: f32, cx: &mut Context<Self>) {
        self.set_y(y);
        self.anchor = Some(
            self.layout
                .anchor_at(self.view_y, self.pan, self.area.get()),
        );
        cx.notify();
    }

    /// Scrolls so `a` is at the middle of the reader.
    pub(super) fn jump_to(&mut self, a: Anchor, cx: &mut Context<Self>) {
        let (y, pan) = self.layout.place(a, self.area.get());
        self.pan = pan;
        self.scroll_y_to(y, cx);
    }

    pub(super) fn pan_by(&mut self, dx: f32, cx: &mut Context<Self>) {
        let max = self.layout.pan_max(self.area.get().0);
        let pan = (self.pan + dx).clamp(0.0, max);
        if pan != self.pan {
            self.pan = pan;
            cx.notify();
        }
    }

    pub(super) fn scroll_line(&mut self, dx: f32, dy: f32, cx: &mut Context<Self>) {
        if dx != 0.0 {
            self.pan_by(dx, cx);
        }
        if dy != 0.0 {
            self.scroll_y_to(self.view_y + dy, cx);
        }
    }

    /// A screen down or up, keeping a little of the last.
    pub(super) fn scroll_page(&mut self, dir: f32, cx: &mut Context<Self>) {
        let h = self.area.get().1;
        self.scroll_y_to(self.view_y + dir * (h - 2.0 * LINE).max(h * 0.5), cx);
    }

    pub(super) fn scroll_to_end(&mut self, end: bool, cx: &mut Context<Self>) {
        let y = if end { self.layout.total } else { 0.0 };
        self.scroll_y_to(y, cx);
    }

    pub(super) fn set_zoom(&mut self, z: Zoom, cx: &mut Context<Self>) {
        // A whole page fit is for the page at the middle of the reader.
        if z == Zoom::Page {
            self.fit_ref = self
                .anchor
                .map_or(self.page_now() - 1, |a| a.page)
                .min(self.sizes.len().saturating_sub(1));
        }
        self.zoom = z;
        cx.notify();
    }

    pub(super) fn zoom_by(&mut self, by: f32, cx: &mut Context<Self>) {
        let s = (self.scale() * by).clamp(MIN_SCALE, MAX_SCALE);
        self.set_zoom(Zoom::Scale(s), cx);
    }

    /// The page shown at the top, from 1.
    pub(super) fn page_now(&self) -> usize {
        self.list.logical_scroll_top().item_ix + 1
    }

    pub(super) fn go_page(&mut self, n: usize, cx: &mut Context<Self>) {
        let i = n.saturating_sub(1).min(self.sizes.len().saturating_sub(1));
        self.scroll_y_to(self.layout.item_top(i), cx);
    }

    /// Lets go of every page drawn, to be drawn again (turned, or night turned on or off).
    pub(super) fn redraw(&mut self) {
        self.redraws += 1;
        self.doomed.extend(self.pages.drain().map(|(_, d)| d.img));
        self.doomed.extend(self.rough.drain().map(|(_, img)| img));
        self.doomed.extend(self.thumbs.take_images());
        self.wanted.clear();
        self.failed.clear();
    }

    /// Hands over every page picture held, drawn or waiting to be freed, for the caller to free
    /// from the atlas when the reader is going away.
    pub fn take_images(&mut self) -> Vec<Arc<RenderImage>> {
        let mut out = std::mem::take(&mut self.doomed);
        out.extend(self.pages.drain().map(|(_, d)| d.img));
        out.extend(self.rough.drain().map(|(_, img)| img));
        out.extend(self.thumbs.take_images());
        self.wanted.clear();
        out
    }

    pub(super) fn turn(&mut self, by: u8, cx: &mut Context<Self>) {
        let was = self.turns;
        self.turns = (self.turns + by) % 4;
        // The place at the middle goes round with the page.
        if let Some(a) = self.anchor {
            let (x, y) = unturn_point(a.across, a.down, was);
            let (across, down) = turn_point(x, y, self.turns);
            self.anchor = Some(Anchor { across, down, ..a });
        }
        self.redraw();
        cx.notify();
    }

    pub(super) fn flip_night(&mut self, cx: &mut Context<Self>) {
        let mut p = crate::settings::prefs(cx);
        p.pdf_night = !p.pdf_night;
        cx.set_global(p);
        cx.emit(PdfEvent::Prefs);
        cx.notify();
    }

    /// Goes back to where the PDF was left.
    pub(super) fn restore(&mut self, p: &Place) {
        self.turns = p.turns % 4;
        self.zoom = match p.how {
            How::Width => Zoom::Width,
            How::Page => Zoom::Page,
            How::Free => Zoom::Scale(p.zoom.clamp(MIN_SCALE, MAX_SCALE)),
        };
        self.fit_ref = p.page;
        self.anchor = Some(Anchor {
            page: p.page,
            down: p.down.clamp(0.0, 1.0),
            across: p.across.clamp(0.0, 1.0),
        });
    }

    /// Keeps where the reader is, once it has kept still. What the PDF opened at isn't kept (a PDF
    /// only looked at leaves no place): only a change from it is.
    pub(super) fn save_place(&mut self) {
        let Some(a) = self.anchor else {
            return;
        };
        let (how, zoom) = match self.zoom {
            Zoom::Width => (How::Width, 0.0),
            Zoom::Page => (How::Page, 0.0),
            Zoom::Scale(s) => (How::Free, s),
        };
        let now = Place {
            key: places::key(
                &self.src.key.src,
                &self.src.key.path,
                self.src.key.size,
                self.src.key.mtime,
            ),
            page: a.page,
            down: a.down,
            across: a.across,
            how,
            zoom,
            turns: self.turns,
        };
        if std::mem::take(&mut self.baseline) {
            if self.saved.is_none() {
                self.saved = Some(now);
            }
            return;
        }
        if self.saved.as_ref().is_some_and(|s| same_place(s, &now)) {
            return;
        }
        self.saved = Some(now.clone());
        std::thread::spawn(move || places::save(now));
    }
}

/// Whether two places are the same, to a hair.
pub(super) fn same_place(a: &Place, b: &Place) -> bool {
    a.key == b.key
        && a.page == b.page
        && a.how == b.how
        && a.turns == b.turns
        && (a.down - b.down).abs() < 0.002
        && (a.across - b.across).abs() < 0.002
        && (a.zoom - b.zoom).abs() < 0.001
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
