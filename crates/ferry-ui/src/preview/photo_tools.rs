//! A picture's tools beyond zoom and turns: its details and histogram, the colour under the
//! pointer, the magnifier, the slideshow, the strip of pictures full screen, an animated GIF's
//! frames one at a time, what's behind it full screen, turning and saving it, cropping or
//! resizing it into a copy, drawing it in tiles past what one texture holds, and making it the
//! desktop picture.

use super::pictures::{bgra_render, turn, ZOOM_STEP};
use super::*;
use crate::text_field::{FieldEvent, TextField};
use ferry_core::preview::photo::{self, Resize, COPY_SIDE_MAX};
use gpui::Entity;
use std::time::Duration;

/// The slideshow's choices of seconds a picture.
pub const SLIDE_SECS: [u32; 4] = [2, 4, 7, 10];
/// The shares a copy can be resized to, in the size's menu.
pub const SCALES: [f32; 4] = [1.0, 0.75, 0.5, 0.25];
/// How near a crop's side or corner (in points) a press takes hold of it.
const REACH: f32 = 8.;
/// The side of the knobs on a crop's corners and sides.
const KNOB: f32 = 9.;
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

/// The size a copy will be.
pub fn out_size(nat: (f32, f32), crop: Option<[f32; 4]>, size: Resize) -> (u32, u32) {
    match size {
        Resize::Share(s) => copy_size(nat, crop, s),
        Resize::To(w, h) => (w, h),
    }
}

/// The side that goes with `n` to keep the ratio of `from` to `to`.
pub fn side_for(n: u32, from: u32, to: u32) -> u32 {
    ((n as f64 * to as f64 / from.max(1) as f64).round() as u32).clamp(1, COPY_SIDE_MAX)
}

/// A side typed for the copy, when it's one it can have.
pub fn typed_side(text: &str) -> Option<u32> {
    text.trim()
        .parse::<u32>()
        .ok()
        .filter(|n| (1..=COPY_SIDE_MAX).contains(n))
}

/// The crop dragged from `a` to `b` (shares of the picture), as left, top, width and height.
pub fn crop_between(a: (f32, f32), b: (f32, f32)) -> [f32; 4] {
    let (x0, x1) = (a.0.min(b.0), a.0.max(b.0));
    let (y0, y1) = (a.1.min(b.1), a.1.max(b.1));
    [x0, y0, x1 - x0, y1 - y0]
}

/// Which sides of a crop a knob moves, across and down: -1 the left (top), 1 the right
/// (bottom), 0 neither.
pub type Sides = (i8, i8);

/// What a press on a crop drawn at left, top, right, bottom takes hold of.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Hold {
    Sides(Sides),
    Inside,
    Outside,
}

/// What a press at `p` takes hold of on the crop drawn at `r` (left, top, right, bottom, in
/// points): a side or corner within `REACH` of it, else the crop to move it, else nothing.
pub fn hold_at(r: [f32; 4], p: (f32, f32)) -> Hold {
    let [x0, y0, x1, y1] = r;
    let within = p.0 >= x0 - REACH && p.0 <= x1 + REACH && p.1 >= y0 - REACH && p.1 <= y1 + REACH;
    if !within {
        return Hold::Outside;
    }
    // On a small crop both sides are near: the nearer one.
    let side = |v: f32, a: f32, b: f32| -> i8 {
        let (da, db) = ((v - a).abs(), (v - b).abs());
        match (da <= REACH, db <= REACH) {
            (true, true) if da <= db => -1,
            (true, true) => 1,
            (true, false) => -1,
            (false, true) => 1,
            _ => 0,
        }
    };
    match (side(p.0, x0, x1), side(p.1, y0, y1)) {
        (0, 0) => Hold::Inside,
        s => Hold::Sides(s),
    }
}

/// The crop `r` (shares: left, top, width, height) with the `sides` held moved to `p`; dragged
/// past the other side, it turns over.
pub fn reshaped(r: [f32; 4], sides: Sides, p: (f32, f32)) -> [f32; 4] {
    let (mut x0, mut y0, mut x1, mut y1) = (r[0], r[1], r[0] + r[2], r[1] + r[3]);
    let p = (p.0.clamp(0., 1.), p.1.clamp(0., 1.));
    match sides.0 {
        -1 => x0 = p.0,
        1 => x1 = p.0,
        _ => {}
    }
    match sides.1 {
        -1 => y0 = p.1,
        1 => y1 = p.1,
        _ => {}
    }
    crop_between((x0, y0), (x1, y1))
}

