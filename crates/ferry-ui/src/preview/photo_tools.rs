//! A picture's tools beyond zoom and turns: its details and histogram, the colour under the
//! pointer, the magnifier, the slideshow, the strip of pictures full screen, an animated GIF's
//! frames one at a time, what's behind it full screen, turning and saving it, cropping or
//! resizing it into a copy, drawing it in tiles past what one texture holds, and making it the
//! desktop picture.

use super::pictures::{bgra_render, turn};
use super::*;
use ferry_core::preview::photo;
use std::time::Duration;

/// The slideshow's choices of seconds a picture.
pub const SLIDE_SECS: [u32; 4] = [2, 4, 7, 10];
/// The shares a copy can be resized to.
pub const SCALES: [f32; 4] = [1.0, 0.75, 0.5, 0.25];
/// The magnifier's side, and how much more it zooms than the picture.
const LOUPE: f32 = 200.;
const LOUPE_ZOOM: f32 = 3.;
/// The details panel's width.
const PANEL_W: f32 = 270.;

/// What's behind a picture full screen.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Backdrop {
    Black,
    Grey,
    White,
    Checker,
}

pub const BACKDROPS: [Backdrop; 4] = [
    Backdrop::Black,
    Backdrop::Grey,
    Backdrop::White,
    Backdrop::Checker,
];

impl Backdrop {
    pub fn from_pref(s: &str) -> Self {
        match s {
            "grey" => Backdrop::Grey,
            "white" => Backdrop::White,
            "checker" => Backdrop::Checker,
            _ => Backdrop::Black,
        }
    }

    pub fn pref(self) -> &'static str {
        match self {
            Backdrop::Black => "black",
            Backdrop::Grey => "grey",
            Backdrop::White => "white",
            Backdrop::Checker => "checker",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Backdrop::Black => "Black",
            Backdrop::Grey => "Grey",
            Backdrop::White => "White",
            Backdrop::Checker => "Checkerboard",
        }
    }

    /// The one after it, as B goes round them.
    pub fn next(self) -> Self {
        let k = BACKDROPS.iter().position(|b| *b == self).unwrap_or(0);
        BACKDROPS[(k + 1) % BACKDROPS.len()]
    }
}

/// The slideshow's seconds a picture, as set.
pub fn slide_secs(p: &crate::settings::Prefs) -> u32 {
    if p.slide_secs == 0 {
        4
    } else {
        p.slide_secs
    }
}

/// The place the slideshow goes to after `place` of `n`: the next, the first after the last, or
/// (shuffled) any other, picked with `roll`.
pub fn slide_next(place: usize, n: usize, shuffle: bool, roll: u64) -> usize {
    if n <= 1 {
        return 1;
    }
    if shuffle {
        // Any but the one shown: one of the n - 1 others.
        let k = (roll % (n as u64 - 1)) as usize + 1;
        return if k >= place { k + 1 } else { k };
    }
    if place >= n {
        1
    } else {
        place + 1
    }
}

/// A number that's different each time, for the shuffled slideshow.
fn roll() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    let t = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos() as u64);
    let mut x = (t ^ N.fetch_add(0x9E37_79B9_7F4A_7C15, Ordering::Relaxed)) | 1;
    x ^= x << 13;
    x ^= x >> 7;
    x ^= x << 17;
    x
}

/// The size of a copy cut to `crop` (shares of the picture) and scaled by `scale`.
pub fn copy_size(nat: (f32, f32), crop: Option<[f32; 4]>, scale: f32) -> (u32, u32) {
    let [_, _, w, h] = crop.unwrap_or([0., 0., 1., 1.]);
    (
        (nat.0 * w * scale).round().max(1.) as u32,
        (nat.1 * h * scale).round().max(1.) as u32,
    )
}

/// The crop dragged from `a` to `b` (shares of the picture), as left, top, width and height.
pub fn crop_between(a: (f32, f32), b: (f32, f32)) -> [f32; 4] {
    let (x0, x1) = (a.0.min(b.0), a.0.max(b.0));
    let (y0, y1) = (a.1.min(b.1), a.1.max(b.1));
    [x0, y0, x1 - x0, y1 - y0]
}

/// The folder an app path is in, and the path of `name` beside it.
fn beside(path: &str, name: &str) -> String {
    match path.rsplit_once('/') {
        Some(("", _)) | None => format!("/{name}"),
        Some((dir, _)) => format!("{dir}/{name}"),
    }
}

/// Cropping: the part kept (shares of the picture as drawn: left, top, width, height), where a
/// drag began, and the share the copy is resized to.
pub(super) struct Crop {
    pub rect: Option<[f32; 4]>,
    pub from: Option<(f32, f32)>,
    pub scale: f32,
}

/// A picture too big for one texture, in tiles: the turns they're made at, the whole size, and
/// each tile with its place.
pub(super) struct Tiles {
    pub turns: u8,
    pub size: (u32, u32),
    pub list: Vec<(u32, u32, Arc<gpui::RenderImage>)>,
}

