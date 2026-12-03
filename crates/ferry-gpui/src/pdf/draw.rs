//! Drawing the pages: asking for them, keeping a screen's worth, and each page's elements.

use super::*;

impl PdfView {
    /// Asks for page `i` drawn `w` pixels across, unless it is (or is being).
    pub(super) fn want(&mut self, i: usize, w: u32, cx: &mut Context<Self>) {
        if let Some((have, _)) = self.pages.get(&i) {
            // Close enough: not drawn again for a few pixels.
            if (*have as f32 - w as f32).abs() < w as f32 * 0.1 {
                return;
            }
        }
        if self.failed.contains(&i) {
            return;
        }
        match self.wanted.iter_mut().find(|(p, _)| *p == i) {
            Some(entry) => entry.1 = w,
            None => self.wanted.push((i, w)),
        }
        self.draw_next(cx);
    }

    /// Draws the next pages wanted, `AT_ONCE` at a time, on background threads.
    pub(super) fn draw_next(&mut self, cx: &mut Context<Self>) {
        while self.drawing.len() < AT_ONCE && !self.wanted.is_empty() {
            // The page nearest the one in view first.
            let now = self.page_now() - 1;
            let at = (0..self.wanted.len())
                .min_by_key(|&k| self.wanted[k].0.abs_diff(now))
                .unwrap_or(0);
            let (i, w) = self.wanted.remove(at);
            if !self.drawing.insert(i) {
                continue;
            }
            let src = self.src.clone();
            let (turns, night, redraws) = (self.turns, self.night, self.redraws);
            cx.spawn(async move |this, cx| {
                let drawn = cx
                    .background_executor()
                    .spawn(async move {
                        let doc = src.doc()?;
                        let px = pdfium::render(&doc, i, w, None)?;
                        to_image(px, turns, night)
                    })
                    .await;
                let _ = this.update(cx, |this, cx| {
                    this.drawing.remove(&i);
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
                            if let Some((_, old)) = this.pages.insert(i, (w, img)) {
                                cx.drop_image(old, None);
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

    /// Lets go of the pages furthest from the reader once the pages drawn take more than
    /// `KEPT_BYTES`: each is megabytes of pixels. Those in view stay.
    pub(super) fn let_go(&mut self, cx: &mut Context<Self>) {
        // Pages queued far from the reader are no use any more.
        let now = self.page_now() - 1;
        self.wanted.retain(|(p, _)| p.abs_diff(now) <= WANT_NEAR);
        let sizes: Vec<(usize, u64)> = self
            .pages
            .iter()
            .map(|(p, (_, img))| (*p, bytes_of(img)))
            .collect();
        // The pages painted last time are those in view.
        let visible: HashSet<usize> = self.page_bounds.borrow().keys().copied().collect();
        for p in to_let_go(&sizes, &visible, now, KEPT_BYTES) {
            if let Some((_, img)) = self.pages.remove(&p) {
                // From a callback: no window is being updated.
                cx.drop_image(img, None);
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
        // Pixels across the unturned page.
        let across = if self.turns % 2 == 1 { h } else { w };
        let device = (across * window.scale_factor()).round().max(16.0) as u32;
        self.want(i, device, cx);
        self.want_marks(i, cx);
        let turns = self.turns;
        let marks: Vec<[f32; 4]> = self
            .marks
            .get(&i)
            .map(|m| m.iter().map(|b| turn_box(*b, turns)).collect())
            .unwrap_or_default();
        let chosen: Vec<[f32; 4]> = match (self.sel_on(i), self.texts.get(&i)) {
            (Some(r), Some(t)) => t.boxes(r).into_iter().map(|b| turn_box(b, turns)).collect(),
            _ => vec![],
        };
        let chosen_bg = gpui::Rgba {
            a: 0.35,
            ..theme(cx).accent
        };
        let paper = if self.night {
            gpui::black()
        } else {
            gpui::white()
        };
        let picture = self.pages.get(&i).map(|(_, img)| img.clone());
        div()
            .w_full()
            .flex()
            .justify_center()
            .py(px(GAP / 2.0))
            .child(
                div()
                    .id(("page", i))
                    .relative()
                    .w(px(w))
                    .h(px(h))
                    .bg(paper)
                    .shadow_sm()
                    .when_some(picture, |d, p| {
                        d.child(img(p).absolute().size_full().object_fit(ObjectFit::Fill))
                    })
                    .children(marks.into_iter().map(|[x, y, mw, mh]| {
                        div()
                            .absolute()
                            .left(px(x * w))
                            .top(px(y * h))
                            .w(px(mw * w))
                            .h(px(mh * h))
                            .bg(gpui::rgba(0xffd40066))
                    }))
                    .children(chosen.into_iter().map(|[x, y, mw, mh]| {
                        div()
                            .absolute()
                            .left(px(x * w))
                            .top(px(y * h))
                            .w(px(mw * w))
                            .h(px(mh * h))
                            .bg(chosen_bg)
                    }))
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
                    .cursor_text()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, ev: &gpui::MouseDownEvent, window, cx| {
                            window.focus(&this.focus);
                            this.want_text(i, cx);
                            this.dragging = true;
                            this.sel = this.spot_at(ev.position).map(|s| (s, s));
                            cx.notify();
                        }),
                    )
                    .on_click(cx.listener(move |this, ev: &gpui::ClickEvent, _, cx| {
                        // A drag selects; only a click follows a link.
                        if this.sel_range().is_some_and(|(a, b)| a != b) {
                            return;
                        }
                        if let gpui::ClickEvent::Mouse(m) = ev {
                            let at = m.up.position;
                            let b = this.page_bounds.borrow().get(&i).copied();
                            if let Some(b) = b {
                                let fx = ((at.x - b.origin.x) / b.size.width).clamp(0.0, 1.0);
                                let fy = ((at.y - b.origin.y) / b.size.height).clamp(0.0, 1.0);
                                this.click_page(i, fx, fy, cx);
                            }
                        }
                    })),
            )
            .into_any_element()
    }
}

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
fn bytes_of(img: &RenderImage) -> u64 {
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