/// The crop `r` moved by `d` (shares), kept on the picture.
pub fn moved(r: [f32; 4], d: (f32, f32)) -> [f32; 4] {
    [
        (r[0] + d.0).clamp(0., (1. - r[2]).max(0.)),
        (r[1] + d.1).clamp(0., (1. - r[3]).max(0.)),
        r[2],
        r[3],
    ]
}

/// The folder an app path is in, and the path of `name` beside it.
fn beside(path: &str, name: &str) -> String {
    match path.rsplit_once('/') {
        Some(("", _)) | None => format!("/{name}"),
        Some((dir, _)) => format!("{dir}/{name}"),
    }
}

/// What a drag while cropping does: a new crop from where it began, the sides held of the crop
/// as it was, or the crop as it was moved with the pointer from where it began.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Grab {
    New((f32, f32)),
    Sides(Sides, [f32; 4]),
    Move((f32, f32), [f32; 4]),
}

/// Cropping: the part kept (shares of the picture as drawn: left, top, width, height), what a
/// drag holds, and the size the copy is made: from its menu, or typed (keeping the crop's
/// ratio, or not) in the width and height fields; which of them can't be used; and where the
/// sizes' menu is open.
pub(super) struct Crop {
    pub rect: Option<[f32; 4]>,
    pub grab: Option<Grab>,
    pub size: Resize,
    pub keep: bool,
    pub bad: (bool, bool),
    pub sizes_menu: Option<gpui::Point<gpui::Pixels>>,
    pub w: Entity<TextField>,
    pub h: Entity<TextField>,
    _subs: [gpui::Subscription; 2],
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
    /// The More menu, where it was asked for, and whether it was a right-click on the picture:
    /// then the bar's own actions come first in it.
    pub menu: Option<gpui::Point<gpui::Pixels>>,
    pub menu_on_picture: bool,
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
            "c" => self.start_crop(window, cx),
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
    pub(super) fn start_crop(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_edit_copy() || self.tools.crop.is_some() {
            return;
        }
        let (w, h) = self.nat.map_or((String::new(), String::new()), |n| {
            let (w, h) = copy_size(n, None, 1.0);
            (w.to_string(), h.to_string())
        });
        let field = |text: String, hint: &'static str, cx: &mut Context<Self>| {
            cx.new(|cx| {
                let mut f = TextField::new(&text, 0..0, cx);
                f.set_hint(hint);
                f.set_bare();
                f
            })
        };
        let (wf, hf) = (field(w, "Width", cx), field(h, "Height", cx));
        let sub =
            |f: &Entity<TextField>, across: bool, window: &mut Window, cx: &mut Context<Self>| {
                cx.subscribe_in(
                    f,
                    window,
                    move |this, _, ev: &FieldEvent, window, cx| match ev {
                        FieldEvent::Changed(text) => this.typed_size(across, text, cx),
                        FieldEvent::Submit(_) => this.save_copy(cx),
                        FieldEvent::Cancel => window.focus(&this.focus),
                    },
                )
            };
        let subs = [sub(&wf, true, window, cx), sub(&hf, false, window, cx)];
        self.tools.crop = Some(Crop {
            rect: None,
            grab: None,
            size: Resize::Share(1.0),
            keep: true,
            bad: (false, false),
            sizes_menu: None,
            w: wf,
            h: hf,
            _subs: subs,
        });
        cx.notify();
    }

    /// Whether a size field of the crop has the keyboard: keys typed there are its own.
    pub(super) fn typing_size(&self, window: &Window, cx: &gpui::App) -> bool {
        self.tools
            .crop
            .as_ref()
            .is_some_and(|c| c.w.read(cx).focused(window) || c.h.read(cx).focused(window))
    }

    /// The crop as drawn on the stage: left, top, right, bottom.
    fn crop_drawn(&self, cx: &gpui::App) -> Option<[f32; 4]> {
        let [x, y, w, h] = self.tools.crop.as_ref()?.rect?;
        let (left, top, cw, ch) = self.pic_rect(cx)?;
        let (x0, y0) = (left + x * cw, top + y * ch);
        Some([x0, y0, x0 + w * cw, y0 + h * ch])
    }

    /// A press while cropping: on a knob or side it reshapes the crop, inside it moves it, and
    /// elsewhere a new crop starts.
    pub(super) fn crop_press(
        &mut self,
        at: gpui::Point<gpui::Pixels>,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.tools.crop.is_none() {
            return false;
        }
        let p = (f32::from(at.x), f32::from(at.y));
        let (ox, oy) = self.stage_at.get();
        let hold = self
            .crop_drawn(cx)
            .map_or(Hold::Outside, |r| hold_at(r, (p.0 - ox, p.1 - oy)));
        let share = self.share_at(p, cx);
        if let (Some(c), Some((x, y))) = (self.tools.crop.as_mut(), share) {
            c.sizes_menu = None;
            c.grab = Some(match (c.rect, hold) {
                (Some(r), Hold::Sides(s)) => Grab::Sides(s, r),
                (Some(r), Hold::Inside) => Grab::Move((x, y), r),
                _ => {
                    let p = (x.clamp(0., 1.), y.clamp(0., 1.));
                    c.rect = Some([p.0, p.1, 0., 0.]);
                    Grab::New(p)
                }
            });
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
        let Some(grab) = self.tools.crop.as_ref().and_then(|c| c.grab) else {
            return self.tools.crop.is_some();
        };
        let share = self.share_at((f32::from(at.x), f32::from(at.y)), cx);
        if let (Some(c), Some((x, y))) = (self.tools.crop.as_mut(), share) {
            c.rect = Some(match grab {
                Grab::New(from) => crop_between(from, (x.clamp(0., 1.), y.clamp(0., 1.))),
                Grab::Sides(sides, r) => reshaped(r, sides, (x, y)),
                Grab::Move(from, r) => moved(r, (x - from.0, y - from.1)),
            });
            self.crop_changed(cx);
        }
        true
    }

    /// The button let go while cropping: a crop too small to see is none.
    pub(super) fn crop_up(&mut self, cx: &mut Context<Self>) {
        let Some(c) = self.tools.crop.as_mut() else {
            return;
        };
        if c.grab.take().is_some() && c.rect.is_some_and(|r| r[2] < 0.005 || r[3] < 0.005) {
            c.rect = None;
            self.crop_changed(cx);
        }
    }

    /// The crop changed: a typed size keeping the ratio follows the crop's, and the fields
    /// show the size.
    fn crop_changed(&mut self, cx: &mut Context<Self>) {
        let (Some(nat), Some(c)) = (self.nat, self.tools.crop.as_mut()) else {
            return;
        };
        if let (true, Resize::To(w, _)) = (c.keep, c.size) {
            let (cw, ch) = copy_size(nat, c.rect, 1.0);
            c.size = Resize::To(w, side_for(w, cw, ch));
        }
        let (w, h) = out_size(nat, c.rect, c.size);
        c.bad = (false, false);
        for (f, v) in [(c.w.clone(), w), (c.h.clone(), h)] {
            let v = v.to_string();
            f.update(cx, |f, cx| {
                if f.text() != v {
                    f.set_text(&v, cx)
                }
            });
        }
        cx.notify();
    }

    /// A width (`across`) or height typed: the copy is made that size, the other side following
    /// the crop's ratio when it's kept.
    fn typed_size(&mut self, across: bool, text: &str, cx: &mut Context<Self>) {
        let (Some(nat), Some(c)) = (self.nat, self.tools.crop.as_mut()) else {
            return;
        };
        let n = typed_side(text);
        if across {
            c.bad.0 = n.is_none();
        } else {
            c.bad.1 = n.is_none();
        }
        let Some(n) = n else {
            cx.notify();
            return;
        };
        let (cw, ch) = copy_size(nat, c.rect, 1.0);
        let (w, h) = out_size(nat, c.rect, c.size);
        c.size = match (across, c.keep) {
            (true, true) => Resize::To(n, side_for(n, cw, ch)),
            (true, false) => Resize::To(n, h),
            (false, true) => Resize::To(side_for(n, ch, cw), n),
            (false, false) => Resize::To(w, n),
        };
        if c.keep {
            let (other, v) = match c.size {
                Resize::To(_, h) if across => (c.h.clone(), h),
                Resize::To(w, _) => (c.w.clone(), w),
                Resize::Share(_) => return,
            };
            c.bad = (false, false);
            other.update(cx, |f, cx| f.set_text(&v.to_string(), cx));
        }
        cx.notify();
    }

    /// The copy made at a share of the crop's size, from the sizes' menu.
    fn pick_share(&mut self, s: f32, cx: &mut Context<Self>) {
        if let Some(c) = self.tools.crop.as_mut() {
            c.size = Resize::Share(s);
            self.crop_changed(cx);
        }
    }

    /// Keeps the crop's ratio for typed sizes, or stops.
    fn toggle_keep(&mut self, cx: &mut Context<Self>) {
        if let Some(c) = self.tools.crop.as_mut() {
            c.keep = !c.keep;
            self.crop_changed(cx);
        }
    }

    /// While cropping, the parts left out are darkened and the crop outlined, with knobs on its
    /// corners and sides; the pointer shows what a press there does.
    pub(super) fn crop_overlay(&self, t: Theme, cx: &gpui::App) -> Vec<AnyElement> {
        let (Some(_), Some((left, top, cw, ch))) = (&self.tools.crop, self.pic_rect(cx)) else {
            return vec![];
        };
        let Some([x0, y0, x1, y1]) = self.crop_drawn(cx) else {
            return vec![];
        };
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
        let zone = |l: f32, t_: f32, w: f32, h: f32, cursor: gpui::CursorStyle| {
            div()
                .absolute()
                .left(px(l))
                .top(px(t_))
                .w(px(w.max(0.)))
                .h(px(h.max(0.)))
                .cursor(cursor)
                .into_any_element()
        };
        let (mx, my, w, h) = ((x0 + x1) / 2., (y0 + y1) / 2., x1 - x0, y1 - y0);
        let r2 = REACH * 2.;
        use gpui::CursorStyle as C;
        let mut v = vec![
            shade(left, top, cw, y0 - top),
            shade(left, y1, cw, top + ch - y1),
            shade(left, y0, x0 - left, h),
            shade(x1, y0, left + cw - x1, h),
            div()
                .absolute()
                .left(px(x0))
                .top(px(y0))
                .w(px(w))
                .h(px(h))
                .border_2()
                .border_color(t.accent)
                .into_any_element(),
            // Where a press holds the crop, its sides, then its corners over them.
            zone(x0, y0, w, h, C::OpenHand),
            zone(x0 - REACH, y0, r2, h, C::ResizeLeftRight),
            zone(x1 - REACH, y0, r2, h, C::ResizeLeftRight),
            zone(x0, y0 - REACH, w, r2, C::ResizeUpDown),
            zone(x0, y1 - REACH, w, r2, C::ResizeUpDown),
            zone(x0 - REACH, y0 - REACH, r2, r2, C::ResizeUpLeftDownRight),
            zone(x1 - REACH, y1 - REACH, r2, r2, C::ResizeUpLeftDownRight),
            zone(x1 - REACH, y0 - REACH, r2, r2, C::ResizeUpRightDownLeft),
            zone(x0 - REACH, y1 - REACH, r2, r2, C::ResizeUpRightDownLeft),
        ];
        // The knobs, white edged in the accent, so they show on any picture.
        for (kx, ky) in [
            (x0, y0),
            (mx, y0),
            (x1, y0),
            (x1, my),
            (x1, y1),
            (mx, y1),
            (x0, y1),
            (x0, my),
        ] {
            v.push(
                div()
                    .absolute()
                    .left(px(kx - KNOB / 2.))
                    .top(px(ky - KNOB / 2.))
                    .size(px(KNOB))
                    .rounded(px(2.))
                    .bg(gpui::white())
                    .border_1()
                    .border_color(t.accent)
                    .into_any_element(),
            );
        }
        v
    }

    /// While cropping: what to do, the copy's width and height (typed, or from the sizes'
    /// menu), whether typing one keeps the ratio, and Save a copy or Cancel.
    pub(super) fn crop_bar(
        &self,
        t: Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Stateful<gpui::Div>> {
        let c = self.tools.crop.as_ref()?;
        let share = match c.size {
            Resize::Share(s) => Some(s),
            Resize::To(..) => None,
        };
        let sized = |f: &Entity<TextField>, bad: bool| {
            crate::widgets::field_box(f, window, cx)
                .w(px(76.))
                .when(bad, |d| d.border_color(t.danger))
        };
        let keep = c.keep;
        let can_save = c.bad == (false, false);
        Some(crate::text_field::tab_between(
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
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_1()
                        .child(sized(&c.w, c.bad.0))
                        .child(div().text_color(t.subtle).child("×"))
                        .child(sized(&c.h, c.bad.1))
                        .child(div().text_color(t.subtle).child("px")),
                )
                .child(
                    div()
                        .id("pic-crop-keep")
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_1p5()
                        .px_1()
                        .rounded(crate::theme::size::r6())
                        .cursor_pointer()
                        .hover(|s| s.bg(t.hover))
                        .child(crate::widgets::check_box(keep, t))
                        .child(div().text_color(t.text).child("Keep ratio"))
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_keep(cx))),
                )
                .child(
                    div()
                        .id("pic-crop-sizes")
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_1()
                        .h(px(crate::theme::size::CTL_SM))
                        .px_2()
                        .rounded(crate::theme::size::r8())
                        .border_1()
                        .border_color(t.line_strong)
                        .cursor_pointer()
                        .hover(|s| s.bg(t.hover))
                        .text_color(t.text)
                        .child(match share {
                            Some(s) => format!("{:.0}%", s * 100.),
                            None => "Custom".into(),
                        })
                        .child(crate::widgets::icon(Icon::ChevDown, t.muted))
                        .tooltip(|_, cx| {
                            crate::widgets::Tip::view("A share of the crop's size".into(), cx)
                        })
                        .on_click(cx.listener(|this, ev: &gpui::ClickEvent, _, cx| {
                            if let Some(c) = this.tools.crop.as_mut() {
                                c.sizes_menu = Some(ev.position());
                                cx.notify();
                            }
                        })),
                )
                .child(crate::widgets::word_button(
                    "pic-crop-save",
                    Some(Icon::Save),
                    "Save a copy",
                    can_save,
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
            vec![c.w.clone(), c.h.clone()],
        ))
    }

    /// The crop's sizes menu, under the button that asked for it.
    pub(super) fn crop_sizes_menu(
        &self,
        t: Theme,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement> {
        let c = self.tools.crop.as_ref()?;
        let at = c.sizes_menu?;
        let current = match c.size {
            Resize::Share(s) => SCALES.iter().position(|x| (x - s).abs() < 0.001),
            Resize::To(..) => None,
        };
        let (me, me2) = (cx.entity().downgrade(), cx.entity().downgrade());
        Some(crate::widgets::dropdown(
            "pic-crop-sizes-menu",
            at,
            SCALES
                .iter()
                .map(|s| SharedString::from(format!("{:.0}%", s * 100.)))
                .collect(),
            current.unwrap_or(SCALES.len()),
            t,
            3,
            move |i, _, cx| {
                let _ = me.update(cx, |this, cx| this.pick_share(SCALES[i], cx));
            },
            move |_, cx| {
                let _ = me2.update(cx, |this, cx| {
                    if let Some(c) = this.tools.crop.as_mut() {
                        c.sizes_menu = None;
                    }
                    cx.notify();
                });
            },
        ))
    }

    /// Saves the picture, turned, cropped and resized as set, as a new file beside it: never
    /// over one.
    pub(super) fn save_copy(&mut self, cx: &mut Context<Self>) {
        let Some(c) = self.tools.crop.as_ref() else {
            return;
        };
        if !self.can_edit_copy() || c.bad != (false, false) {
            return;
        }
        let Some((_, dev, e)) = self.own_file() else {
            return;
        };
        let edit = photo::Edit {
            turns: self.turns,
            crop: c.rect,
            size: c.size,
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
    /// The picture bar's actions, for the menu a right-click on the picture opens: what the
    /// bar leaves out when the preview is narrow is there too.
    fn picture_actions(&self, t: Theme, cx: &mut Context<Self>) -> Vec<AnyElement> {
        use crate::widgets::{menu_item, separator};
        let (back, on) = self.can_step();
        let can_zoom = self.nat.is_some();
        let close = |this: &mut Preview| this.tools.menu = None;
        vec![
            menu_item(
                "pic-ctx-back",
                Icon::Back,
                "Previous picture",
                "←",
                back,
                t,
                cx.listener(move |this, _, _, cx| {
                    close(this);
                    cx.emit(PreviewEvent::Step(-1));
                }),
            )
            .into_any_element(),
            menu_item(
                "pic-ctx-next",
                Icon::Forward,
                "Next picture",
                "→",
                on,
                t,
                cx.listener(move |this, _, _, cx| {
                    close(this);
                    cx.emit(PreviewEvent::Step(1));
                }),
            )
            .into_any_element(),
            separator(t).into_any_element(),
            menu_item(
                "pic-ctx-zoom-in",
                Icon::ZoomIn,
                "Zoom in",
                "+",
                can_zoom,
                t,
                cx.listener(move |this, _, _, cx| {
                    close(this);
                    this.zoom_button(ZOOM_STEP, cx);
                }),
            )
            .into_any_element(),
            menu_item(
                "pic-ctx-zoom-out",
                Icon::ZoomOut,
                "Zoom out",
                "−",
                can_zoom,
                t,
                cx.listener(move |this, _, _, cx| {
                    close(this);
                    this.zoom_button(1. / ZOOM_STEP, cx);
                }),
            )
            .into_any_element(),
            menu_item(
                "pic-ctx-fit",
                Icon::ActualSize,
                "100% or fit",
                "",
                can_zoom,
                t,
                cx.listener(move |this, _, _, cx| {
                    close(this);
                    this.toggle_fit((0., 0.), cx);
                }),
            )
            .into_any_element(),
            separator(t).into_any_element(),
            menu_item(
                "pic-ctx-turn-left",
                Icon::TurnLeft,
                "Turn left",
                "",
                true,
                t,
                cx.listener(move |this, _, _, cx| {
                    close(this);
                    this.turns = (this.turns + 3) % 4;
                    cx.notify();
                }),
            )
            .into_any_element(),
            menu_item(
                "pic-ctx-turn-right",
                Icon::TurnRight,
                "Turn right",
                "",
                true,
                t,
                cx.listener(move |this, _, _, cx| {
                    close(this);
                    this.turns = (this.turns + 1) % 4;
                    cx.notify();
                }),
            )
            .into_any_element(),
            separator(t).into_any_element(),
            menu_item(
                "pic-ctx-full",
                Icon::FullScreen,
                if self.full {
                    "Leave full screen"
                } else {
                    "Full screen"
                },
                "F",
                true,
                t,
                cx.listener(move |this, _, window, cx| {
                    close(this);
                    let on = !this.full;
                    this.set_full(on, window, cx);
                }),
            )
            .into_any_element(),
        ]
    }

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
        let mut m = menu_box(t);
        if self.tools.menu_on_picture {
            m = m.children(self.picture_actions(t, cx)).child(separator(t));
        }
        let mut m = m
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
                cx.listener(move |this, _, window, cx| {
                    close(this);
                    this.start_crop(window, cx);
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
    fn a_press_holds_the_side_or_corner_it_is_near() {
        let r = [100., 100., 300., 200.];
        assert_eq!(hold_at(r, (102., 98.)), Hold::Sides((-1, -1)));
        assert_eq!(hold_at(r, (200., 205.)), Hold::Sides((0, 1)));
        assert_eq!(hold_at(r, (296., 150.)), Hold::Sides((1, 0)));
        assert_eq!(hold_at(r, (200., 150.)), Hold::Inside);
        assert_eq!(hold_at(r, (50., 150.)), Hold::Outside);
        // A crop narrower than the reach: the nearer side.
        assert_eq!(
            hold_at([100., 100., 104., 200.], (101., 150.)),
            Hold::Sides((-1, 0))
        );
        assert_eq!(
            hold_at([100., 100., 104., 200.], (104., 150.)),
            Hold::Sides((1, 0))
        );
    }

    #[test]
    fn a_knob_moves_its_sides_and_a_crop_stays_on_the_picture() {
        let near = |a: [f32; 4], b: [f32; 4]| {
            assert!(
                a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-5),
                "{a:?} {b:?}"
            )
        };
        let r = [0.2, 0.2, 0.4, 0.4];
        near(reshaped(r, (1, 1), (0.8, 0.9)), [0.2, 0.2, 0.6, 0.7]);
        near(reshaped(r, (0, -1), (0.5, 0.1)), [0.2, 0.1, 0.4, 0.5]);
        // Past the other side, it turns over; off the picture, it stops at its edge.
        near(reshaped(r, (-1, 0), (0.7, 0.)), [0.6, 0.2, 0.1, 0.4]);
        near(reshaped(r, (1, 0), (1.5, 0.)), [0.2, 0.2, 0.8, 0.4]);
        near(moved(r, (0.5, -0.5)), [0.6, 0., 0.4, 0.4]);
    }

    #[test]
    fn a_typed_size_keeps_the_ratio_and_its_bounds() {
        assert_eq!(side_for(1000, 4000, 3000), 750);
        assert_eq!(side_for(1, 4000, 10), 1);
        assert_eq!(typed_side(" 640 "), Some(640));
        assert_eq!(typed_side("0"), None);
        assert_eq!(typed_side("12a"), None);
        assert_eq!(typed_side(&(COPY_SIDE_MAX + 1).to_string()), None);
        assert_eq!(
            out_size((4000., 3000.), Some([0., 0., 0.5, 0.5]), Resize::Share(0.5)),
            (1000, 750)
        );
        assert_eq!(out_size((4000., 3000.), None, Resize::To(7, 9)), (7, 9));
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
