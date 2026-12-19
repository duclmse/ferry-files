//! Pictures: zoom steps and turns, the bar under a picture, and showing one full screen.

use super::*;

/// The most a picture is zoomed to, as a share of its own size.
pub const MAX_ZOOM: f32 = 8.0;
/// The space between a picture's stage and the card's edge.
pub const PAD: f32 = 4.0;
/// Full screen, the bar floats this far above the bottom, and shows while the pointer is this
/// near it.
pub const BAR_GAP: f32 = 16.0;
pub const BAR_ZONE: f32 = 96.0;

/// A picture to show: decoded already (off the UI thread, as a photo is shrunk or read ahead),
/// or a file GPUI decodes when it's first drawn (an animated GIF, an SVG).
#[derive(Clone)]
pub enum Pic {
    Pixels(Arc<gpui::RenderImage>),
    File(Arc<Image>),
}

impl Pic {
    /// A file's bytes as `format`.
    pub fn file(format: ImageFormat, bytes: Vec<u8>) -> Pic {
        Pic::File(Arc::new(Image::from_bytes(format, bytes)))
    }

    /// Decoded pixels (RGBA) as GPUI draws them (BGRA).
    pub fn pixels(rgba: image::RgbaImage) -> Pic {
        Pic::Pixels(bgra_render(rgba))
    }

    /// A file decoded here (by `image`), so it's ready when it's shown; one it can't decode, or
    /// that moves (a GIF) or is drawn (an SVG), is left to GPUI.
    pub fn decoded(format: ImageFormat, bytes: Vec<u8>) -> Pic {
        let own = match format {
            ImageFormat::Jpeg => Some(image::ImageFormat::Jpeg),
            ImageFormat::Png => Some(image::ImageFormat::Png),
            ImageFormat::Webp => Some(image::ImageFormat::WebP),
            ImageFormat::Bmp => Some(image::ImageFormat::Bmp),
            _ => None,
        };
        match own.and_then(|f| image::load_from_memory_with_format(&bytes, f).ok()) {
            Some(img) => Pic::pixels(img.into_rgba8()),
            None => Pic::file(format, bytes),
        }
    }

    /// Its pixels, once decoded: at once for `Pixels`; a file's from GPUI's assets, which
    /// decode it in the background (None until then).
    pub fn render(
        &self,
        window: &mut Window,
        cx: &mut gpui::App,
    ) -> Option<Arc<gpui::RenderImage>> {
        match self {
            Pic::Pixels(r) => Some(r.clone()),
            Pic::File(i) => i.clone().use_render_image(window, cx),
        }
    }

    pub fn source(&self) -> gpui::ImageSource {
        match self {
            Pic::Pixels(r) => r.clone().into(),
            Pic::File(i) => i.clone().into(),
        }
    }

    /// Whether these are the pixels `r`.
    pub fn is_pixels(&self, r: &Arc<gpui::RenderImage>) -> bool {
        matches!(self, Pic::Pixels(p) if Arc::ptr_eq(p, r))
    }

    /// Whether these are the same picture (not just alike).
    pub fn same(&self, other: &Pic) -> bool {
        match (self, other) {
            (Pic::Pixels(a), Pic::Pixels(b)) => Arc::ptr_eq(a, b),
            (Pic::File(a), Pic::File(b)) => Arc::ptr_eq(a, b),
            _ => false,
        }
    }

    /// Lets GPUI forget a file's decoded copy. (What's drawn leaves the atlas through
    /// `doomed`, as `render` gave it.)
    pub fn forget(&self, cx: &mut gpui::App) {
        if let Pic::File(i) = self {
            i.clone().remove_asset(cx);
        }
    }
}

/// Decoded pixels (RGBA) made into what GPUI draws (BGRA).
pub(super) fn bgra_render(mut rgba: image::RgbaImage) -> Arc<gpui::RenderImage> {
    for px in rgba.as_chunks_mut::<4>().0 {
        px.swap(0, 2);
    }
    Arc::new(gpui::RenderImage::new(vec![image::Frame::new(rgba)]))
}

/// How a picture is fitted to the preview until it's zoomed by hand.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum PicFit {
    /// All of it in view, never enlarged past 100%.
    #[default]
    Whole,
    /// As wide as the room, never enlarged past 100%.
    Width,
    /// As tall as the room, never enlarged past 100%: a panorama, from its left.
    Height,
    /// Its own size.
    Actual,
}

pub const FITS: [PicFit; 4] = [PicFit::Whole, PicFit::Width, PicFit::Height, PicFit::Actual];

impl PicFit {
    pub fn from_pref(s: &str) -> Self {
        match s {
            "width" => PicFit::Width,
            "height" => PicFit::Height,
            "actual" => PicFit::Actual,
            _ => PicFit::Whole,
        }
    }

