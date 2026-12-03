//! Pictures: zoom steps and turns, the bar under a picture, and showing one full screen.

use super::*;

/// The zooms a picture goes through with − and +, as a share of its own size.
pub(super) const ZOOMS: [f32; 13] = [
    0.1, 0.25, 0.33, 0.5, 0.67, 0.75, 1.0, 1.5, 2.0, 3.0, 4.0, 6.0, 8.0,
];

/// The next zoom in (`up`) or out from `z`, past the ends staying there.
pub fn zoom_step(z: f32, up: bool) -> f32 {
    if up {
        ZOOMS
            .iter()
            .copied()
            .find(|&s| s > z + 0.001)
            .unwrap_or(8.0)
    } else {
        ZOOMS
            .iter()
            .rev()
            .copied()
            .find(|&s| s < z - 0.001)
            .unwrap_or(0.1)
    }
}

/// A picture's width and height after `turns` quarter turns.
pub fn turned_size((w, h): (f32, f32), turns: u8) -> (f32, f32) {
    if turns % 2 == 1 {
        (h, w)
    } else {
        (w, h)
    }
}

/// Whether the preview shows `name` as a picture.
pub fn is_picture(name: &str) -> bool {
    picture_format(name).is_some()
}

/// The picture's first frame, turned `turns` quarter turns to the right.
pub(super) fn turn(r: &gpui::RenderImage, turns: u8) -> Option<gpui::RenderImage> {
    let s = r.size(0);
    let (w, h) = (
        u32::try_from(s.width.0).ok()?,
        u32::try_from(s.height.0).ok()?,
    );
    let buf = image::RgbaImage::from_raw(w, h, r.as_bytes(0)?.to_vec())?;
    let out = match turns % 4 {
        1 => image::imageops::rotate90(&buf),
        2 => image::imageops::rotate180(&buf),
        3 => image::imageops::rotate270(&buf),
        _ => buf,
    };
    Some(gpui::RenderImage::new(vec![image::Frame::new(out)]))
}

/// What an animated GIF may take decoded (GPUI decodes every frame to 4 bytes a pixel).
pub(super) const GIF_BUDGET: u64 = 200 * 1024 * 1024;

/// A GIF whose frames would take more than `budget` bytes decoded, as its first frame alone (a
/// PNG); None when it fits (it stays animated) or can't be read.
pub(super) fn still_if_big(bytes: &[u8], budget: u64) -> Option<Vec<u8>> {
    use image::codecs::gif::GifDecoder;
    use image::{AnimationDecoder, ImageDecoder};
    let dec = GifDecoder::new(std::io::Cursor::new(bytes)).ok()?;
    let (w, h) = dec.dimensions();
    let each = (w as u64 * h as u64 * 4).max(1);
    // Counting stops as soon as it's over, so a huge GIF isn't decoded twice.
    let room = budget / each;
    let mut frames = dec.into_frames();
    let mut first = None;
    let mut n = 0u64;
    while let Some(Ok(f)) = frames.next() {
        n += 1;
        if first.is_none() {
            first = Some(f.into_buffer());
        }
        if n > room {
            let mut out = Vec::new();
            first?
                .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
                .ok()?;
            return Some(out);
        }
    }
    None
}

impl Preview {
    /// Shows the picture full screen (the window too, unless it is already), or stops.
    pub(super) fn set_full(&mut self, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        if on == self.full {
            return;
        }
        self.full = on;
        if on {
            self.back_focus = window.focused(cx);
            self.full_os = !window.is_fullscreen();
            if self.full_os {
                window.toggle_fullscreen();
            }
            window.focus(&self.focus);
        } else {
            if std::mem::take(&mut self.full_os) && window.is_fullscreen() {
                window.toggle_fullscreen();
            }
            if let Some(f) = self.back_focus.take() {
                window.focus(&f);
            }
        }
        cx.notify();
    }

    /// Keys while the picture is full screen: ← → for the one before or after, F or Esc to stop.
    pub(super) fn full_keys(
        &mut self,
        ev: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let k = &ev.keystroke;
        if k.modifiers.modified() {
            return;
        }
        match k.key.as_str() {
            "escape" | "f" => self.set_full(false, window, cx),
            "left" => cx.emit(PreviewEvent::Step(-1)),
            "right" => cx.emit(PreviewEvent::Step(1)),
            _ => return,
        }
        cx.stop_propagation();
    }

    /// The zoom the picture is fitted at, in the room it had when last drawn.
    pub(super) fn fit_zoom(&self, natural: Option<(f32, f32)>) -> f32 {
        let (sw, sh) = self.stage.get();
        match natural {
            Some((w, h)) if w > 0. && h > 0. && sw > 0. && sh > 0. => (sw / w).min(sh / h),
            _ => 1.0,
        }
    }