/// The tools' state.
#[derive(Default)]
pub(super) struct Tools {
    /// The details panel (I), the file's details (for its path) and the histogram (for the
    /// pixels drawn, by their address), and what's being read for them.
    pub details: bool,
    pub facts: Option<(String, Vec<(&'static str, String)>)>,
    pub facts_for: Option<String>,
    pub hist: Option<(usize, Arc<photo::Histogram>)>,
    pub hist_for: Option<usize>,
    /// The magnifier (M), and where the pointer is on the window while it's over the picture.
    pub loupe: bool,
    pub pointer: Option<(f32, f32)>,
    /// The slideshow running, by its run.
    pub slide: Option<u64>,
    pub slide_run: u64,
    /// The pictures around this one (the first's place, from 1), and their thumbnails as read
    /// (None: none to show).
    pub strip: (usize, Vec<Entry>),
    pub strip_thumbs: std::collections::HashMap<String, Option<Arc<gpui::RenderImage>>>,
    pub strip_reading: bool,
    /// An animated GIF paused: the frame shown, the turns it's drawn at, and its pixels.
    pub frame: Option<(usize, u8, Arc<gpui::RenderImage>)>,
    pub crop: Option<Crop>,
    /// What just happened (an error when true), and which note it is, to take it away later.
    pub note: Option<(String, bool)>,
    pub note_run: u64,
    /// A save under way.
    pub busy: bool,
    /// The More menu, where it was asked for.
    pub menu: Option<gpui::Point<gpui::Pixels>>,
    pub tiles: Option<Tiles>,
    pub tiling: bool,
    pub tiles_failed: bool,
}

impl Preview {
    /// Whether there's a picture before and after this one in the folder (both, when its place
    /// isn't known: in a ZIP).
    pub(super) fn can_step(&self) -> (bool, bool) {
        match self.place {
            Some((i, n)) if self.context.is_none() && self.zip_showing.is_none() => (i > 1, i < n),
            _ => (true, true),
        }
    }

    /// Where the picture is drawn on its stage: left, top, width, height.
    pub(super) fn pic_rect(&self, cx: &gpui::App) -> Option<(f32, f32, f32, f32)> {
        let (w, h) = self.nat?;
        let (sw, sh) = self.stage.get();
        if sw <= 0. || sh <= 0. {
            return None;
        }
        let z = self.current_zoom(cx);
        let pad = if self.full { 0. } else { PAD };
        let (cw, ch) = (w * z, h * z);
        Some((
            pad + (self.room.0 - cw) / 2. + self.pan.0,
            pad + (self.room.1 - ch) / 2. + self.pan.1,
            cw,
            ch,
        ))
    }

    /// The pixels drawn: a paused GIF's frame, the turned copy, or the picture.
    fn drawn(&self) -> Option<Arc<gpui::RenderImage>> {
        if let Some((_, _, f)) = &self.tools.frame {
            return Some(f.clone());
        }
        if let Some((_, r)) = &self.turned {
            return Some(r.clone());
        }
        self.pic_render.clone()
    }

    /// A point on the window as a share of the picture across and down (outside it: below 0 or
    /// over 1).
    fn share_at(&self, p: (f32, f32), cx: &gpui::App) -> Option<(f32, f32)> {
        let (left, top, cw, ch) = self.pic_rect(cx)?;
        let (ox, oy) = self.stage_at.get();
        Some(((p.0 - ox - left) / cw, (p.1 - oy - top) / ch))
    }

    /// The colour under the pointer and the pixel it's at (in the picture's own size).
    fn colour_under(&self, cx: &gpui::App) -> Option<([u8; 3], (u32, u32))> {
        let (fx, fy) = self.share_at(self.tools.pointer?, cx)?;
        if !(0.0..1.0).contains(&fx) || !(0.0..1.0).contains(&fy) {
            return None;
        }
        let r = self.drawn()?;
        let s = r.size(0);
        let (w, h) = (s.width.0.max(0) as usize, s.height.0.max(0) as usize);
        let (x, y) = ((fx * w as f32) as usize, (fy * h as f32) as usize);
        let at = (y.min(h.saturating_sub(1)) * w + x.min(w.saturating_sub(1))) * 4;
        let px = r.as_bytes(0)?.get(at..at + 3)?;
        let nat = self.nat?;
        Some((
            [px[2], px[1], px[0]],
            ((fx * nat.0) as u32, (fy * nat.1) as u32),
        ))
    }

    /// The pointer moved over the picture: kept for the magnifier, the colour under it and a
    /// crop being dragged.
    pub(super) fn pointer_moved(&mut self, ev: &gpui::MouseMoveEvent, cx: &mut Context<Self>) {
        let p = (f32::from(ev.position.x), f32::from(ev.position.y));
        self.tools.pointer = Some(p);
        if self.tools.loupe || self.tools.details {
            cx.notify();
        }
    }

    /// Shows a note over the picture for a few seconds.
    pub(super) fn set_note(&mut self, words: String, error: bool, cx: &mut Context<Self>) {
        self.tools.note = Some((words, error));
        self.tools.note_run += 1;
        let run = self.tools.note_run;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(5)).await;
            let _ = this.update(cx, |this, cx| {
                if this.tools.note_run == run {
                    this.tools.note = None;
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// Frees what the tools made for the picture shown, before another is shown.
    pub(super) fn forget_tools(&mut self) {
        if let Some((_, _, f)) = self.tools.frame.take() {
            self.doomed.push(f);
        }
        if let Some(t) = self.tools.tiles.take() {
            self.doomed.extend(t.list.into_iter().map(|x| x.2));
        }
        self.tools.tiles_failed = false;
        self.tools.hist = None;
    }

    /// The keys for the tools; whether it was one.
    pub(super) fn tool_keys(
        &mut self,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        match key {
            "i" => self.toggle_details(cx),
            "m" => {
                self.tools.loupe = !self.tools.loupe;
                cx.notify();
            }
            "s" => self.toggle_slideshow(window, cx),
            "b" => {
                let mut p = crate::settings::prefs(cx);
                p.pic_bg = Backdrop::from_pref(&p.pic_bg).next().pref().into();
                self.set_prefs(p, cx);
            }
            "c" => self.start_crop(cx),
            "enter" if self.tools.crop.is_some() => self.save_copy(cx),
            "space" if self.animated().is_some() => self.toggle_gif(cx),
            "," if self.tools.frame.is_some() => self.step_frame(-1, cx),
            "." if self.tools.frame.is_some() => self.step_frame(1, cx),
            _ => return false,
        }
        true
    }

    pub(super) fn toggle_details(&mut self, cx: &mut Context<Self>) {
        self.tools.details = !self.tools.details;
        cx.notify();
    }

    /// While the details show: the file's details and the histogram, read when they aren't yet.
    pub(super) fn want_details(&mut self, cx: &mut Context<Self>) {
        if !self.tools.details || !matches!(self.shown, Shown::Picture(..)) {
            return;
        }
        if let Some(r) = self.drawn() {
            let key = Arc::as_ptr(&r) as usize;
            if self.tools.hist.as_ref().map(|h| h.0) != Some(key)
                && self.tools.hist_for != Some(key)
            {
                self.tools.hist_for = Some(key);
                cx.spawn(async move |this, cx| {
                    let h = cx
                        .background_executor()
                        .spawn(async move { r.as_bytes(0).map(photo::histogram) })
                        .await;
                    let _ = this.update(cx, |this, cx| {
                        if this.tools.hist_for == Some(key) {
                            this.tools.hist_for = None;
                        }
                        if let Some(h) = h {
                            this.tools.hist = Some((key, Arc::new(h)));
                            cx.notify();
                        }
                    });
                })
                .detach();
            }
        }
        let Some((_, dev, e)) = self.last.clone() else {
            return;
        };
        let read = self.tools.facts.as_ref().is_some_and(|f| f.0 == e.path)
            || self.tools.facts_for.as_ref() == Some(&e.path);
        if read || self.context.is_some() || self.zip_showing.is_some() {
            return;
        }
        self.tools.facts_for = Some(e.path.clone());
        cx.spawn(async move |this, cx| {
            let path = e.path.clone();
            let facts = cx
                .background_executor()
                .spawn(async move {
                    dev.read_range(&e.path, 0, e.size.min(photo::DETAILS_HEAD))
                        .map(|head| photo::details(&head))
                        .unwrap_or_default()
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.tools.facts_for = None;
                this.tools.facts = Some((path, facts));
                cx.notify();
            });
        })
        .detach();
    }

    /// The details panel, over the picture's right side: the camera's details, the histogram
    /// and the colour under the pointer.
    pub(super) fn details_panel(&self, t: Theme, cx: &gpui::App) -> Option<AnyElement> {
        if !self.tools.details {
            return None;
        }
        let path = self.last.as_ref().map(|l| l.2.path.clone());
        let facts = self
            .tools
            .facts
            .as_ref()
            .filter(|f| Some(&f.0) == path.as_ref())
            .map(|f| f.1.clone());
        let hist = self
            .drawn()
            .map(|r| Arc::as_ptr(&r) as usize)
            .and_then(|k| self.tools.hist.as_ref().filter(|h| h.0 == k))
            .map(|h| h.1.clone());
        let row = |label: SharedString, value: SharedString| {
            div()
                .flex()
                .flex_row()
                .gap_2()
                .child(
                    div()
                        .w(px(92.))
                        .flex_none()
                        .text_color(t.subtle)
                        .child(label),
                )
                .child(div().flex_1().min_w_0().text_color(t.text).child(value))
        };
        let mut rows: Vec<AnyElement> = vec![];
        match facts {
            Some(f) if !f.is_empty() => {
                rows.extend(
                    f.into_iter()
                        .map(|(k, v)| row(k.into(), v.into()).into_any_element()),
                );
            }
            Some(_) => rows.push(
                div()
                    .text_color(t.subtle)
                    .child("No camera details in this file.")
                    .into_any_element(),
            ),
            None if self.context.is_some() || self.zip_showing.is_some() => {}
            None => rows.push(
                div()
                    .text_color(t.subtle)
                    .child("Reading…")
                    .into_any_element(),
            ),
        }
        let colour = self.colour_under(cx).map(|([r, g, b], (x, y))| {
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .size(px(14.))
                        .flex_none()
                        .rounded(crate::theme::size::r4())
                        .border_1()
                        .border_color(t.line_strong)
                        .bg(gpui::rgb((r as u32) << 16 | (g as u32) << 8 | b as u32)),
                )
                .child(
                    div()
                        .text_color(t.text)
                        .child(format!("#{r:02X}{g:02X}{b:02X}  ·  {r}, {g}, {b}")),
                )
                .child(div().text_color(t.subtle).child(format!("at {x}, {y}")))
        });
        Some(
            div()
                .id("pic-details")
                .occlude()
                .absolute()
                .top(px(if self.full { 64. } else { 8. }))
                .right(px(8.))
                .w(px(PANEL_W))
                .max_h(px((self.stage.get().1 - 16.).max(120.)))
                .overflow_y_scroll()
                .p_3()
                .flex()
                .flex_col()
                .gap_1p5()
                .rounded(crate::theme::size::r12())
                .bg(t.overlay)
                .shadow(t.floating())
                .text_xs()
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(t.text)
                        .child("Details"),
                )
                .children(rows)
                .child(div().pt_1().child(histogram_view(hist, t)))
                .child(match colour {
                    Some(c) => c.into_any_element(),
                    None => div()
                        .text_color(t.subtle)
                        .child("Point at the picture to see a colour.")
                        .into_any_element(),
                })
                .into_any_element(),
        )
    }

    /// The magnifier: the part of the picture under the pointer, larger, in a box beside it.
    pub(super) fn loupe_view(
        &self,
        source: gpui::ImageSource,
        t: Theme,
        cx: &gpui::App,
    ) -> Option<AnyElement> {
        if !self.tools.loupe {
            return None;
        }
        let p = self.tools.pointer?;
        let (fx, fy) = self.share_at(p, cx)?;
        if !(0.0..=1.0).contains(&fx) || !(0.0..=1.0).contains(&fy) {
            return None;
        }
        let (_, _, cw, ch) = self.pic_rect(cx)?;
        let (ox, oy) = self.stage_at.get();
        let (sx, sy) = (p.0 - ox, p.1 - oy);
        let (lw, lh) = (cw * LOUPE_ZOOM, ch * LOUPE_ZOOM);
        let half = LOUPE / 2.;
        Some(
            div()
                .absolute()
                .left(px(sx - half))
                .top(px(sy - half))
                .size(px(LOUPE))
                .overflow_hidden()
                .rounded(crate::theme::size::r12())
                .border_2()
                .border_color(gpui::white())
                .shadow(t.floating())
                .bg(gpui::black())
                .child(
                    img(source)
                        .absolute()
                        .left(px(half - fx * lw))
                        .top(px(half - fy * lh))
                        .w(px(lw))
                        .h(px(lh))
                        .object_fit(ObjectFit::Fill),
                )
                .into_any_element(),
        )
    }

    /// A note over the picture.
    pub(super) fn note_view(&self, t: Theme) -> Option<AnyElement> {
        let (words, error) = self.tools.note.clone()?;
        Some(
            div()
                .absolute()
                .top(px(if self.full { 64. } else { 8. }))
                .left_0()
                .right_0()
                .flex()
                .justify_center()
                .child(
                    div()
                        .px_3()
                        .py_1()
                        .rounded(crate::theme::size::r8())
                        .bg(t.overlay)
                        .shadow(t.floating())
                        .text_sm()
                        .text_color(if error { t.danger } else { t.text })
                        .child(words),
                )
                .into_any_element(),
        )
    }

    /// Starts the slideshow (full screen), or stops it.
    pub(super) fn toggle_slideshow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tools.slide.take().is_some() {
            cx.notify();
            return;
        }
        if !self.full {
            self.set_full(true, window, cx);
        }
        self.tools.slide_run += 1;
        let run = self.tools.slide_run;
        self.tools.slide = Some(run);
        cx.spawn(async move |this, cx| loop {
            let secs = this
                .update(cx, |_, cx| slide_secs(crate::settings::prefs_ref(cx)))
                .unwrap_or(4);
            cx.background_executor()
                .timer(Duration::from_secs(secs as u64))
                .await;
            let go = this
                .update(cx, |this, cx| {
                    if this.tools.slide != Some(run) {
                        return false;
                    }
                    if !this.full {
                        this.tools.slide = None;
                        cx.notify();
                        return false;
                    }
                    let shuffle = crate::settings::prefs_ref(cx).slide_shuffle;
                    match this.place {
                        Some((i, n)) if this.context.is_none() => {
                            let to = slide_next(i, n, shuffle, roll());
                            if to == i + 1 {
                                cx.emit(PreviewEvent::Step(1));
                            } else {
                                cx.emit(PreviewEvent::GoTo(to));
                            }
                        }
                        _ => cx.emit(PreviewEvent::Step(1)),
                    }
                    true
                })
                .unwrap_or(false);
            if !go {
                break;
            }
        })
        .detach();
        cx.notify();
    }

    /// The pictures around this one, for the full screen strip; their thumbnails no longer in it
    /// are freed.
    pub(super) fn set_strip(&mut self, strip: (usize, Vec<Entry>)) {
        let keep: std::collections::HashSet<&str> =
            strip.1.iter().map(|e| e.path.as_str()).collect();
        let gone: Vec<String> = self
            .tools
            .strip_thumbs
            .keys()
            .filter(|p| !keep.contains(p.as_str()))
            .cloned()
            .collect();
        for p in gone {
            if let Some(Some(r)) = self.tools.strip_thumbs.remove(&p) {
                self.doomed.push(r);
            }
        }
        self.tools.strip = strip;
    }

    /// Full screen, the strip's thumbnails are read, one after the other.
    pub(super) fn want_strip(&mut self, cx: &mut Context<Self>) {
        if !self.full || self.tools.strip_reading {
            return;
        }
        let Some((key, dev, _)) = self.last.clone() else {
            return;
        };
        let allowed = key == "mac" || crate::settings::prefs_ref(cx).phone_thumbs;
        let wanted: Vec<Entry> = self
            .tools
            .strip
            .1
            .iter()
            .filter(|e| !self.tools.strip_thumbs.contains_key(&e.path))
            .cloned()
            .collect();
        if wanted.is_empty() {
            return;
        }
        if !allowed {
            for e in wanted {
                self.tools.strip_thumbs.insert(e.path, None);
            }
            return;
        }
        self.tools.strip_reading = true;
        let svg = cx.svg_renderer();
        cx.spawn(async move |this, cx| {
            for e in wanted {
                let (k, d, s, e2) = (key.clone(), dev.clone(), svg.clone(), e.clone());
                let made = cx
                    .background_executor()
                    .spawn(async move {
                        loading::thumb_image(&k, &d, &e2).and_then(|i| i.to_image_data(s).ok())
                    })
                    .await;
                let go = this
                    .update(cx, |this, cx| {
                        let wanted = this.tools.strip.1.iter().any(|x| x.path == e.path);
                        if wanted {
                            this.tools.strip_thumbs.insert(e.path.clone(), made);
                            cx.notify();
                        } else if let Some(r) = made {
                            this.doomed.push(r);
                        }
                        this.full
                    })
                    .unwrap_or(false);
                if !go {
                    break;
                }
            }
            let _ = this.update(cx, |this, cx| {
                this.tools.strip_reading = false;
                this.want_strip(cx);
            });
        })
        .detach();
    }

    /// Full screen, the pictures around this one, the one shown marked; a click shows one.
    pub(super) fn strip_view(
        &self,
        t: Theme,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Stateful<gpui::Div>> {
        let (first, entries) = &self.tools.strip;
        let current = self.place?.0;
        if entries.len() < 2 || self.context.is_some() {
            return None;
        }
        let cells = entries.iter().enumerate().map(|(k, e)| {
            let place = first + k;
            let thumb = self.tools.strip_thumbs.get(&e.path).cloned().flatten();
            let tip = SharedString::from(e.name.clone());
            div()
                .id(("pic-strip", k))
                .flex_none()
                .w(px(64.))
                .h(px(48.))
                .rounded(crate::theme::size::r6())
                .overflow_hidden()
                .border_2()
                .border_color(if place == current {
                    t.accent
                } else {
                    gpui::transparent_black().into()
                })
                .bg(t.hover)
                .cursor_pointer()
                .child(match thumb {
                    Some(r) => img(r)
                        .size_full()
                        .object_fit(ObjectFit::Cover)
                        .into_any_element(),
                    None => div().into_any_element(),
                })
                .tooltip(move |_, cx| crate::widgets::Tip::view(tip.clone(), cx))
                .on_click(cx.listener(move |_, _, _, cx| cx.emit(PreviewEvent::GoTo(place))))
        });
        Some(
            div()
                .id("pic-strip")
                .occlude()
                .max_w_full()
                .overflow_hidden()
                .flex()
                .flex_row()
                .justify_center()
                .gap_1()
                .p_1()
                .rounded(crate::theme::size::r12())
                .bg(t.overlay)
                .shadow(t.floating())
                .children(cells),
        )
    }

    /// An animated picture's frame count (GIF), when it has more than one.
    pub(super) fn animated(&self) -> Option<usize> {
        let r = self.pic_render.as_ref()?;
        (r.frame_count() > 1).then(|| r.frame_count())
    }

    /// Pauses an animated GIF on its first frame, or plays it again.
    pub(super) fn toggle_gif(&mut self, cx: &mut Context<Self>) {
        if let Some((_, _, f)) = self.tools.frame.take() {
            self.doomed.push(f);
            cx.notify();
        } else {
            self.show_frame(0, cx);
        }
    }

    /// Shows the frame `by` frames on from the paused one.
    pub(super) fn step_frame(&mut self, by: isize, cx: &mut Context<Self>) {
        let (Some(n), Some((i, _, _))) = (self.animated(), &self.tools.frame) else {
            return;
        };
        let to = (*i as isize + by).rem_euclid(n as isize) as usize;
        self.show_frame(to, cx);
    }

    /// Shows frame `i` of the animated picture, still, turned as the picture is.
    pub(super) fn show_frame(&mut self, i: usize, cx: &mut Context<Self>) {
        let Some(r) = self.pic_render.clone() else {
            return;
        };
        let n = r.frame_count();
        if n < 2 {
            return;
        }
        let i = i % n;
        let s = r.size(i);
        let one = r.as_bytes(i).and_then(|b| {
            image::RgbaImage::from_raw(
                u32::try_from(s.width.0).ok()?,
                u32::try_from(s.height.0).ok()?,
                b.to_vec(),
            )
        });
        let Some(one) = one else {
            return;
        };
        // The bytes are in GPUI's order already: kept as they are.
        let still = gpui::RenderImage::new(vec![image::Frame::new(one)]);
        let still = if self.turns.is_multiple_of(4) {
            Some(still)
        } else {
            turn(&still, self.turns)
        };
        if let Some(still) = still {
            if let Some((_, _, old)) = self.tools.frame.replace((i, self.turns, Arc::new(still))) {
                self.doomed.push(old);
            }
        }
        cx.notify();
    }

    /// The file shown, when it's one the tools can change: on the device, not in a ZIP.
    fn own_file(&self) -> Option<(String, Arc<Device>, Entry)> {
        if self.context.is_some() || self.zip_showing.is_some() {
            return None;
        }
        self.last.clone().filter(|l| !l.2.dir)
    }

    /// Whether the picture shown can be turned and saved: a JPEG (its EXIF orientation alone
    /// changes), PNG, WebP or BMP.
    pub(super) fn can_save_turn(&self) -> bool {
        !self.turns.is_multiple_of(4)
            && !self.tools.busy
            && self.own_file().is_some_and(|l| {
                matches!(
                    ext(&l.2.name).as_str(),
                    "jpg" | "jpeg" | "png" | "webp" | "bmp"
                )
            })
    }

    /// Saves the picture turned as it's shown, over the file (with a backup, as every write).
    pub(super) fn save_turned(&mut self, cx: &mut Context<Self>) {
        if !self.can_save_turn() {
            return;
        }
        let Some((_, dev, e)) = self.own_file() else {
            return;
        };
        let turns = self.turns;
        self.tools.busy = true;
        cx.spawn(async move |this, cx| {
            let done = cx
                .background_executor()
                .spawn(async move {
                    let (data, version) = dev.read(&e.path).map_err(|e| e.to_string())?;
                    let out = photo::turned(&data, turns)?;
                    dev.write(&e.path, &out, Some(&version), false)
                        .map_err(|e| e.to_string())
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.tools.busy = false;
                match done {
                    Ok(w) => {
                        this.turns = 0;
                        this.clear_turned();
                        let words = if w.backup.is_some() {
                            "Saved turned. The file before is in Backups."
                        } else {
                            "Saved turned."
                        };
                        this.set_note(words.into(), false, cx);
                        this.showing = None;
                        this.load(cx);
                        cx.emit(PreviewEvent::Changed);
                    }
                    Err(why) => this.set_note(format!("Couldn't save: {why}"), true, cx),
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// Whether the picture can be cropped or resized into a copy.
    pub(super) fn can_edit_copy(&self) -> bool {
        !self.tools.busy
            && self.own_file().is_some_and(|l| {
                !is_heif(&l.2.name)
                    && !matches!(picture_format(&l.2.name), Some(ImageFormat::Svg) | None)
            })
    }

    /// Starts cropping: a drag on the picture marks what's kept.
    pub(super) fn start_crop(&mut self, cx: &mut Context<Self>) {
        if !self.can_edit_copy() {
            return;
        }
        self.tools.crop = Some(Crop {
            rect: None,
            from: None,
            scale: 1.0,
        });
        cx.notify();
    }

    /// A press while cropping: a new crop starts there.
    pub(super) fn crop_press(
        &mut self,
        at: gpui::Point<gpui::Pixels>,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.tools.crop.is_none() {
            return false;
        }
        let share = self.share_at((f32::from(at.x), f32::from(at.y)), cx);
        if let (Some(c), Some((x, y))) = (self.tools.crop.as_mut(), share) {
            let p = (x.clamp(0., 1.), y.clamp(0., 1.));
            c.from = Some(p);
            c.rect = Some([p.0, p.1, 0., 0.]);
            cx.notify();
        }
        true
    }

    /// The pointer moved with the button down while cropping.
    pub(super) fn crop_drag(
        &mut self,
        at: gpui::Point<gpui::Pixels>,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(from) = self.tools.crop.as_ref().and_then(|c| c.from) else {
            return self.tools.crop.is_some();
        };
        let share = self.share_at((f32::from(at.x), f32::from(at.y)), cx);
        if let (Some(c), Some((x, y))) = (self.tools.crop.as_mut(), share) {
            c.rect = Some(crop_between(from, (x.clamp(0., 1.), y.clamp(0., 1.))));
            cx.notify();
        }
        true
    }

    /// The button let go while cropping: a crop too small to see is none.
    pub(super) fn crop_up(&mut self) {
        if let Some(c) = self.tools.crop.as_mut() {
            c.from = None;
            if c.rect.is_some_and(|r| r[2] < 0.005 || r[3] < 0.005) {
                c.rect = None;
            }
        }
    }

    /// While cropping, the parts left out are darkened and the crop outlined.
    pub(super) fn crop_overlay(&self, t: Theme, cx: &gpui::App) -> Vec<AnyElement> {
        let (Some(c), Some((left, top, cw, ch))) = (&self.tools.crop, self.pic_rect(cx)) else {
            return vec![];
        };
        let Some([x, y, w, h]) = c.rect else {
            return vec![];
        };
        let (x0, y0) = (left + x * cw, top + y * ch);
        let (x1, y1) = (x0 + w * cw, y0 + h * ch);
        let shade = |l: f32, t_: f32, w: f32, h: f32| {
            div()
                .absolute()
                .left(px(l))
                .top(px(t_))
                .w(px(w.max(0.)))
                .h(px(h.max(0.)))
                .bg(gpui::hsla(0., 0., 0., 0.5))
                .into_any_element()
        };
        vec![
            shade(left, top, cw, y0 - top),
            shade(left, y1, cw, top + ch - y1),
            shade(left, y0, x0 - left, y1 - y0),
            shade(x1, y0, left + cw - x1, y1 - y0),
            div()
                .absolute()
                .left(px(x0))
                .top(px(y0))
                .w(px(x1 - x0))
                .h(px(y1 - y0))
                .border_2()
                .border_color(t.accent)
                .into_any_element(),
        ]
    }

    /// While cropping: what to do, the size the copy will be, and Save a copy or Cancel.
    pub(super) fn crop_bar(
        &self,
        t: Theme,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Stateful<gpui::Div>> {
        let c = self.tools.crop.as_ref()?;
        let size = self.nat.map(|n| copy_size(n, c.rect, c.scale));
        let scales = SCALES.iter().enumerate().map(|(k, s)| {
            let s = *s;
            crate::widgets::word_button(
                ("pic-crop-scale", k),
                None,
                format!("{:.0}%", s * 100.),
                (c.scale - s).abs() < 0.001,
                t,
                cx.listener(move |this, _, _, cx| {
                    if let Some(c) = this.tools.crop.as_mut() {
                        c.scale = s;
                        cx.notify();
                    }
                }),
            )
        });
        Some(
            div()
                .id("pic-crop-bar")
                .occlude()
                .flex()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap_2()
                .px_2()
                .py_1p5()
                .rounded(crate::theme::size::r12())
                .bg(t.overlay)
                .shadow(t.floating())
                .text_sm()
                .child(div().text_color(t.muted).child(if c.rect.is_none() {
                    "Drag across the picture to crop it."
                } else {
                    "Drag again to change the crop."
                }))
                .children(scales)
                .children(size.map(|(w, h)| div().text_color(t.subtle).child(format!("{w} × {h}"))))
                .child(crate::widgets::word_button(
                    "pic-crop-save",
                    Some(Icon::Save),
                    "Save a copy",
                    true,
                    t,
                    cx.listener(|this, _, _, cx| this.save_copy(cx)),
                ))
                .child(crate::widgets::word_button(
                    "pic-crop-cancel",
                    None,
                    "Cancel",
                    false,
                    t,
                    cx.listener(|this, _, _, cx| {
                        this.tools.crop = None;
                        cx.notify();
                    }),
                )),
        )
    }

    /// Saves the picture, turned, cropped and resized as set, as a new file beside it: never
    /// over one.
    pub(super) fn save_copy(&mut self, cx: &mut Context<Self>) {
        let Some(c) = self.tools.crop.as_ref() else {
            return;
        };
        if !self.can_edit_copy() {
            return;
        }
        let Some((_, dev, e)) = self.own_file() else {
            return;
        };
        let edit = photo::Edit {
            turns: self.turns,
            crop: c.rect,
            scale: c.scale,
        };
        self.tools.busy = true;
        cx.spawn(async move |this, cx| {
            let done = cx
                .background_executor()
                .spawn(async move {
                    let (data, _) = dev.read(&e.path).map_err(|e| e.to_string())?;
                    let (out, ext) = photo::edited(&data, edit)?;
                    for n in 1..1000 {
                        let name = photo::edited_name(&e.name, ext, n);
                        let path = beside(&e.path, &name);
                        if dev.stat(&path).map_err(|e| e.to_string())?.is_none() {
                            dev.write(&path, &out, None, true)
                                .map_err(|e| e.to_string())?;
                            return Ok(name);
                        }
                    }
                    Err("every name for the copy is taken".to_string())
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.tools.busy = false;
                match done {
                    Ok(name) => {
                        this.tools.crop = None;
                        this.set_note(format!("Saved a copy as {name}."), false, cx);
                        cx.emit(PreviewEvent::Changed);
                    }
                    Err(why) => this.set_note(format!("Couldn't save the copy: {why}"), true, cx),
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// Whether the picture can be the desktop picture: a file on the computer.
    pub(super) fn can_set_wallpaper(&self) -> bool {
        self.own_file().is_some_and(|l| l.0 == "mac")
    }

    /// Makes the picture the desktop picture.
    pub(super) fn set_wallpaper(&mut self, cx: &mut Context<Self>) {
        if !self.can_set_wallpaper() {
            return;
        }
        let Some((_, _, e)) = self.own_file() else {
            return;
        };
        cx.spawn(async move |this, cx| {
            let done = cx
                .background_executor()
                .spawn(async move {
                    ferry_core::platform::set_wallpaper(&ferry_core::platform::native(&e.path))
                })
                .await;
            let _ = this.update(cx, |this, cx| match done {
                Ok(()) => this.set_note("Set as the desktop picture.".into(), false, cx),
                Err(why) => this.set_note(why, true, cx),
            });
        })
        .detach();
    }

    /// Past the size one texture can hold, the picture at its own size, in tiles.
    pub(super) fn want_tiles(&mut self, turns: u8, cx: &mut Context<Self>) {
        if self.tools.tiling
            || self.tools.tiles_failed
            || self.tools.tiles.as_ref().is_some_and(|t| t.turns == turns)
        {
            return;
        }
        let Some((_, dev, e)) = self.own_file() else {
            return;
        };
        let Shown::Picture(_, _, dims) = &self.shown else {
            return;
        };
        let too_big = dims.is_none_or(|(w, h)| w as u64 * h as u64 > loading::MAX_PIXELS);
        let own = matches!(
            picture_format(&e.name),
            Some(ImageFormat::Jpeg | ImageFormat::Png | ImageFormat::Webp | ImageFormat::Bmp)
        );
        if too_big || !own {
            self.tools.tiles_failed = true;
            return;
        }
        if let Some(old) = self.tools.tiles.take() {
            self.doomed.extend(old.list.into_iter().map(|x| x.2));
        }
        self.tools.tiling = true;
        let asked = self.asked;
        cx.spawn(async move |this, cx| {
            let made = cx
                .background_executor()
                .spawn(async move {
                    let img = photo::full_size(&dev, &e.path, e.size, turns)?;
                    let size = img.dimensions();
                    let list = photo::tiles(&img, photo::TILE)
                        .into_iter()
                        .map(|(x, y, t)| (x, y, bgra_render(t)))
                        .collect();
                    Ok::<_, String>(Tiles { turns, size, list })
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.tools.tiling = false;
                if this.asked != asked {
                    return;
                }
                match made {
                    Ok(t) => this.tools.tiles = Some(t),
                    Err(_) => this.tools.tiles_failed = true,
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The tiles in view, over the picture drawn at `rect`, when they're made at `turns`.
    pub(super) fn tile_views(&self, rect: (f32, f32, f32, f32), turns: u8) -> Vec<AnyElement> {
        let Some(tiles) = self.tools.tiles.as_ref().filter(|t| t.turns == turns) else {
            return vec![];
        };
        let (left, top, cw, _) = rect;
        let (sw, sh) = self.stage.get();
        let k = cw / tiles.size.0.max(1) as f32;
        tiles
            .list
            .iter()
            .filter_map(|(x, y, r)| {
                let s = r.size(0);
                let (tw, th) = (s.width.0 as f32, s.height.0 as f32);
                // Whole pixels, a little over, so no seam shows between tiles.
                let x0 = (left + *x as f32 * k).floor();
                let y0 = (top + *y as f32 * k).floor();
                let x1 = (left + (*x as f32 + tw) * k).ceil();
                let y1 = (top + (*y as f32 + th) * k).ceil();
                (x1 > 0. && y1 > 0. && x0 < sw && y0 < sh).then(|| {
                    img(r.clone())
                        .absolute()
                        .left(px(x0))
                        .top(px(y0))
                        .w(px(x1 - x0))
                        .h(px(y1 - y0))
                        .object_fit(ObjectFit::Fill)
                        .into_any_element()
                })
            })
            .collect()
    }

    /// What's behind the picture full screen.
    pub(super) fn backdrop(&self, cx: &gpui::App) -> Backdrop {
        Backdrop::from_pref(&crate::settings::prefs_ref(cx).pic_bg)
    }

    /// The More menu: the tools, the slideshow's and full screen's settings, and the changes.
    pub(super) fn more_menu(&self, t: Theme, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        use crate::widgets::{menu_box, menu_item, separator};
        let at = self.tools.menu?;
        let tick = |on: bool| if on { Icon::Check } else { Icon::Blank };
        let p = crate::settings::prefs_ref(cx);
        let (secs, shuffle, keep) = (slide_secs(p), p.slide_shuffle, p.pic_keep_view);
        let backdrop = Backdrop::from_pref(&p.pic_bg);
        let heading = |s: &'static str| {
            div()
                .px_2()
                .pt_1p5()
                .pb_0p5()
                .text_xs()
                .text_color(t.subtle)
                .child(s)
        };
        let close = |this: &mut Preview| this.tools.menu = None;
        let mut m = menu_box(t)
            .child(menu_item(
                "pic-more-details",
                tick(self.tools.details),
                "Details",
                "I",
                true,
                t,
                cx.listener(move |this, _, _, cx| {
                    close(this);
                    this.toggle_details(cx);
                }),
            ))
            .child(menu_item(
                "pic-more-loupe",
                tick(self.tools.loupe),
                "Magnifier",
                "M",
                true,
                t,
                cx.listener(move |this, _, _, cx| {
                    close(this);
                    this.tools.loupe = !this.tools.loupe;
                    cx.notify();
                }),
            ))
            .child(menu_item(
                "pic-more-slides",
                tick(self.tools.slide.is_some()),
                "Slideshow",
                "S",
                true,
                t,
                cx.listener(move |this, _, window, cx| {
                    close(this);
                    this.toggle_slideshow(window, cx);
                }),
            ))
            .child(separator(t))
            .child(heading("Slideshow"));
        for (k, s) in SLIDE_SECS.iter().enumerate() {
            let s = *s;
            m = m.child(menu_item(
                ("pic-more-secs", k),
                tick(secs == s),
                format!("Every {s} seconds"),
                "",
                true,
                t,
                cx.listener(move |this, _, _, cx| {
                    close(this);
                    let mut p = crate::settings::prefs(cx);
                    p.slide_secs = s;
                    this.set_prefs(p, cx);
                }),
            ));
        }
        m = m
            .child(menu_item(
                "pic-more-shuffle",
                tick(shuffle),
                "In any order",
                "",
                true,
                t,
                cx.listener(move |this, _, _, cx| {
                    close(this);
                    let mut p = crate::settings::prefs(cx);
                    p.slide_shuffle = !p.slide_shuffle;
                    this.set_prefs(p, cx);
                }),
            ))
            .child(separator(t))
            .child(heading("Full screen background"));
        for (k, b) in BACKDROPS.iter().enumerate() {
            let b = *b;
            m = m.child(menu_item(
                ("pic-more-bg", k),
                tick(backdrop == b),
                b.label(),
                if k == 0 { "B" } else { "" },
                true,
                t,
                cx.listener(move |this, _, _, cx| {
                    close(this);
                    let mut p = crate::settings::prefs(cx);
                    p.pic_bg = b.pref().into();
                    this.set_prefs(p, cx);
                }),
            ));
        }
        m = m
            .child(separator(t))
            .child(menu_item(
                "pic-more-keep",
                tick(keep),
                "Keep zoom between pictures",
                "",
                true,
                t,
                cx.listener(move |this, _, _, cx| {
                    close(this);
                    let mut p = crate::settings::prefs(cx);
                    p.pic_keep_view = !p.pic_keep_view;
                    this.set_prefs(p, cx);
                }),
            ))
            .child(separator(t))
            .child(menu_item(
                "pic-more-save-turn",
                Icon::Save,
                "Save turned picture",
                "",
                self.can_save_turn(),
                t,
                cx.listener(move |this, _, _, cx| {
                    close(this);
                    this.save_turned(cx);
                }),
            ))
            .child(menu_item(
                "pic-more-crop",
                Icon::Crop,
                "Crop or resize a copy…",
                "C",
                self.can_edit_copy(),
                t,
                cx.listener(move |this, _, _, cx| {
                    close(this);
                    this.start_crop(cx);
                }),
            ))
            .child(menu_item(
                "pic-more-wallpaper",
                Icon::Desktop,
                "Set as desktop picture",
                "",
                self.can_set_wallpaper(),
                t,
                cx.listener(move |this, _, _, cx| {
                    close(this);
                    this.set_wallpaper(cx);
                }),
            ));
        Some(
            gpui::deferred(
                gpui::anchored().position(at).snap_to_window().child(
                    m.id("pic-more-menu")
                        .occlude()
                        .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                            this.tools.menu = None;
                            cx.notify();
                        })),
                ),
            )
            .with_priority(3),
        )
    }
}

/// A histogram: brightness in grey, and red, green and blue over it, in 64 bars each.
fn histogram_view(h: Option<Arc<photo::Histogram>>, t: Theme) -> AnyElement {
    const BINS: usize = 64;
    let Some(h) = h else {
        return div()
            .h(px(72.))
            .rounded(crate::theme::size::r6())
            .bg(t.hover)
            .into_any_element();
    };
    let sum = |a: &[u32; 256]| -> Vec<f32> {
        a.chunks(256 / BINS)
            .map(|c| c.iter().sum::<u32>() as f32)
            .collect()
    };
    let channels = [
        (sum(&h.l), gpui::hsla(0., 0., 0.6, 0.6)),
        (sum(&h.r), gpui::hsla(0., 0.85, 0.55, 0.45)),
        (sum(&h.g), gpui::hsla(0.33, 0.75, 0.45, 0.45)),
        (sum(&h.b), gpui::hsla(0.61, 0.85, 0.55, 0.45)),
    ];
    let top = channels
        .iter()
        .flat_map(|c| c.0.iter().copied())
        .fold(1f32, f32::max);
    gpui::canvas(
        |_, _, _| {},
        move |b, _, window, _| {
            let (w, hgt) = (f32::from(b.size.width), f32::from(b.size.height));
            let bar = w / BINS as f32;
            for (vals, color) in &channels {
                for (k, v) in vals.iter().enumerate() {
                    // A square root, so the small counts still show beside a tall peak.
                    let tall = (v / top).sqrt() * hgt;
                    if tall < 0.5 {
                        continue;
                    }
                    let at =
                        gpui::point(b.origin.x + px(k as f32 * bar), b.origin.y + px(hgt - tall));
                    window.paint_quad(gpui::fill(
                        gpui::Bounds::new(at, gpui::size(px(bar.max(1.)), px(tall))),
                        *color,
                    ));
                }
            }
        },
    )
    .w_full()
    .h(px(72.))
    .into_any_element()
}

/// A checkerboard filling what it's in, for seeing a picture's see-through parts.
pub(super) fn checkerboard() -> AnyElement {
    gpui::canvas(
        |_, _, _| {},
        |b, _, window, _| {
            const SQ: f32 = 16.;
            let light: gpui::Hsla = gpui::rgb(0xd9d9d9).into();
            let dark: gpui::Hsla = gpui::rgb(0xa6a6a6).into();
            window.paint_quad(gpui::fill(b, light));
            let (w, h) = (f32::from(b.size.width), f32::from(b.size.height));
            let (cols, rows) = ((w / SQ).ceil() as usize, (h / SQ).ceil() as usize);
            for r in 0..rows {
                for c in (r % 2..cols).step_by(2) {
                    let at = gpui::point(
                        b.origin.x + px(c as f32 * SQ),
                        b.origin.y + px(r as f32 * SQ),
                    );
                    window.paint_quad(gpui::fill(
                        gpui::Bounds::new(at, gpui::size(px(SQ), px(SQ))),
                        dark,
                    ));
                }
            }
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
    .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_slideshow_goes_round() {
        assert_eq!(slide_next(1, 3, false, 0), 2);
        assert_eq!(slide_next(3, 3, false, 0), 1);
        assert_eq!(slide_next(1, 1, true, 5), 1);
        // Shuffled: never the one shown.
        for roll in 0..20 {
            let to = slide_next(2, 4, true, roll);
            assert!((1..=4).contains(&to) && to != 2, "{to}");
        }
    }

    #[test]
    fn a_crop_is_the_box_dragged_either_way() {
        assert_eq!(
            crop_between((0.5, 0.5), (0.25, 0.75)),
            [0.25, 0.5, 0.25, 0.25]
        );
        assert_eq!(
            copy_size((4000., 3000.), Some([0., 0., 0.5, 0.5]), 0.5),
            (1000, 750)
        );
        assert_eq!(copy_size((10., 10.), None, 1.0), (10, 10));
    }

    #[test]
    fn a_copy_goes_beside_the_file() {
        assert_eq!(beside("/a/b/c.jpg", "d.jpg"), "/a/b/d.jpg");
        assert_eq!(beside("/c.jpg", "d.jpg"), "/d.jpg");
    }

    #[test]
    fn the_backdrops_go_round() {
        assert_eq!(Backdrop::from_pref(""), Backdrop::Black);
        assert_eq!(Backdrop::Checker.next(), Backdrop::Black);
        assert_eq!(Backdrop::from_pref(Backdrop::Grey.pref()), Backdrop::Grey);
    }
}