    pub fn pref(self) -> &'static str {
        match self {
            PicFit::Whole => "whole",
            PicFit::Width => "width",
            PicFit::Height => "height",
            PicFit::Actual => "actual",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            PicFit::Whole => "Fit whole",
            PicFit::Width => "Fit width",
            PicFit::Height => "Fit height",
            PicFit::Actual => "Actual size",
        }
    }
}

/// The zoom at which all of a `nat`ural-sized picture is in `room` (can be over 1).
pub fn whole_fit((w, h): (f32, f32), (sw, sh): (f32, f32)) -> f32 {
    if w <= 0. || h <= 0. || sw <= 0. || sh <= 0. {
        return 1.0;
    }
    (sw / w).min(sh / h)
}

/// The zoom a picture is fitted at, as a share of its own size. Fitting only shrinks: a picture
/// smaller than the room, or than its width or height, is at its own size.
pub fn fit_zoom(fit: PicFit, nat: (f32, f32), room: (f32, f32)) -> f32 {
    let whole = whole_fit(nat, room);
    match fit {
        PicFit::Whole => whole.min(1.0),
        PicFit::Actual => 1.0,
        PicFit::Width if nat.0 > 0. && room.0 > 0. => (room.0 / nat.0).clamp(whole.min(1.0), 1.0),
        PicFit::Width => 1.0,
        PicFit::Height if nat.1 > 0. && room.1 > 0. => (room.1 / nat.1).clamp(whole.min(1.0), 1.0),
        PicFit::Height => 1.0,
    }
}

/// Where a picture fitted `fit` starts: a panorama fitted to the height from its left, any other
/// from its top.
pub fn start_pan(fit: PicFit) -> (f32, f32) {
    match fit {
        PicFit::Height => FROM_LEFT,
        _ => FROM_TOP,
    }
}

/// `z` kept between the zoom that shows the whole picture (at most 100%) and 800%.
pub fn clamp_zoom(z: f32, whole: f32) -> f32 {
    let lo = whole.min(1.0);
    z.clamp(lo, MAX_ZOOM.max(lo))
}

/// The zoom after the buttons: `now` times `factor`, kept in range.
pub fn zoom_by(now: f32, factor: f32, whole: f32) -> f32 {
    clamp_zoom(now * factor, whole)
}

/// What the zoom label's click and a double click go to (`None`: fitted again): from fitted, to
/// 100% (200% when it's at 100% already, as when it fits); from any other zoom, back to fitted.
pub fn toggle_zoom(zoom: Option<f32>, now: f32) -> Option<f32> {
    match zoom {
        Some(_) => None,
        None if (now - 1.0).abs() < 0.01 => Some(2.0),
        None => Some(1.0),
    }
}

/// The offset that shows a picture taller than the room from its top (and in the middle
/// across): `clamp_pan` brings it down to as far as the picture reaches.
pub const FROM_TOP: (f32, f32) = (0., f32::INFINITY);
/// The same from its left (and in the middle down).
pub const FROM_LEFT: (f32, f32) = (f32::INFINITY, 0.);

/// The picture's offset from the middle of the room, kept so no space opens between its edge and
/// the room's when it's bigger than the room (and 0 on an axis where it isn't).
pub fn clamp_pan(pan: (f32, f32), content: (f32, f32), room: (f32, f32)) -> (f32, f32) {
    let one = |p: f32, c: f32, r: f32| {
        let reach = ((c - r) / 2.).max(0.);
        p.clamp(-reach, reach)
    };
    (one(pan.0, content.0, room.0), one(pan.1, content.1, room.1))
}

/// The offset after zooming from `old` to `new` about `at` (a point from the room's middle), so
/// the spot under it stays there.
pub fn zoom_about(pan: (f32, f32), at: (f32, f32), old: f32, new: f32) -> (f32, f32) {
    if old <= 0. {
        return pan;
    }
    let k = new / old;
    (at.0 - (at.0 - pan.0) * k, at.1 - (at.1 - pan.1) * k)
}

/// How wide each side of the picture's stage is where a click goes to the previous or next
/// picture: half the stage but 100 px, leaving the middle 200 px for double clicks; at least
/// 48 px.
pub fn step_zone(stage_w: f32) -> f32 {
    (stage_w / 2. - 100.).max(48.)
}

/// A picture's own width and height: the header's when it has them (what's decoded may be a
/// shrunk copy), shaped as the decoded picture is (the header's may be before an EXIF turn).
pub fn natural_size(dims: Option<(u32, u32)>, decoded: Option<(f32, f32)>) -> Option<(f32, f32)> {
    match (dims, decoded) {
        (Some((w, h)), Some((dw, dh))) if dw.max(dh) > 0. => {
            let k = w.max(h) as f32 / dw.max(dh);
            Some((dw * k, dh * k))
        }
        (Some((w, h)), _) => Some((w as f32, h as f32)),
        (None, d) => d,
    }
}

/// Whether the decoded picture is smaller than it's drawn at `z`, because it was shrunk: its own
/// file is wanted then.
pub fn too_soft(nat: (f32, f32), decoded: (f32, f32), z: f32) -> bool {
    let (n, d) = (nat.0.max(nat.1), decoded.0.max(decoded.1));
    n > 0. && d < n * 0.999 && z > d / n * 1.02
}