    /// Under a picture: ‹ ›, zoom out, the zoom (click for 100% or to fit), zoom in, and turns.
    pub(super) fn picture_bar(
        &self,
        natural: Option<(f32, f32)>,
        t: Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        use crate::widgets::icon_button;
        let can_zoom = natural.is_some();
        let fit = self.fit_zoom(natural);
        let now = self.zoom.unwrap_or(fit);
        let label = match self.zoom {
            None => "Fit".to_string(),
            Some(z) => format!("{:.0}%", z * 100.),
        };
        div()
            .flex_none()
            .h(px(40.))
            .px_2()
            .flex()
            .flex_row()
            .items_center()
            .justify_center()
            .gap_1()
            .child(icon_button(
                "pic-prev",
                Icon::Back,
                "Previous picture (←)",
                true,
                t,
                cx.listener(|_, _, _, cx| cx.emit(PreviewEvent::Step(-1))),
            ))
            .child(icon_button(
                "pic-next",
                Icon::Forward,
                "Next picture (→)",
                true,
                t,
                cx.listener(|_, _, _, cx| cx.emit(PreviewEvent::Step(1))),
            ))
            .child(div().w(px(8.)))
            .child(icon_button(
                "pic-zoom-out",
                Icon::ZoomOut,
                "Zoom out",
                can_zoom,
                t,
                cx.listener(move |this, _, _, cx| {
                    this.zoom = Some(zoom_step(now, false));
                    cx.notify();
                }),
            ))
            .child(
                div()
                    .id("pic-zoom")
                    .w(px(52.))
                    .h(px(crate::theme::size::CTL_SM))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(crate::theme::size::r8())
                    .text_xs()
                    .text_color(t.muted)
                    .child(label)
                    .tooltip(|_, cx| {
                        crate::widgets::Tip::view("Click for 100% or to fit".into(), cx)
                    })
                    .when(can_zoom, |d| {
                        d.hover(|s| s.bg(t.hover_strong).text_color(t.text))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.zoom = match this.zoom {
                                    None => Some(1.0),
                                    Some(_) => None,
                                };
                                cx.notify();
                            }))
                    }),
            )
            .child(icon_button(
                "pic-zoom-in",
                Icon::ZoomIn,
                "Zoom in",
                can_zoom,
                t,
                cx.listener(move |this, _, _, cx| {
                    this.zoom = Some(zoom_step(now, true));
                    cx.notify();
                }),
            ))
            .child(div().w(px(8.)))
            .child(icon_button(
                "pic-turn-left",
                Icon::TurnLeft,
                "Turn left",
                true,
                t,
                cx.listener(|this, _, _, cx| {
                    this.turns = (this.turns + 3) % 4;
                    cx.notify();
                }),
            ))
            .child(icon_button(
                "pic-turn-right",
                Icon::TurnRight,
                "Turn right",
                true,
                t,
                cx.listener(|this, _, _, cx| {
                    this.turns = (this.turns + 1) % 4;
                    cx.notify();
                }),
            ))
            .child(div().w(px(8.)))
            .child(icon_button(
                "pic-full",
                Icon::FullScreen,
                if self.full {
                    "Leave full screen (F or Esc)"
                } else {
                    "Full screen"
                },
                true,
                t,
                cx.listener(|this, _, window, cx| {
                    let on = !this.full;
                    this.set_full(on, window, cx);
                }),
            ))
    }

    /// Whether a picture is shown.
    pub fn showing_picture(&self) -> bool {
        matches!(self.shown, Shown::Picture(..))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zoom_goes_by_steps() {
        assert_eq!(zoom_step(1.0, true), 1.5);
        assert_eq!(zoom_step(1.0, false), 0.75);
        // From a fitted zoom between steps, to the next step.
        assert_eq!(zoom_step(0.4, true), 0.5);
        assert_eq!(zoom_step(0.4, false), 0.33);
        assert_eq!(zoom_step(8.0, true), 8.0);
        assert_eq!(zoom_step(0.1, false), 0.1);
    }

    #[test]
    fn a_quarter_turn_swaps_width_and_height() {
        assert_eq!(turned_size((40., 30.), 1), (30., 40.));
        assert_eq!(turned_size((40., 30.), 2), (40., 30.));
    }

    #[test]
    fn turning_right_moves_the_top_left_to_the_top_right() {
        // 2×1: red, then blue.
        let mut px = vec![255, 0, 0, 255, 0, 0, 255, 255];
        let r = gpui::RenderImage::new(vec![image::Frame::new(
            image::RgbaImage::from_raw(2, 1, std::mem::take(&mut px)).unwrap(),
        )]);
        let t = turn(&r, 1).unwrap();
        assert_eq!(t.size(0).width.0, 1);
        assert_eq!(t.size(0).height.0, 2);
        assert_eq!(&t.as_bytes(0).unwrap()[..4], &[255, 0, 0, 255]);
    }

    #[test]
    fn a_gif_over_the_budget_shows_its_first_frame() {
        use image::codecs::gif::GifEncoder;
        let mut bytes = Vec::new();
        {
            let mut enc = GifEncoder::new(&mut bytes);
            for i in 0..5u8 {
                let f = image::RgbaImage::from_pixel(4, 4, image::Rgba([i * 40, 0, 0, 255]));
                enc.encode_frame(image::Frame::new(f)).unwrap();
            }
        }
        // 4×4×4 = 64 bytes a frame: 5 frames fit in 320, not in 256.
        assert!(still_if_big(&bytes, 320).is_none());
        let png = still_if_big(&bytes, 256).unwrap();
        let still = image::load_from_memory_with_format(&png, image::ImageFormat::Png).unwrap();
        assert_eq!((still.width(), still.height()), (4, 4));
    }
}
