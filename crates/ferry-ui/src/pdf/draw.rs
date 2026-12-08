//! Drawing the pages: asking for them (rough first, then sharp once the view keeps still, only
//! the piece in view for a page zoomed far in), keeping a screen's worth, and each page's
//! elements.

use super::geom::Shot;
use super::*;

/// A sharp drawing: what it covers, and the picture.
pub(super) struct Drawn {
    pub shot: Shot,
    pub img: Arc<RenderImage>,
}

/// What a drawing is.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Kind {
    /// The whole page, `ROUGH_PX` across: quick.
    Rough,
    Sharp(Shot),
}

impl Kind {
    fn sharp(&self) -> bool {
        matches!(self, Kind::Sharp(_))
    }
}

impl PdfView {
    /// Asks for page `i` drawn as `kind`, unless that is (or is being) drawn. Few drawings wait:
    /// the furthest from the reader are dropped.
    pub(super) fn want(&mut self, i: usize, kind: Kind, cx: &mut Context<Self>) {
        if self.failed.contains(&i) || self.drawing.get(&(i, kind.sharp())) == Some(&kind) {
            return;
        }
        match self
            .wanted
            .iter_mut()
            .find(|(p, k)| *p == i && k.sharp() == kind.sharp())
        {
            Some(entry) => entry.1 = kind,
            None => self.wanted.push((i, kind)),
        }
        let now = self.top;
        while self.wanted.len() > WAITING_MAX {
            let far = (0..self.wanted.len())
                .max_by_key(|&k| self.wanted[k].0.abs_diff(now))
                .unwrap_or(0);
            self.wanted.remove(far);
        }
        self.draw_next(cx);
    }

    /// Draws the next pages wanted, `AT_ONCE` at a time, on background threads: rough ones before
    /// sharp ones, then the nearest the reader.
    pub(super) fn draw_next(&mut self, cx: &mut Context<Self>) {
        while self.drawing.len() < AT_ONCE && !self.wanted.is_empty() {
            let now = self.top;
            // A page being drawn the same way waits for it: its newer wish is drawn after.
            let Some(at) = (0..self.wanted.len())
                .filter(|&k| {
                    let (i, kind) = self.wanted[k];
                    !self.drawing.contains_key(&(i, kind.sharp()))
                })
                .min_by_key(|&k| (self.wanted[k].1.sharp(), self.wanted[k].0.abs_diff(now)))
            else {
                break;
            };
            let (i, kind) = self.wanted.remove(at);
            let slot = (i, kind.sharp());
            self.drawing.insert(slot, kind);
            let src = self.src.clone();
            let (turns, night, redraws) = (self.turns, self.night, self.redraws);
            cx.spawn(async move |this, cx| {
                let drawn = cx
                    .background_executor()
                    .spawn(async move {
                        let doc = src.doc()?;
                        let px = match kind {
                            Kind::Rough => pdfium::render(&doc, i, ROUGH_PX, None)?,
                            Kind::Sharp(s) => pdfium::render(&doc, i, s.w, s.rect)?,
                        };
                        to_image(px, turns, night)
                    })
                    .await;
                let _ = this.update(cx, |this, cx| {
                    this.drawing.remove(&slot);
                    if this.redraws != redraws {
                        // Drawn turned or coloured as it no longer is.
                        if let Ok(img) = drawn {
                            cx.drop_image(img, None);
                        }
                        this.draw_next(cx);
                        return;
                    }
                    match drawn {
                        Ok(img) => {
                            match kind {
                                Kind::Rough => {
                                    if let Some(old) = this.rough.insert(i, img) {
                                        cx.drop_image(old, None);
                                    }
                                }
                                Kind::Sharp(shot) => {
                                    if let Some(old) = this.pages.insert(i, Drawn { shot, img }) {
                                        cx.drop_image(old.img, None);
                                    }
                                }
                            }
                            this.let_go(cx);
                        }
                        Err(e) => {
                            this.failed.insert(i);
                            this.error = Some(e);
                        }
                    }
                    this.draw_next(cx);
                    cx.notify();
                });
            })
            .detach();
        }
    }

    /// Lets go of the pages furthest from the reader once the sharp pages drawn take more than
    /// `KEPT_BYTES`: each is megabytes of pixels. Those in view stay. Rough ones far off go too.
    pub(super) fn let_go(&mut self, cx: &mut Context<Self>) {
        // Pages queued far from the reader are no use any more.
        let now = self.top;
        self.wanted.retain(|(p, _)| p.abs_diff(now) <= WANT_NEAR);
        let far: Vec<usize> = self
            .rough
            .keys()
            .copied()
            .filter(|p| p.abs_diff(now) > ROUGH_NEAR)
            .collect();
        for p in far {
            if let Some(img) = self.rough.remove(&p) {
                cx.drop_image(img, None);
            }
        }
        let sizes: Vec<(usize, u64)> = self
            .pages
            .iter()
            .map(|(p, d)| (*p, bytes_of(&d.img)))
            .collect();
        // The pages painted last time are those in view.
        let visible: HashSet<usize> = self.page_bounds.borrow().keys().copied().collect();
        for p in to_let_go(&sizes, &visible, now, KEPT_BYTES) {
            if let Some(d) = self.pages.remove(&p) {
                // From a callback: no window is being updated.
                cx.drop_image(d.img, None);
            }
        }
    }