/// What a picture's details say after its name: its size in pixels and megapixels, its type, the
/// file's size and date, its place among the folder's pictures, and the zoom.
pub fn picture_facts(
    name: &str,
    size: Option<(u32, u32)>,
    file: Option<(u64, i64)>,
    place: Option<(usize, usize)>,
    zoom: f32,
) -> Vec<String> {
    let mut out = vec![];
    if let Some((w, h)) = size {
        out.push(format!("{w} × {h}"));
        let mp = w as f64 * h as f64 / 1e6;
        if mp >= 0.1 {
            out.push(format!("{mp:.1} MP"));
        }
    }
    let kind = ext(name).to_uppercase();
    if !kind.is_empty() {
        out.push(kind);
    }
    if let Some((bytes, mtime)) = file {
        out.push(crate::folder::human_size(bytes));
        let date = crate::folder::date(mtime);
        if !date.is_empty() {
            out.push(date);
        }
    }
    if let Some((i, n)) = place {
        out.push(format!("{i} of {n}"));
    }
    out.push(format!("{:.0}%", zoom * 100.));
    out
}

/// A picture's width and height after `turns` quarter turns.
pub fn turned_size((w, h): (f32, f32), turns: u8) -> (f32, f32) {
    if turns % 2 == 1 {
        (h, w)
    } else {
        (w, h)
    }
}

/// Whether the preview shows `name` as a picture. HEIC, HEIF and AVIF are only with an ffmpeg to
/// decode them; a RAW file shows the JPEG the camera put in it.
pub fn is_picture(name: &str) -> bool {
    picture_format(name).is_some()
        || is_raw(name)
        || (is_heif(name) && ferry_core::preview::ffmpeg::available())
}

/// Whether `name` is a camera's RAW file, shown by its embedded JPEG (`thumbs::fitted`). Its
/// edits (turn, crop) aren't offered: they would write a JPEG over it.
pub fn is_raw(name: &str) -> bool {
    ferry_core::raw::is_raw(name)
}

/// Whether `name` is a HEIC, HEIF or AVIF photo (decoded by ffmpeg).
pub fn is_heif(name: &str) -> bool {
    matches!(ext(name).as_str(), "heic" | "heif" | "avif" | "hif")
}

