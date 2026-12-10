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
mod crop;
mod details;
mod menu;
mod strip;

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
    /// The place (from 1) of the first picture the strip shows, once its arrows moved it; None
    /// keeps the one shown near the middle.
    pub strip_at: Option<usize>,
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

    /// The file shown, when it's one the tools can change: on the device, not in a ZIP.
    fn own_file(&self) -> Option<(String, Arc<Device>, Entry)> {
        if self.context.is_some() || self.zip_showing.is_some() {
            return None;
        }
        // A picture in an archive opened as a folder can't be changed either.
        self.last
            .clone()
            .filter(|l| !l.2.dir && !ferry_core::inside::is_inside(&l.2.path))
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

    /// Whether the picture can be the desktop picture: a file on the computer.
    pub(super) fn can_set_wallpaper(&self) -> bool {
        self.own_file().is_some_and(|l| l.0 == "pc")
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