    pub(super) fn page(
        &mut self,
        i: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let [pw, ph] = self.shown(i);
        let s = self.scale();
        let (w, h) = (pw * s, ph * s);
        let area = self.area.get();
        let left = self.layout.left(i, area.0) - self.pan;
        let turns = self.turns;
        if !self.rough.contains_key(&i) {
            self.want(i, Kind::Rough, cx);
        }
        if !self.moving {
            if let Some(v) = self.layout.visible(i, self.view_y, self.pan, area) {
                let view = turn_box(v, (4 - turns) % 4);
                // Pixels across the unturned page, and down it.
                let across = if turns % 2 == 1 { h } else { w };
                let dw = (across * window.scale_factor()).round().max(16.0) as u32;
                let [uw, uh] = self.sizes[i];
                let dh = (dw as f32 * uh / uw.max(1.0)).round().max(1.0) as u32;
                if !self.pages.get(&i).is_some_and(|d| d.shot.serves(dw, view)) {
                    self.want(i, Kind::Sharp(Shot::of(dw, dh, view)), cx);
                }
            }
        }
        self.want_marks(i, cx);
        self.want_links(i, cx);
        let selecting = self.all
            || self
                .sel
                .is_some_and(|(a, b)| (a.page.min(b.page)..=a.page.max(b.page)).contains(&i));
        if selecting {
            self.want_text(i, cx);
        }
        let current = self.current_on(i);
        let marks: Vec<(bool, Vec<[f32; 4]>)> = self
            .marks
            .get(&i)
            .map(|m| {
                m.iter()
                    .enumerate()
                    .map(|(j, boxes)| {
                        (
                            current == Some(j),
                            boxes.iter().map(|b| turn_box(*b, turns)).collect(),
                        )
                    })
                    .collect()
            })
            .unwrap_or_default();
        let chosen: Vec<[f32; 4]> = match (self.sel_on(i), self.texts.get(&i)) {
            (Some(r), Some(t)) => t.boxes(r).into_iter().map(|b| turn_box(b, turns)).collect(),
            _ => vec![],
        };
        let th = theme(cx);
        let chosen_bg = th.text_sel;
        let current_bg = gpui::Rgba {
            a: 0.6,
            ..th.accent
        };
        let paper = if self.night {
            gpui::black()
        } else {
            gpui::white()
        };
        let rough = self.rough.get(&i).cloned();
        let sharp = self.pages.get(&i).map(|d| (d.img.clone(), d.shot.frac()));
        let linked = self.hover.is_some();
        let place = |x: f32, y: f32, bw: f32, bh: f32| {
            div()
                .absolute()
                .left(px(x * w))
                .top(px(y * h))
                .w(px(bw * w))
                .h(px(bh * h))
        };
        div()
            .w_full()
            .h(px(h + GAP))
            .relative()
            .overflow_hidden()
            .child(
                div()
                    .id(("page", i))
                    .absolute()
                    .left(px(left))
                    .top(px(GAP / 2.0))
                    .w(px(w))
                    .h(px(h))
                    .bg(paper)
                    .shadow_sm()
                    .when_some(rough, |d, p| {
                        d.child(img(p).absolute().size_full().object_fit(ObjectFit::Fill))
                    })
                    .when_some(sharp, |d, (p, frac)| {
                        let [x, y, fw, fh] = turn_box(frac, turns);
                        d.child(
                            img(p)
                                .absolute()
                                .left(px(x * w))
                                .top(px(y * h))
                                .w(px(fw * w))
                                .h(px(fh * h))
                                .object_fit(ObjectFit::Fill),
                        )
                    })
                    .children(
                        marks
                            .into_iter()
                            .flat_map(|(is_current, boxes)| {
                                boxes
                                    .into_iter()
                                    .map(move |[x, y, mw, mh]| (is_current, [x, y, mw, mh]))
                            })
                            .map(|(is_current, [x, y, mw, mh])| {
                                place(x, y, mw, mh).bg(if is_current {
                                    current_bg
                                } else {
                                    gpui::rgba(0xffd40066)
                                })
                            }),
                    )
                    .children(
                        chosen
                            .into_iter()
                            .map(|[x, y, mw, mh]| place(x, y, mw, mh).bg(chosen_bg)),
                    )
                    .child({
                        // Where the page is on the screen, for where a click on it is.
                        let bounds = self.page_bounds.clone();
                        canvas(
                            move |b, _, _| {
                                bounds.borrow_mut().insert(i, b);
                            },
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .size_full()
                    })
                    .when(linked, |d| d.cursor_pointer())
                    .when(!linked, |d| d.cursor_text())
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, ev: &gpui::MouseDownEvent, window, cx| {
                            window.focus(&this.focus);
                            this.menu = None;
                            this.want_text(i, cx);
                            this.dragging = true;
                            this.all = false;
                            this.unit = match ev.click_count {
                                0 | 1 => Unit::Char,
                                2 => Unit::Word,
                                _ => Unit::Line,
                            };
                            this.sel = this.spot_at(ev.position).map(|s| (s, s));
                            cx.notify();
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, ev: &gpui::MouseDownEvent, window, cx| {
                            window.focus(&this.focus);
                            this.want_text(i, cx);
                            this.menu = Some((ev.position, Menu::Text));
                            cx.notify();
                        }),
                    )
                    .on_click(cx.listener(move |this, ev: &gpui::ClickEvent, _, cx| {
                        // A drag selects, and a second click selects a word: only a click
                        // follows a link. A hand moves a pixel or two while it clicks, which
                        // over a link's words selected a letter and the link was ignored.
                        let gpui::ClickEvent::Mouse(m) = ev else {
                            return;
                        };
                        let moved = (m.up.position - m.down.position).magnitude();
                        if ev.click_count() != 1 || moved > CLICK_SLOP {
                            return;
                        }
                        if this.follow_link(m.up.position, cx) {
                            this.sel = None;
                            cx.notify();
                        }
                    })),
            )
            .into_any_element()
    }
}