/// The picture's first frame, turned as `turns` says (`photo::oriented`).
pub(super) fn turn(r: &gpui::RenderImage, turns: u8) -> Option<gpui::RenderImage> {
    let s = r.size(0);
    let (w, h) = (
        u32::try_from(s.width.0).ok()?,
        u32::try_from(s.height.0).ok()?,
    );
    let buf = image::RgbaImage::from_raw(w, h, r.as_bytes(0)?.to_vec())?;
    let out = ferry_core::preview::photo::oriented(image::DynamicImage::ImageRgba8(buf), turns)
        .into_rgba8();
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
        self.bar_near = false;
        // The card moves between the preview and the screen: measured again before the picture
        // is placed on it.
        self.stage.set((0., 0.));
        if on {
            self.back_focus = window.focused(cx);
            self.full_os = !window.is_fullscreen();
            if self.full_os {
                window.toggle_fullscreen();
            }
            window.focus(&self.focus, cx);
        } else {
            if std::mem::take(&mut self.full_os) && window.is_fullscreen() {
                window.toggle_fullscreen();
            }
            if let Some(f) = self.back_focus.take() {
                window.focus(&f, cx);
            }
        }
        cx.notify();
    }

    /// Keys while a picture has the focus: ← → for the one before or after, F for full screen
    /// (or Esc to stop it), + − for zoom and 0 to fit again.
    pub(super) fn picture_keys(
        &mut self,
        ev: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let k = &ev.keystroke;
        let m = &k.modifiers;
        if m.control || m.alt || m.platform {
            return;
        }
        // Typed in the crop's width or height: the field's own.
        if self.typing_size(window, cx) {
            return;
        }
        let (back, on) = self.can_step();
        match k.key.as_str() {
            "escape"
                if self
                    .tools
                    .crop
                    .as_ref()
                    .is_some_and(|c| c.sizes_menu.is_some()) =>
            {
                if let Some(c) = self.tools.crop.as_mut() {
                    c.sizes_menu = None;
                }
                cx.notify();
            }
            "escape" if self.tools.crop.is_some() => {
                self.tools.crop = None;
                cx.notify();
            }
            // Esc ends the slideshow and its full screen together.
            "escape" if self.tools.slide.is_some() => {
                self.tools.slide = None;
                self.set_full(false, window, cx);
            }
            "escape" if self.full => self.set_full(false, window, cx),
            "f" => {
                let on = !self.full;
                self.set_full(on, window, cx);
            }
            "left" if back => cx.emit(PreviewEvent::Step(-1)),
            "right" if on => cx.emit(PreviewEvent::Step(1)),
            // Past the first or last, nothing: the pane's own arrow would pick a file that
            // isn't a picture, and full screen would end.
            "left" | "right" => {}
            "+" | "=" => self.zoom_button(ZOOM_STEP, cx),
            "-" => self.zoom_button(1. / ZOOM_STEP, cx),
            "0" => {
                self.zoom = None;
                self.pan = start_pan(self.fit_pref(cx));
                cx.notify();
            }
            key => {
                if !self.tool_keys(key, window, cx) {
                    return;
                }
            }
        }
        cx.stop_propagation();
    }

    /// How the picture is fitted now (the setting).
    pub(super) fn fit_pref(&self, cx: &gpui::App) -> PicFit {
        PicFit::from_pref(&crate::settings::prefs_ref(cx).pic_fit)
    }

    /// The zoom the picture is drawn at, as a share of its own pixels.
    pub(super) fn current_zoom(&self, cx: &gpui::App) -> f32 {
        match (self.zoom, self.nat) {
            (Some(z), _) => z,
            (None, Some(n)) => fit_zoom(self.fit_pref(cx), n, self.room),
            _ => 1.0,
        }
    }

    /// The zoom that shows the whole picture in the room (can be over 1).
    fn whole(&self) -> f32 {
        self.nat.map_or(1.0, |n| whole_fit(n, self.room))
    }

    /// Zooms to `z` (kept in range) about `at`, a point from the middle of the room.
    pub(super) fn zoom_at(&mut self, z: f32, at: (f32, f32), cx: &mut Context<Self>) {
        let Some(nat) = self.nat else {
            return;
        };
        let now = self.current_zoom(cx);
        let z = clamp_zoom(z, self.whole());
        let pan = clamp_pan(self.pan, (nat.0 * now, nat.1 * now), self.room);
        self.pan = clamp_pan(
            zoom_about(pan, at, now, z),
            (nat.0 * z, nat.1 * z),
            self.room,
        );
        self.zoom = Some(z);
        cx.notify();
    }

    /// The zoom buttons and keys: `factor` times the zoom, about the middle.
    pub(super) fn zoom_button(&mut self, factor: f32, cx: &mut Context<Self>) {
        let z = zoom_by(self.current_zoom(cx), factor, self.whole());
        self.zoom_at(z, (0., 0.), cx);
    }

    /// Fitted, or 100% (200% when it fits at 100% already), about `at`.
    pub(super) fn toggle_fit(&mut self, at: (f32, f32), cx: &mut Context<Self>) {
        match toggle_zoom(self.zoom, self.current_zoom(cx)) {
            Some(z) => self.zoom_at(z, at, cx),
            None => {
                self.zoom = None;
                self.pan = start_pan(self.fit_pref(cx));
                cx.notify();
            }
        }
    }

    /// A point on the window as one from the middle of the picture's room.
    fn offset_from_middle(&self, p: gpui::Point<gpui::Pixels>) -> (f32, f32) {
        let (ox, oy) = self.stage_at.get();
        let pad = if self.full { 0. } else { PAD };
        (
            f32::from(p.x) - ox - pad - self.room.0 / 2.,
            f32::from(p.y) - oy - pad - self.room.1 / 2.,
        )
    }

    /// The wheel on the picture: with Ctrl or ⌘ it zooms about the pointer; otherwise it moves a
    /// picture bigger than the room (Shift: sideways).
    pub(super) fn wheel(&mut self, ev: &gpui::ScrollEvent, cx: &mut Context<Self>) {
        let Some(nat) = self.nat else {
            return;
        };
        let d = ev.delta.pixel_delta(px(20.));
        let (dx, dy) = (f32::from(d.x), f32::from(d.y));
        let now = self.current_zoom(cx);
        if ev.modifiers.secondary(cx) || ev.modifiers.control {
            let at = self.offset_from_middle(ev.position);
            self.zoom_at(now * (dy * 0.01).exp(), at, cx);
        } else if nat.0 * now > self.room.0 + 0.5 || nat.1 * now > self.room.1 + 0.5 {
            let (dx, dy) = if ev.modifiers.shift && dx == 0. {
                (dy, 0.)
            } else {
                (dx, dy)
            };
            self.pan = clamp_pan(
                (self.pan.0 + dx, self.pan.1 + dy),
                (nat.0 * now, nat.1 * now),
                self.room,
            );
            cx.notify();
        } else {
            return;
        }
        cx.stop_propagation();
    }

    /// A press on the picture: a double click toggles the fit; else it may start a drag.
    pub(super) fn press(
        &mut self,
        ev: &gpui::MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.focus, cx);
        if self.crop_press(ev.position, cx) {
            return;
        }
        if ev.click_count >= 2 {
            self.drag = None;
            // In a side's step area, a double click is two steps' clicks, not a zoom.
            let x = f32::from(ev.position.x) - self.stage_at.get().0;
            let w = self.stage.get().0;
            let zone = step_zone(w);
            if x < zone || x > w - zone {
                return;
            }
            let at = self.offset_from_middle(ev.position);
            self.toggle_fit(at, cx);
            return;
        }
        self.drag = Some(PanDrag {
            from: (f32::from(ev.position.x), f32::from(ev.position.y)),
            pan: self.pan,
            moved: false,
        });
    }

    /// The pointer moved with the button down: the picture goes with it.
    pub(super) fn drag_to(&mut self, ev: &gpui::MouseMoveEvent, cx: &mut Context<Self>) {
        self.pointer_moved(ev, cx);
        if ev.pressed_button == Some(gpui::MouseButton::Left) && self.crop_drag(ev.position, cx) {
            return;
        }
        let Some(d) = self.drag.as_mut() else {
            return;
        };
        if ev.pressed_button != Some(gpui::MouseButton::Left) {
            self.drag = None;
            return;
        }
        let (dx, dy) = (
            f32::from(ev.position.x) - d.from.0,
            f32::from(ev.position.y) - d.from.1,
        );
        if dx.hypot(dy) > 3. {
            d.moved = true;
        }
        if d.moved {
            let pan = (d.pan.0 + dx, d.pan.1 + dy);
            if let Some(nat) = self.nat {
                let z = self.current_zoom(cx);
                self.pan = clamp_pan(pan, (nat.0 * z, nat.1 * z), self.room);
                cx.notify();
            }
        }
    }

    /// Whether the press now ending moved the picture, so it isn't a click.
    pub(super) fn was_dragged(&self) -> bool {
        self.drag.as_ref().is_some_and(|d| d.moved)
    }

    /// Full screen, the picture's name and details, for the top.
    pub(super) fn picture_info(&self, t: Theme, cx: &gpui::App) -> Option<gpui::Div> {
        let Shown::Picture(name, _, dims) = &self.shown else {
            return None;
        };
        // The file's size and date, when it's the file shown (not a picture inside a ZIP).
        let file = self
            .last
            .as_ref()
            .filter(|l| l.2.name == *name)
            .map(|l| (l.2.size, l.2.mtime));
        let size = self
            .nat
            .map(|(w, h)| (w.round() as u32, h.round() as u32))
            .or(*dims);
        let place = self.place.filter(|_| file.is_some());
        let facts = picture_facts(name, size, file, place, self.current_zoom(cx));
        Some(
            div()
                .flex()
                .items_center()
                .gap_3()
                .max_w_full()
                .px_3()
                .py_1p5()
                .rounded(crate::theme::size::r12())
                .bg(t.overlay)
                .shadow(t.floating())
                .text_sm()
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_color(t.text)
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child(name.clone()),
                )
                .child(
                    div()
                        .flex_none()
                        .text_color(t.muted)
                        .child(facts.join("  ·  ")),
                ),
        )
    }

    /// Under a picture, in groups: ‹ ›; zoom out, the zoom (click for 100% or to fit;
    /// right-click for the fit modes) and zoom in; the turns; and full screen.
    pub(super) fn picture_bar(&self, t: Theme, cx: &mut Context<Self>) -> gpui::Div {
        use crate::widgets::{button_group, group_button, zoom_control};
        let can_zoom = self.nat.is_some();
        let label = format!("{:.0}%", self.current_zoom(cx) * 100.);
        let toggle = cx.listener(|this, ev: &gpui::ClickEvent, _, cx| {
            if ev.standard_click() {
                this.toggle_fit((0., 0.), cx);
            }
        });
        let menu = cx.listener(|this, ev: &gpui::MouseDownEvent, _, cx| {
            this.fit_menu = Some(ev.position);
            cx.notify();
        });
        // What fits: a narrow preview leaves out the turns, then the steps, then the tools
        // beside More (the right-click menu has them all).
        let gif_w = match self.animated() {
            Some(_) if self.tools.frame.is_some() => 120.,
            Some(_) => 76.,
            None => 0.,
        };
        let stage_w = self.stage.get().0;
        let room = (stage_w > 0.).then_some(stage_w + 8.);
        let (steps_fit, turns_fit, tools_fit) = kept_bar(room, gif_w);
        // At the first or last picture the way past it is greyed; full screen, it's left out.
        let (back, on) = self.can_step();
        let mut steps = vec![];
        if steps_fit && (back || !self.full) {
            steps.push(group_button(
                Icon::Left,
                "Previous picture (←)",
                back,
                cx.listener(|_, _, _, cx| cx.emit(PreviewEvent::Step(-1))),
            ));
        }
        if steps_fit && (on || !self.full) {
            steps.push(group_button(
                Icon::Right,
                "Next picture (→)",
                on,
                cx.listener(|_, _, _, cx| cx.emit(PreviewEvent::Step(1))),
            ));
        }
        let gif = self.animated().map(|n| {
            let paused = self.tools.frame.as_ref().map(|f| f.0);
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap_1p5()
                .child(button_group(
                    "pic-frames",
                    vec![
                        group_button(
                            Icon::Left,
                            "Previous frame (,)",
                            paused.is_some(),
                            cx.listener(|this, _, _, cx| this.step_frame(-1, cx)),
                        ),
                        group_button(
                            if paused.is_some() {
                                Icon::Play
                            } else {
                                Icon::Pause
                            },
                            if paused.is_some() {
                                "Play (Space)"
                            } else {
                                "Pause (Space)"
                            },
                            true,
                            cx.listener(|this, _, _, cx| this.toggle_gif(cx)),
                        ),
                        group_button(
                            Icon::Right,
                            "Next frame (.)",
                            paused.is_some(),
                            cx.listener(|this, _, _, cx| this.step_frame(1, cx)),
                        ),
                    ],
                    t,
                ))
                .children(paused.map(|i| {
                    div()
                        .text_xs()
                        .text_color(t.muted)
                        .child(format!("{} / {n}", i + 1))
                }))
        });
        let sliding = self.tools.slide.is_some();
        div()
            .flex()
            .flex_row()
            .min_w_0()
            .overflow_hidden()
            .items_center()
            .justify_center()
            .gap_2()
            .when(!steps.is_empty(), |d| {
                d.child(button_group("pic-steps", steps, t))
            })
            .child(zoom_control(
                "pic-zoom",
                label,
                ("Zoom out (−)", "Zoom in (+)"),
                (can_zoom, can_zoom),
                t,
                cx.listener(|this, _, _, cx| this.zoom_button(1. / ZOOM_STEP, cx)),
                cx.listener(|this, _, _, cx| this.zoom_button(ZOOM_STEP, cx)),
                |d| {
                    d.tooltip(|_, cx| {
                        crate::widgets::Tip::view(
                            "Click for 100% or to fit; right-click for fit modes".into(),
                            cx,
                        )
                    })
                    .when(can_zoom, |d| {
                        d.on_click(toggle)
                            .on_mouse_down(gpui::MouseButton::Right, menu)
                    })
                },
            ))
            .when(turns_fit, |d| {
                d.child(button_group(
                    "pic-turns",
                    vec![
                        group_button(
                            Icon::TurnLeft,
                            "Turn left",
                            true,
                            cx.listener(|this, _, _, cx| {
                                this.turns = ferry_core::preview::photo::turn_by(this.turns, -1);
                                cx.notify();
                            }),
                        ),
                        group_button(
                            Icon::TurnRight,
                            "Turn right",
                            true,
                            cx.listener(|this, _, _, cx| {
                                this.turns = ferry_core::preview::photo::turn_by(this.turns, 1);
                                cx.notify();
                            }),
                        ),
                        group_button(
                            Icon::Mirror,
                            "Mirror",
                            true,
                            cx.listener(|this, _, _, cx| {
                                this.turns = ferry_core::preview::photo::mirror(this.turns);
                                cx.notify();
                            }),
                        ),
                        group_button(
                            Icon::FlipV,
                            "Flip upside down",
                            true,
                            cx.listener(|this, _, _, cx| {
                                this.turns = ferry_core::preview::photo::flip(this.turns);
                                cx.notify();
                            }),
                        ),
                    ],
                    t,
                ))
            })
            .children(gif)
            .child(button_group(
                "pic-tools",
                [
                    group_button(
                        Icon::Info,
                        if self.tools.details {
                            "Hide details (I)"
                        } else {
                            "Details (I)"
                        },
                        true,
                        cx.listener(|this, _, _, cx| this.toggle_details(cx)),
                    ),
                    group_button(
                        if sliding { Icon::Stop } else { Icon::Play },
                        if sliding {
                            "Stop the slideshow (S)"
                        } else {
                            "Slideshow (S)"
                        },
                        true,
                        cx.listener(|this, _, window, cx| this.toggle_slideshow(window, cx)),
                    ),
                ]
                .into_iter()
                .filter(|_| tools_fit)
                .chain([group_button(
                    Icon::Menu,
                    "More",
                    true,
                    cx.listener(|this, ev: &gpui::ClickEvent, _, cx| {
                        this.tools.menu = Some(ev.position());
                        this.tools.menu_on_picture = false;
                        cx.notify();
                    }),
                )])
                .collect(),
                t,
            ))
            .child(button_group(
                "pic-full",
                vec![group_button(
                    Icon::FullScreen,
                    if self.full {
                        "Leave full screen (F or Esc)"
                    } else {
                        "Full screen (F)"
                    },
                    true,
                    cx.listener(|this, _, window, cx| {
                        let on = !this.full;
                        this.set_full(on, window, cx);
                    }),
                )],
                t,
            ))
    }

    /// The fit modes menu, opened by a right click on the zoom.
    pub(super) fn fit_menu_view(
        &self,
        t: Theme,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement> {
        let at = self.fit_menu?;
        let me = cx.entity().downgrade();
        let me2 = me.clone();
        let current = FITS
            .iter()
            .position(|f| *f == self.fit_pref(cx))
            .unwrap_or(0);
        Some(crate::widgets::dropdown(
            "pic-fit-menu",
            at,
            FITS.iter().map(|f| f.label().into()).collect(),
            current,
            t,
            3,
            move |i, _, cx| {
                let _ = me.update(cx, |this, cx| {
                    let mut p = crate::settings::prefs(cx);
                    p.pic_fit = FITS[i].pref().into();
                    this.zoom = None;
                    this.pan = start_pan(FITS[i]);
                    this.set_prefs(p, cx);
                });
            },
            move |_, cx| {
                let _ = me2.update(cx, |this, cx| {
                    this.fit_menu = None;
                    cx.notify();
                });
            },
        ))
    }

    /// Whether a picture is shown.
    pub fn showing_picture(&self) -> bool {
        matches!(self.shown, Shown::Picture(..))
    }
}

/// How much the zoom buttons and keys zoom by.
pub(super) const ZOOM_STEP: f32 = 1.25;

/// Which of the picture bar's groups fit in `room` (its width; None before it's drawn), with an
/// animated picture's frame buttons `gif` wide (0: none): (the steps, the turns, Details and
/// Slideshow beside More). As the preview narrows the turns go first, then the steps, then
/// Details and Slideshow; all are in the picture's right-click menu, and the last two in More.
/// The zoom, More and full screen stay.
pub(super) fn kept_bar(room: Option<f32>, gif: f32) -> (bool, bool, bool) {
    // The bar's padding, the gap between groups, and the groups' widths.
    const PAD: f32 = 16.;
    const GAP: f32 = 8.;
    const ZOOM: f32 = 96.;
    const ONE: f32 = 26.;
    const TWO: f32 = 50.;
    // The turns: left, right, mirror and flip.
    const FOUR: f32 = 98.;
    const TOOLS_MORE: f32 = 48.;
    let Some(room) = room else {
        return (true, true, true);
    };
    let base = PAD + ZOOM + GAP + ONE + GAP + ONE + if gif > 0. { GAP + gif } else { 0. };
    let with_tools = base + TOOLS_MORE;
    if with_tools + (TWO + GAP) + (FOUR + GAP) <= room {
        (true, true, true)
    } else if with_tools + TWO + GAP <= room {
        (true, false, true)
    } else if with_tools <= room {
        (false, false, true)
    } else {
        (false, false, false)
    }
}