/// How far the pointer may move between pressing and letting go for it to be a click.
const CLICK_SLOP: f64 = 4.0;

/// A pixel's colours turned round and its hue turned back, as the Tauri app's CSS
/// `invert(1) hue-rotate(180deg)`: white paper goes black, and pictures keep their colours
/// roughly.
pub(super) fn night_pixel([r, g, b]: [u8; 3]) -> [u8; 3] {
    let (r, g, b) = (255.0 - r as f32, 255.0 - g as f32, 255.0 - b as f32);
    let c = |v: f32| v.round().clamp(0.0, 255.0) as u8;
    [
        c(-0.574 * r + 1.430 * g + 0.144 * b),
        c(0.426 * r + 0.430 * g + 0.144 * b),
        c(0.426 * r + 1.430 * g - 0.856 * b),
    ]
}

/// What a drawn page takes.
pub(super) fn bytes_of(img: &RenderImage) -> u64 {
    let s = img.size(0);
    s.width.0.max(0) as u64 * s.height.0.max(0) as u64 * 4
}

/// PDFium's drawing (`pdfium::render`: width and height, then RGBA) as GPUI's picture, BGRA,
/// turned `turns` quarter turns to the right, and in night's colours when `night`. The buffer is
/// changed in place, so an unturned page is not copied.
pub(super) fn to_image(
    mut px: Vec<u8>,
    turns: u8,
    night: bool,
) -> Result<Arc<RenderImage>, String> {
    let n = |at: usize| {
        px.get(at..at + 4)
            .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
            .unwrap_or(0)
    };
    let (w, h) = (n(0), n(4));
    if px.len() < 8 {
        px.clear();
    } else {
        px.copy_within(8.., 0);
        px.truncate(px.len() - 8);
    }
    let mut rgba = px;
    for p in rgba.as_chunks_mut::<4>().0 {
        if night {
            let [r, g, b] = night_pixel([p[0], p[1], p[2]]);
            (p[0], p[1], p[2]) = (r, g, b);
        }
        p.swap(0, 2);
    }
    let frame = image::RgbaImage::from_raw(w, h, rgba)
        .ok_or_else(|| "PDFium gave a page of the wrong size.".to_string())?;
    let frame = match turns % 4 {
        1 => image::imageops::rotate90(&frame),
        2 => image::imageops::rotate180(&frame),
        3 => image::imageops::rotate270(&frame),
        _ => frame,
    };
    Ok(Arc::new(RenderImage::new(vec![image::Frame::new(frame)])))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn night_makes_paper_dark_and_keeps_hues() {
        assert_eq!(night_pixel([255, 255, 255]), [0, 0, 0]);
        assert_eq!(night_pixel([0, 0, 0]), [255, 255, 255]);
        let [r, g, b] = night_pixel([200, 0, 0]);
        assert!(r > g && r > b, "red stays reddish: {r} {g} {b}");
    }
}