/// A press on the picture that may be dragging it: where it began, the offset then, and whether
/// the pointer has gone far enough for it to be a drag rather than a click.
pub(super) struct PanDrag {
    from: (f32, f32),
    pan: (f32, f32),
    moved: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_same_picture_is_the_one_kept_not_one_alike() {
        let a = Pic::file(ImageFormat::Svg, b"<svg/>".to_vec());
        let b = Pic::file(ImageFormat::Svg, b"<svg/>".to_vec());
        let p = Pic::pixels(image::RgbaImage::new(1, 1));
        assert!(a.same(&a.clone()) && p.same(&p.clone()));
        assert!(!a.same(&b) && !a.same(&p));
    }

    #[test]
    fn the_bar_leaves_out_the_turns_then_the_steps_then_the_tools() {
        assert_eq!(kept_bar(None, 0.), (true, true, true));
        assert_eq!(kept_bar(Some(400.), 0.), (true, true, true));
        assert_eq!(kept_bar(Some(300.), 0.), (true, false, true));
        assert_eq!(kept_bar(Some(240.), 0.), (false, false, true));
        assert_eq!(kept_bar(Some(200.), 0.), (false, false, false));
        // An animated picture's frame buttons take room too.
        assert_eq!(kept_bar(Some(400.), 120.), (false, false, true));
    }

    #[test]
    fn zoom_is_kept_between_the_whole_fit_and_800() {
        assert_eq!(clamp_zoom(20., 0.5), 8.0);
        assert_eq!(clamp_zoom(0.1, 0.5), 0.5);
        // A small picture that fits at 3×: 100% is the least.
        assert_eq!(clamp_zoom(0.2, 3.0), 1.0);
        assert_eq!(zoom_by(1.0, 1.25, 0.5), 1.25);
        assert_eq!(zoom_by(7., 1.25, 0.5), 8.0);
        assert!((zoom_by(0.55, 0.8, 0.5) - 0.5).abs() < 1e-6);
    }

    #[test]
    fn fit_modes() {
        let room = (400., 300.);
        // Bigger: shrunk to the room.
        assert_eq!(fit_zoom(PicFit::Whole, (800., 300.), room), 0.5);
        // Smaller: no fit enlarges it.
        assert_eq!(fit_zoom(PicFit::Whole, (100., 100.), room), 1.0);
        assert_eq!(fit_zoom(PicFit::Width, (200., 100.), room), 1.0);
        assert_eq!(fit_zoom(PicFit::Height, (100., 150.), room), 1.0);
        assert_eq!(fit_zoom(PicFit::Width, (800., 100.), room), 0.5);
        assert_eq!(fit_zoom(PicFit::Actual, (800., 100.), room), 1.0);
        // A panorama fitted to the height, from its left; a tall one isn't shrunk past whole.
        assert_eq!(fit_zoom(PicFit::Height, (4000., 600.), room), 0.5);
        assert_eq!(fit_zoom(PicFit::Height, (100., 600.), room), 0.5);
        assert_eq!(start_pan(PicFit::Height), FROM_LEFT);
        assert_eq!(clamp_pan(FROM_LEFT, (8000., 300.), room), (3800., 0.));
        // Room not known yet.
        assert_eq!(fit_zoom(PicFit::Whole, (800., 100.), (0., 0.)), 1.0);
        assert_eq!(PicFit::from_pref(PicFit::Width.pref()), PicFit::Width);
        assert_eq!(PicFit::from_pref(""), PicFit::Whole);
    }

    #[test]
    fn a_double_click_toggles_between_fit_and_100() {
        assert_eq!(toggle_zoom(None, 0.4), Some(1.0));
        assert_eq!(toggle_zoom(Some(1.0), 1.0), None);
        assert_eq!(toggle_zoom(Some(3.0), 3.0), None);
        // Fitted at 100% already: 200%.
        assert_eq!(toggle_zoom(None, 1.0), Some(2.0));
    }

    #[test]
    fn the_pan_stays_inside_the_picture() {
        // 1000 wide in 400: it can go 300 either way; 100 high in 300: it stays in the middle.
        assert_eq!(
            clamp_pan((500., 40.), (1000., 100.), (400., 300.)),
            (300., 0.)
        );
        assert_eq!(
            clamp_pan((-500., 0.), (1000., 100.), (400., 300.)),
            (-300., 0.)
        );
        assert_eq!(
            clamp_pan((20., 0.), (1000., 1000.), (400., 300.)),
            (20., 0.)
        );
    }

    #[test]
    fn a_tall_picture_shows_from_its_top() {
        // 1000 high in 300: its top at the room's, 350 below the middle; one that fits stays put.
        assert_eq!(clamp_pan(FROM_TOP, (400., 1000.), (400., 300.)), (0., 350.));
        assert_eq!(clamp_pan(FROM_TOP, (400., 200.), (400., 300.)), (0., 0.));
        // Zooming from there stays finite.
        let pan = clamp_pan(FROM_TOP, (400., 1000.), (400., 300.));
        let z = zoom_about(pan, (0., 0.), 1.0, 2.0);
        assert!(z.0.is_finite() && z.1.is_finite());
    }

    #[test]
    fn zooming_keeps_the_spot_under_the_pointer() {
        // The pointer is 100 right of the middle; the picture's spot there is (100 - 0) / 1 = 100
        // from its middle. At 2× it must still be under the pointer: pan + 100 × 2 = 100.
        let pan = zoom_about((0., 0.), (100., 0.), 1.0, 2.0);
        assert_eq!(pan, (-100., 0.));
        // From the middle, nothing moves.
        assert_eq!(zoom_about((30., 10.), (0., 0.), 1.0, 2.0), (60., 20.));
    }

    #[test]
    fn natural_size_is_the_headers_in_the_decoded_shape() {
        // Shrunk from 4000×3000 to 2000×1500.
        assert_eq!(
            natural_size(Some((4000, 3000)), Some((2000., 1500.))),
            Some((4000., 3000.))
        );
        // A header from before a turn: the decoded shape wins.
        assert_eq!(
            natural_size(Some((4000, 3000)), Some((1500., 2000.))),
            Some((3000., 4000.))
        );
        assert_eq!(natural_size(None, Some((10., 5.))), Some((10., 5.)));
        assert_eq!(natural_size(Some((7, 3)), None), Some((7., 3.)));
        assert_eq!(natural_size(None, None), None);
    }

    #[test]
    fn the_original_is_wanted_past_the_shrunk_copy() {
        let (nat, dec) = ((4000., 3000.), (2000., 1500.));
        assert!(!too_soft(nat, dec, 0.5));
        assert!(too_soft(nat, dec, 1.0));
        // Not shrunk: nothing better to load.
        assert!(!too_soft(nat, nat, 8.0));
    }

    #[test]
    fn a_pictures_details_say_what_is_known() {
        assert_eq!(
            picture_facts(
                "pano.JPG",
                Some((39974, 1600)),
                Some((14 << 20, 0)),
                Some((3, 120)),
                0.0625,
            ),
            [
                "39974 × 1600",
                "64.0 MP",
                "JPG",
                "14.0 MB",
                "3 of 120",
                "6%"
            ]
        );
        assert_eq!(picture_facts("x", None, None, None, 1.), ["100%"]);
    }

    #[test]
    fn the_step_areas_leave_the_middle_200_px() {
        assert_eq!(step_zone(1000.), 400.);
        assert_eq!(step_zone(250.), 48.);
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
