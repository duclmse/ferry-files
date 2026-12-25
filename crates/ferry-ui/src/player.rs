//! The player, in the preview beside a pane's list: a video or a sound file decoded by ffmpeg
//! (ferry-core's `ffmpeg::decode`), its pictures drawn as frames and its sound played through the
//! system's output (rodio). Seeking starts ffmpeg again at the second asked for. The pictures
//! follow the clock, which starts when the sound does.
//!
//! The keys (Space or K, ← or J, → or L, M, F for full screen, C for subtitles), going on from
//! where each file was stopped (`resume.json`, beside `ferry.settings.json`), the subtitle files
//! beside a video (`subs::beside`), and a window of its own (pop-out). On the picture: click to
//! play or pause, hold (or hold → or L) to play faster (Settings > Media), double-click the left
//! side to go back and the right side to go forward. A video can be turned by quarters.
//!
//! Opened (double-click, Return), a file plays at once; picked, it waits paused unless Settings >
//! Video says to play (`inline`). With a preview of the picture at the pointer over the seek bar
//! (`still`), a bar that is dragged, words over the picture for a moment (`badge`), and, in full
//! screen, controls laid over the picture that hide when the pointer is still (`controls`). The
//! plain arithmetic is in `shape`. A file renamed or moved while it plays is followed (`follow`): the
//! player lets go of it meanwhile and plays on where it went.

mod audio;
mod badge;
mod controls;
mod follow;
mod input;
mod playback;
mod resume;
pub mod shape;
mod still;
mod tracks;

use crate::icons::Icon;
use crate::theme::theme;
use crate::widgets::{icon, icon_button};
use audio::play_sound;
use ferry_core::device::Device;
use ferry_core::preview::media::ffmpeg::decode::{self, CHANNELS, FPS, Info, RATE};
use ferry_core::preview::media::subs;
pub use follow::{follow, follow_all, follow_moved, let_go_of, settle};
use gpui::{
    App, Bounds, Context, EventEmitter, FocusHandle, MouseButton, MouseDownEvent, ObjectFit,
    Pixels, RenderImage, Window, actions, canvas, div, img, prelude::*, px,
};
use resume::{remember, resume_at};
use shape::{Edge, Latest, clock};
use std::cell::Cell;
use std::collections::BTreeMap;
use std::io::Read;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::time::{Duration, Instant};

/// The biggest picture decoded; it's drawn shrunk or grown to fit.
const MAX_W: u32 = 1280;
const MAX_H: u32 = 720;
/// The video extensions played here.
pub const VIDEO: &[&str] = &[
    "mp4", "m4v", "mov", "webm", "3gp", "mkv", "avi", "wmv", "flv", "mpg", "mpeg", "ts", "m2ts",
];
/// The sound extensions played here.
pub const AUDIO: &[&str] = &[
    "mp3", "m4a", "aac", "wav", "flac", "ogg", "oga", "opus", "amr", "wma", "aiff", "aif",
];

actions!(
    player,
    [PlayPause, Back, Forward, Mute, FullScreen, Subtitles, Leave]
);

/// The key context the pane has while it shows the player.
pub const CONTEXT: &str = "Player";

/// The media keys: K, J, L and M, as in video sites.
pub fn bind_keys(cx: &mut App) {
    let at = Some(CONTEXT);
    cx.bind_keys([
        crate::keys::key("k", PlayPause, at, cx),
        crate::keys::key("space", PlayPause, at, cx),
        crate::keys::key("j", Back, at, cx),
        crate::keys::key("left", Back, at, cx),
        crate::keys::key("l", Forward, at, cx),
        crate::keys::key("right", Forward, at, cx),
        crate::keys::key("m", Mute, at, cx),
        crate::keys::key("f", FullScreen, at, cx),
        crate::keys::key("c", Subtitles, at, cx),
        crate::keys::key("escape", Leave, at, cx),
    ]);
}

/// How long the picture (or → or L) is held before it plays faster.
const HOLD: Duration = Duration::from_millis(300);
/// The speeds offered for holding (Settings > Media).
pub const HOLD_SPEEDS: &[f64] = &[1.5, 2.0, 3.0, 4.0];

/// The bit of a player's turns that mirrors the picture (left for right, after turning it);
/// the two below it are the quarter turns to the right. Each video starts as it was filmed.
use ferry_core::preview::photo::MIRROR;

/// A frame turned as `q` says: its quarter turns to the right, then mirrored.
fn turned(f: &image::RgbaImage, q: u8) -> image::RgbaImage {
    let r = match q % 4 {
        1 => image::imageops::rotate90(f),
        2 => image::imageops::rotate180(f),
        3 => image::imageops::rotate270(f),
        _ => f.clone(),
    };
    if q & MIRROR != 0 {
        image::imageops::flip_horizontal(&r)
    } else {
        r
    }
}

/// A frame turned as `from` says turned as `to` says instead.
fn returned(f: image::RgbaImage, from: u8, to: u8) -> image::RgbaImage {
    if from == to {
        return f;
    }
    let f = if from & MIRROR != 0 {
        image::imageops::flip_horizontal(&f)
    } else {
        f
    };
    turned(&turned(&f, (4 - from % 4) % 4), to)
}

/// How far J goes back and L forward, in seconds.
pub const BACK_S: f64 = 5.0;
pub const FORWARD_S: f64 = 10.0;

pub fn plays(name: &str) -> bool {
    is_one(name, VIDEO) || is_one(name, AUDIO)
}

/// Whether a file of this name has one of these extensions.
pub fn is_one(name: &str, of: &[&str]) -> bool {
    let x = name.rsplit_once('.').map(|(_, x)| x.to_lowercase());
    x.is_some_and(|x| of.contains(&x.as_str()))
}

pub enum PlayerEvent {
    Close,
    /// ‹ or › in the preview's player: the folder's media before (-1) or after (1).
    Step(isize),
}

/// What a player is opened on, kept to open it again in a window of its own.
#[derive(Clone)]
pub struct Media {
    pub dev: Arc<Device>,
    pub path: String,
    pub size: u64,
    pub mtime: i64,
    pub on_computer: bool,
    pub name: String,
    /// Where it is (a pane's source key, "pc" for the computer), and the computer, for
    /// subtitle files dropped from either.
    pub src: String,
    pub mac: Arc<Device>,
    /// When it's packed as it is in the ZIP at `path`: where it lies in the ZIP, as (offset,
    /// length). It's read in place from there, and has no subtitle files beside it.
    pub part: Option<(u64, u64)>,
}

/// Subtitles: a file (its name, its path and the device it is on), or a stream inside the
/// video (`inner`, its number there).
#[derive(Clone)]
struct Track {
    name: String,
    path: String,
    dev: Arc<Device>,
    inner: Option<usize>,
    /// Its language's code, for those shown first.
    lang: Option<String>,
}

impl Track {
    fn file(name: String, path: String, dev: Arc<Device>) -> Self {
        let lang = subs::track_lang(&name);
        Track {
            name,
            path,
            dev,
            inner: None,
            lang,
        }
    }
}

impl Media {
    fn key(&self) -> String {
        match self.part {
            Some((at, len)) => format!("{}|{}|{}|{at}+{len}", self.path, self.size, self.mtime),
            None => format!("{}|{}|{}", self.path, self.size, self.mtime),
        }
    }
}

/// What ffprobe found in the files opened last (by source and `Media::key`), so stepping back
/// to one starts its first picture without running ffprobe again.
fn probes() -> &'static std::sync::Mutex<Vec<(String, Info)>> {
    static PROBES: std::sync::OnceLock<std::sync::Mutex<Vec<(String, Info)>>> =
        std::sync::OnceLock::new();
    PROBES.get_or_init(Default::default)
}

/// How many files' probes are kept.
const PROBES_KEPT: usize = 64;

fn probed(key: &str) -> Option<Info> {
    let kept = probes().lock().unwrap_or_else(|e| e.into_inner());
    kept.iter().find(|(k, _)| k == key).map(|(_, i)| i.clone())
}

fn keep_probed(key: String, info: &Info) {
    let mut kept = probes().lock().unwrap_or_else(|e| e.into_inner());
    kept.retain(|(k, _)| *k != key);
    kept.push((key, info.clone()));
    if kept.len() > PROBES_KEPT {
        kept.remove(0);
    }
}

/// What the sound's thread is told.
enum SoundCtl {
    Pause,
    Play,
    Volume(f32),
    Speed(f32),
}

/// ffmpeg decoding for one start: its pictures and sound, stopped when they're let go of.
struct Run {
    children: Vec<decode::Decoding>,
    frames: Option<Receiver<(image::RgbaImage, u8)>>,
    sound: Option<mpsc::Sender<SoundCtl>>,
}

pub struct PlayerView {
    media: Media,
    name: String,
    /// The keys, once the player is clicked (or in a window of its own).
    pub focus: FocusHandle,
    /// In a window of its own.
    popped: bool,
    /// In the preview beside a list: it starts paused, and has no header of its own.
    inline: bool,
    /// Full screen; whether the window was made full screen for it, and what had the keys.
    full: bool,
    full_os: bool,
    /// Gone on from where it was stopped last time (the second), till played on or moved.
    resumed: Option<f64>,
    /// When where it is was last noted.
    noted: Instant,
    /// The subtitle files beside it and those dropped on it, then the subtitles inside it;
    /// those shown (`subs_on`) (up to `subs::SHOWN_MAX`, the second at the top), with their
    /// cues once read; and those shown before C hid them.
    tracks: Vec<Track>,
    /// How many of the looks for subtitles (beside it, inside it) are still going; when none
    /// are, those to show first are shown, unless some were picked (`subs_picked`).
    finding: u8,
    subs_picked: bool,
    subs_on: Vec<(usize, Vec<subs::Cue>)>,
    last_shown: Vec<usize>,
    sub_error: Option<String>,
    /// The subtitles menu, open where it was asked for.
    subs_menu: Option<gpui::Point<Pixels>>,
    /// The menu a right-click on the picture opens, where it was asked for.
    ctx_menu: Option<gpui::Point<Pixels>>,
    input: Option<String>,
    info: Option<Info>,
    error: Option<String>,
    /// The picture's decoded size.
    size: (u32, u32),
    /// Where ffmpeg was started, where the clock was last set and when (None while paused),
    /// and how fast it runs.
    origin: f64,
    from: f64,
    since: Option<Instant>,
    rate: f64,
    /// Frames shown since `origin`.
    shown: u64,
    frame: Option<Arc<RenderImage>>,
    /// The turns the shown frame has, to turn it again while paused (from its own pixels).
    frame_turn: u8,
    /// Whether the shown frame was put in a render (so it may be in the atlas).
    painted: bool,
    /// Frames no longer shown: freed from the window's atlas at the next render, as GPUI can only
    /// do that for the window being updated while it is rendering.
    freed: Vec<Arc<RenderImage>>,
    /// The second last shown, so a paint is asked for when it changes.
    sec: u64,
    /// Quarter turns to the right; shared with the thread reading the frames, which turns them.
    turns: Arc<AtomicU8>,
    /// Waiting to see whether a press is held (its number, so a later press isn't ended by an
    /// earlier one's timer): the mouse's and → or L's, with the key held.
    mouse_wait: Option<u64>,
    /// Where the mouse went down on the picture: moved far from it, it's a drag, not a hold.
    pressed_at: Option<gpui::Point<Pixels>>,
    key_wait: Option<u64>,
    waits: u64,
    held_key: Option<String>,
    /// Playing faster while held: whether it was paused before.
    fast: Option<bool>,
    /// The click that ends a hold doesn't play or pause.
    swallow: bool,
    /// The last key pressed while the player has the keys, and when: tells a held key from
    /// Forward chosen some other way (the palette).
    last_key: Option<(String, Instant)>,
    _keys: Option<gpui::Subscription>,
    /// Where the picture was drawn, for double-clicks on its sides.
    area: Rc<Cell<Option<Bounds<Pixels>>>>,
    run: Option<Run>,
    volume: f32,
    /// The volume before M turned the sound off.
    unmuted: Option<f32>,
    /// Where the seek bar was drawn, for clicks on it.
    bar: Rc<Cell<Option<Bounds<Pixels>>>>,
    /// Where the volume bar was drawn, for clicks on it.
    vol_bar: Rc<Cell<Option<Bounds<Pixels>>>>,
    /// A touchpad's scrolling over the volume not yet a step of it, in pixels.
    vol_wheel: f32,
    ticking: bool,
    /// The decoder has no more frames: where a video of unknown length ends.
    ended: bool,
    /// Counts the starts of ffmpeg, so a wait for a first frame ends when another start comes.
    runs: u64,
    /// A word over the picture for a moment, when it came, and its number.
    badge: Option<(String, Instant, u64)>,
    badges: u64,
    /// When the pointer last moved (the controls hide when it's still in full screen), and a
    /// whether a timer waits for that; whether it is on the controls.
    moved: Instant,
    idling: bool,
    on_controls: Rc<Cell<bool>>,
    /// The seek bar being dragged.
    drag: Option<Drag>,
    /// The pointer over the seek bar: how far along it (px), and the second there.
    hover: Option<(f32, f64)>,
    /// The picture of the second the pointer is at, and whether it was drawn.
    thumb: Option<(f64, Arc<RenderImage>)>,
    thumb_painted: bool,
    /// The pictures asked of ffmpeg, one at a time, and when the last was started.
    stills: Latest<(still::Kind, f64)>,
    still_at: Instant,
    /// Stopped to let go of its file for a rename, and whether it was playing (`follow`).
    parked: Option<bool>,
    /// Renamed: a window of its own takes the new name as its title.
    retitle: bool,
}

/// The seek bar dragged: the second it's at, and whether it was playing.
#[derive(Clone, Copy)]
struct Drag {
    at: f64,
    was_playing: bool,
}

/// What a player opened in a window of its own is given from the one it came from.
struct Carry {
    tracks: Vec<Track>,
    shown: Vec<usize>,
    play: bool,
    /// How it's turned, mirrored and flipped: the same video in a window of its own.
    turns: u8,
}

impl EventEmitter<PlayerEvent> for PlayerView {}

impl PlayerView {
    /// A player for the preview: it waits, paused on its first picture, to be played, or
    /// plays at once (`play`: the file was opened, or Settings > Media says so).
    pub fn inline(m: Media, play: bool, cx: &mut Context<Self>) -> Self {
        Self::open(m, None, false, None, Some(play), cx)
    }

    fn open(
        m: Media,
        start: Option<f64>,
        popped: bool,
        carry: Option<Carry>,
        inline: Option<bool>,
        cx: &mut Context<Self>,
    ) -> Self {
        let plays_inline = crate::settings::prefs_ref(cx).preview_plays;
        let play = carry
            .as_ref()
            .map_or(inline.is_none_or(|opened| opened || plays_inline), |c| {
                c.play
            });
        let inline = inline.is_some();
        follow::note(cx.weak_entity(), cx);
        let (dev, path, size, on_computer) = (m.dev.clone(), m.path.clone(), m.size, m.on_computer);
        let part = m.part;
        let key = m.key();
        let probe_key = format!("{}\n{key}", m.src);
        if part.is_none() {
            let (dev, path) = (dev.clone(), path.clone());
            cx.spawn(async move |this, cx| {
                let found = cx
                    .background_executor()
                    .spawn(async move { subs::beside(&dev, &path) })
                    .await
                    .unwrap_or_default();
                let _ = this.update(cx, |this, cx| {
                    let dev = this.media.dev.clone();
                    let had = std::mem::take(&mut this.tracks);
                    let on: Vec<(String, Vec<subs::Cue>)> = this
                        .subs_on
                        .drain(..)
                        .filter_map(|(i, c)| had.get(i).map(|t| (t.name.clone(), c)))
                        .collect();
                    this.tracks = found
                        .into_iter()
                        .map(|(name, path)| Track::file(name, path, dev.clone()))
                        .collect();
                    // Those dropped (or found inside) before these were found stay after
                    // them, shown as they were.
                    for t in had {
                        this.add_track(t);
                    }
                    this.subs_on = on
                        .into_iter()
                        .filter_map(|(n, c)| {
                            let i = this.tracks.iter().position(|t| t.name == n)?;
                            Some((i, c))
                        })
                        .collect();
                    this.tracks_found(cx);
                });
            })
            .detach();
        }
        cx.spawn(async move |this, cx| {
            let got = cx
                .background_executor()
                .spawn(async move {
                    let input = match part {
                        Some((at, len)) => decode::input_part(dev, &path, at, len)?,
                        None => decode::input(dev, &path, size, on_computer)?,
                    };
                    let info = match probed(&probe_key) {
                        Some(info) => info,
                        None => {
                            let info = decode::info(&input)?;
                            keep_probed(probe_key, &info);
                            info
                        }
                    };
                    Ok::<_, String>((input, info))
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                match got {
                    Ok((input, info)) => {
                        this.size = info
                            .size
                            .map_or((0, 0), |(w, h)| decode::fit(w, h, MAX_W, MAX_H));
                        if info.size.is_none() && !info.sound {
                            this.error = Some("There's nothing to play in this file.".into());
                        }
                        let back = start.is_none().then(|| resume_at(&key, info.duration));
                        let back = back.flatten();
                        this.input = Some(input);
                        this.add_inner(&info.subs, cx);
                        this.info = Some(info);
                        if this.error.is_none() {
                            this.resumed = back;
                            if let Some(r) = back {
                                this.flash(format!("Going on from {}", clock(r)), cx);
                            }
                            this.begin(start.or(back).unwrap_or(0.0), play, cx);
                        }
                    }
                    Err(e) => {
                        this.error = Some(e);
                        this.tracks_found(cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
        let name = m.name.clone();
        let focus = cx.focus_handle();
        let keys = {
            let (focus, me) = (focus.clone(), cx.weak_entity());
            cx.intercept_keystrokes(move |ev, window, cx| {
                if focus.is_focused(window) {
                    let key = ev.keystroke.key.clone();
                    let _ = me.update(cx, |this, _| this.last_key = Some((key, Instant::now())));
                }
            })
        };
        let subs_picked = carry.is_some();
        let finding = if part.is_none() { 2 } else { 1 };
        let turns = carry.as_ref().map_or(0, |c| c.turns);
        let (tracks, shown) = carry.map_or((vec![], vec![]), |c| (c.tracks, c.shown));
        let mut me = PlayerView {
            media: m,
            focus,
            popped,
            inline,
            full: false,
            full_os: false,
            resumed: None,
            noted: Instant::now(),
            tracks,
            finding,
            subs_picked,
            subs_on: vec![],
            last_shown: vec![],
            sub_error: None,
            subs_menu: None,
            ctx_menu: None,
            name,
            input: None,
            info: None,
            error: None,
            size: (0, 0),
            origin: 0.0,
            from: 0.0,
            since: None,
            rate: 1.0,
            shown: 0,
            frame: None,
            frame_turn: 0,
            painted: false,
            freed: Vec::new(),
            sec: 0,
            turns: Arc::new(AtomicU8::new(turns)),
            mouse_wait: None,
            pressed_at: None,
            key_wait: None,
            waits: 0,
            held_key: None,
            fast: None,
            swallow: false,
            last_key: None,
            _keys: Some(keys),
            area: Rc::new(Cell::new(None)),
            run: None,
            volume: 1.0,
            unmuted: None,
            bar: Rc::new(Cell::new(None)),
            vol_bar: Rc::new(Cell::new(None)),
            vol_wheel: 0.0,
            ticking: false,
            ended: false,
            runs: 0,
            badge: None,
            badges: 0,
            moved: Instant::now(),
            idling: false,
            on_controls: Rc::new(Cell::new(false)),
            drag: None,
            hover: None,
            thumb: None,
            thumb_painted: false,
            stills: Latest::default(),
            still_at: Instant::now(),
            parked: None,
            retitle: false,
        };
        // Subtitles carried from the window it was popped out of: shown as they were (the
        // files beside the video, once found, are added to these).
        if !shown.is_empty() {
            me.set_shown(shown, cx);
        }
        me
    }

    /// Whether the window was made full screen for it (the preview ends that when it goes).
    pub fn full_os(&self) -> bool {
        self.full && self.full_os
    }

    /// The picture's size and the length, once known: "1920 × 1080 · 1:05".
    pub fn summary(&self) -> Option<String> {
        let i = self.info.as_ref()?;
        let mut parts = vec![];
        if let Some((w, h)) = i.size {
            parts.push(format!("{w} × {h}"));
        }
        if i.duration > 0.0 {
            parts.push(clock(i.duration));
        }
        (!parts.is_empty()).then(|| parts.join(" · "))
    }
}

impl Drop for PlayerView {
    fn drop(&mut self) {
        if self.run.is_some() {
            remember(&self.media.key(), self.at(), self.duration());
        }
        self.run = None;
        decode::let_go();
    }
}

/// A speed as "1.5×".
pub fn speed_label(s: f64) -> String {
    format!("{s}×")
}

impl Render for PlayerView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        for old in std::mem::take(&mut self.freed) {
            cx.drop_image(old, Some(window));
        }
        if self.popped {
            // A window of its own: the app's text size, as the main window has it.
            window.set_rem_size(crate::theme::size::rem(
                crate::settings::prefs_ref(cx).ui_size,
            ));
        }
        if std::mem::take(&mut self.retitle) && self.popped {
            window.set_window_title(&self.name);
        }
        // Full screen left some other way (the window's own button).
        if self.full && self.full_os && !window.is_fullscreen() {
            self.full_os = false;
            self.full = false;
        }
        let shown_at = self.drag.map_or(self.at(), |d| d.at);
        let words = self
            .subs_on
            .first()
            .map_or(String::new(), |(_, c)| subs::at(c, shown_at));
        let top_words = self
            .subs_on
            .get(1)
            .map_or(String::new(), |(_, c)| subs::at(c, shown_at));
        let style = SubStyle::of(crate::settings::prefs_ref(cx));
        let sub_size = px(if self.full { 28. } else { 18. });
        let area = self.area.clone();
        let edge = self.edge(cx);
        let hidden = self.controls_hidden();
        // The frame goes to the atlas when this is painted.
        self.painted |= self.error.is_none() && self.frame.is_some();
        let picture: gpui::AnyElement = match (&self.error, &self.frame, &self.info) {
            (Some(e), _, _) => div()
                .text_color(t.danger)
                .child(e.clone())
                .into_any_element(),
            (_, Some(f), _) => img(f.clone())
                .absolute()
                .inset_0()
                .size_full()
                .object_fit(ObjectFit::Contain)
                .into_any_element(),
            (_, None, Some(i)) if i.size.is_none() => div()
                .flex()
                .flex_col()
                .items_center()
                .gap_2()
                .child(
                    gpui::svg()
                        .path(Icon::File.path())
                        .size(px(64.))
                        .text_color(t.muted),
                )
                .child(self.name.clone())
                .into_any_element(),
            _ => div()
                .text_color(t.muted)
                .child("Opening…")
                .into_any_element(),
        };
        let badge = self.badge.as_ref().and_then(|(what, at, _)| {
            let a = shape::badge_alpha(at.elapsed());
            (a > 0.0).then(|| (what.clone(), a))
        });
        let vp = window.viewport_size();
        let controls = self.controls(edge, t, window, cx);
        let pic = div()
            .id("player-picture")
            .flex_1()
            .min_h_0()
            .min_w_0()
            .relative()
            .overflow_hidden()
            .flex()
            .items_center()
            .justify_center()
            .bg(gpui::rgb(0x000000))
            .child({
                // Moves are watched over the whole window, as whatever lies over the picture
                // takes the hover: a press that moves is a drag, not a hold.
                let me = cx.entity().downgrade();
                canvas(
                    move |b, _, _| area.set(Some(b)),
                    move |_, _, window, _| {
                        let me = me.clone();
                        window.on_mouse_event(move |ev: &gpui::MouseMoveEvent, phase, _, cx| {
                            if phase == gpui::DispatchPhase::Capture {
                                let _ = me.update(cx, |this, cx| this.pressed_move(ev, cx));
                            }
                        });
                    },
                )
                .absolute()
                .size_full()
            })
            .child(picture)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, ev: &MouseDownEvent, _, cx| {
                    if this.run.is_some() && crate::settings::prefs(cx).hold_play {
                        this.pressed_at = Some(ev.position);
                        this.wait(false, cx)
                    }
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, ev: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.subs_menu = None;
                    this.ctx_menu = Some(ev.position);
                    cx.notify();
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.mouse_up(true, cx)),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.mouse_up(false, cx)),
            )
            .on_click(cx.listener(|this, ev: &gpui::ClickEvent, window, cx| {
                this.picture_click(ev, window, cx)
            }))
            .when(self.fast.is_some(), |d| {
                d.child(
                    div()
                        .absolute()
                        .top_2()
                        .right_2()
                        .px_2()
                        .rounded(crate::theme::size::r6())
                        .bg(gpui::rgba(0x000000b0))
                        .text_color(gpui::white())
                        .child(speed_label(self.rate)),
                )
            })
            .when_some(badge, |d, (what, a)| {
                d.child(
                    div()
                        .absolute()
                        .inset_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            div()
                                .px_3()
                                .py_1()
                                .rounded(crate::theme::size::r6())
                                .bg(gpui::rgba(0x000000b0))
                                .text_color(gpui::white())
                                .text_lg()
                                .opacity(a)
                                .child(what),
                        ),
                )
            })
            .when(!words.is_empty(), |d| {
                d.child(sub_line(words, sub_size, false, style))
            })
            .when(!top_words.is_empty(), |d| {
                d.child(sub_line(top_words, sub_size, true, style))
            })
            .when_some(self.sub_error.clone(), |d, e| {
                d.child(
                    div()
                        .absolute()
                        .top_2()
                        .left_2()
                        .text_xs()
                        .text_color(t.danger)
                        .child(e),
                )
            });
        let body = div()
            .id("player")
            .track_focus(&self.focus)
            .key_context(CONTEXT)
            .on_action(cx.listener(|this, _: &PlayPause, _, cx| this.toggle(cx)))
            .on_action(cx.listener(|this, _: &Back, _, cx| this.skip(-BACK_S, cx)))
            .on_action(cx.listener(|this, _: &Forward, _, cx| this.forward(cx)))
            .on_key_up(cx.listener(|this, ev: &gpui::KeyUpEvent, _, cx| this.key_up(ev, cx)))
            .on_action(cx.listener(|this, _: &Mute, _, cx| this.toggle_mute(cx)))
            .on_action(cx.listener(|this, _: &Subtitles, _, cx| this.toggle_subs(cx)))
            .on_action(cx.listener(|this, _: &FullScreen, window, cx| {
                let on = !this.full;
                this.set_full(on, window, cx)
            }))
            .on_action(cx.listener(|this, _: &Leave, window, cx| {
                if this.full {
                    this.set_full(false, window, cx)
                } else {
                    cx.propagate()
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| window.focus(&this.focus, cx)),
            )
            .on_mouse_move(cx.listener(|this, ev: &gpui::MouseMoveEvent, _, cx| {
                if this.drag.is_some() {
                    this.drag_to(ev.position, cx)
                } else {
                    this.wake(cx)
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.drag_end(cx)),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.drag_end(cx)),
            )
            .on_drop(cx.listener(|this, d: &crate::pane::Dragged, _, cx| {
                this.take_drop(&d.src.clone(), &d.paths.clone(), cx)
            }))
            .on_drop(cx.listener(|this, paths: &gpui::ExternalPaths, _, cx| {
                let paths: Vec<String> = paths
                    .paths()
                    .iter()
                    .map(|p| ferry_core::platform::app_path(p))
                    .collect();
                this.take_drop("pc", &paths, cx)
            }))
            .when(self.full, |d| d.w(vp.width).h(vp.height))
            .when(!self.full, |d| d.size_full())
            .flex()
            .flex_col()
            .bg(t.bg)
            .when(!self.full && !self.inline, |d| {
                d.child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .px_3()
                        .h(px(36.))
                        .border_b_1()
                        .border_color(t.line)
                        .child(icon(Icon::Eye, t.muted))
                        .child(div().flex_1().truncate().child(self.name.clone()))
                        .when(!self.popped, |d| {
                            d.child(icon_button(
                                "player-pop",
                                Icon::PopOut,
                                "Play in a window of its own",
                                self.run.is_some(),
                                t,
                                cx.listener(|this, _, window, cx| this.pop_out(window, cx)),
                            ))
                        })
                        .child(icon_button(
                            "player-close",
                            Icon::Close,
                            "Close the player",
                            true,
                            t,
                            cx.listener(|this, _, window, cx| this.close(window, cx)),
                        )),
                )
            })
            .when_some(self.resumed.filter(|_| !self.full), |d, r| {
                d.child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .px_3()
                        .py_1()
                        .text_xs()
                        .text_color(t.muted)
                        .child(format!("Going on from {}, where it was stopped.", clock(r)))
                        .child(icon_button(
                            "player-over",
                            Icon::Restore,
                            "Start over",
                            true,
                            t,
                            cx.listener(|this, _, _, cx| {
                                this.resumed = None;
                                let playing = this.since.is_some();
                                this.begin(0.0, playing, cx);
                            }),
                        )),
                )
            });
        let body = if self.full {
            // The controls lie over the picture, and hide with the pointer's rest.
            let over = div().absolute().bg(gpui::rgba(0x000000b0));
            let over = match edge {
                Edge::Bottom => over.bottom_0().left_0().right_0(),
                Edge::Top => over.top_0().left_0().right_0(),
                Edge::Left => over.left_0().top_0().bottom_0(),
                Edge::Right => over.right_0().top_0().bottom_0(),
            };
            body.child(
                div()
                    .flex_1()
                    .min_h_0()
                    .relative()
                    .flex()
                    .child(pic)
                    .when(!hidden, |d| d.child(over.child(controls))),
            )
        } else if edge.vertical() {
            let row = div().flex_1().min_h_0().flex().flex_row();
            body.child(match edge {
                Edge::Left => row.child(controls).child(pic),
                _ => row.child(pic).child(controls),
            })
        } else if edge == Edge::Top {
            body.child(controls).child(pic)
        } else {
            body.child(pic).child(controls)
        };
        // Over the full-screen picture too.
        let menu = self.subs_menu_view(3, cx);
        let ctx_menu = self.ctx_menu_view(3, cx);
        if self.full {
            div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .text_color(t.muted)
                .child("Playing full screen (F or Esc to leave).")
                .child(
                    gpui::deferred(
                        gpui::anchored()
                            .position(gpui::point(px(0.), px(0.)))
                            .child(body),
                    )
                    .with_priority(2),
                )
                .children(menu)
                .children(ctx_menu)
                .into_any_element()
        } else {
            body.children(menu).children(ctx_menu).into_any_element()
        }
    }
}

/// Subtitles' sizes, colours and boxes in Settings > Media: what's stored and what it's called.
pub const SUB_SIZES: &[(u32, &str)] = &[
    (80, "Small"),
    (100, "Medium"),
    (130, "Large"),
    (160, "Larger"),
];
pub const SUB_COLORS: &[(&str, &str)] = &[("", "White"), ("yellow", "Yellow")];
pub const SUB_BOXES: &[(u32, &str)] = &[(70, "Dark box"), (40, "Light box"), (0, "No box")];

/// How subtitles look, from Settings > Media.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SubStyle {
    /// Times the player's own size.
    pub scale: f32,
    pub color: gpui::Rgba,
    /// How dark the box behind the words is (0: none, the words edged instead).
    pub back: f32,
}

impl SubStyle {
    pub fn of(p: &crate::settings::Prefs) -> SubStyle {
        SubStyle {
            scale: p.sub_size.clamp(50, 250) as f32 / 100.,
            color: match p.sub_color.as_str() {
                "yellow" => gpui::rgb(0xffe14d),
                _ => gpui::rgb(0xffffff),
            },
            back: p.sub_box.min(100) as f32 / 100.,
        }
    }
}

/// A line of subtitles over the picture, at its bottom or its top, `size` before the style's
/// scale.
fn sub_line(words: String, size: Pixels, top: bool, style: SubStyle) -> gpui::Div {
    let row = div().absolute().left_0().right_0().flex().justify_center();
    let row = if top {
        row.top(px(24.))
    } else {
        row.bottom(px(24.))
    };
    row.child(sub_words(words, size * style.scale, style))
}

/// The words of a subtitle line as `style` has them: on a box, or edged in black.
pub fn sub_words(words: String, size: Pixels, style: SubStyle) -> gpui::Div {
    let words: gpui::SharedString = words.into();
    let edge = (size * 0.06).max(px(1.));
    let line = div()
        .relative()
        .max_w(gpui::relative(0.9))
        .px_2()
        .py_1()
        .rounded(crate::theme::size::r6())
        .text_size(size)
        .text_center();
    if style.back > 0. {
        return line
            .bg(gpui::Rgba {
                r: 0.,
                g: 0.,
                b: 0.,
                a: style.back,
            })
            .text_color(style.color)
            .child(words);
    }
    // No box: the words drawn in black a little off each way first, as an edge round them.
    let offsets: [(f32, f32); 8] = [
        (-1., 0.),
        (1., 0.),
        (0., -1.),
        (0., 1.),
        (-1., -1.),
        (1., 1.),
        (-1., 1.),
        (1., -1.),
    ];
    line.children(offsets.map(|(x, y)| {
        div()
            .absolute()
            .top(edge * y)
            .bottom(-edge * y)
            .left(edge * x)
            .right(-edge * x)
            .px_2()
            .py_1()
            .text_color(gpui::black())
            .child(words.clone())
    }))
    .child(div().relative().text_color(style.color).child(words))
}

#[cfg(test)]
mod tests {
    #[test]
    fn times_and_kinds() {
        assert_eq!(super::clock(65.4), "1:05");
        assert_eq!(super::clock(3725.0), "1:02:05");
        assert!(super::plays("Clip.MP4") && super::plays("a.flac") && !super::plays("a.txt"));
        assert_eq!(super::speed_label(1.5), "1.5×");
        assert_eq!(super::speed_label(2.0), "2×");
    }

    #[test]
    fn subtitles_look_as_settings_say() {
        let mut p = crate::settings::Prefs::default();
        let s = super::SubStyle::of(&p);
        assert_eq!((s.scale, s.back), (1.0, 0.7));
        assert_eq!(s.color, gpui::rgb(0xffffff));
        p.sub_size = 130;
        p.sub_color = "yellow".into();
        p.sub_box = 0;
        let s = super::SubStyle::of(&p);
        assert_eq!((s.scale, s.back), (1.3, 0.0));
        assert_eq!(s.color, gpui::rgb(0xffe14d));
        // Settings saved before these were there read as the defaults.
        let old: crate::settings::Prefs = serde_json::from_str("{}").unwrap();
        assert_eq!(
            super::SubStyle::of(&old),
            super::SubStyle::of(&Default::default())
        );
    }

    #[test]
    fn frames_turn_by_quarters() {
        // 2 wide, 1 high: red then blue.
        let f = image::RgbaImage::from_raw(2, 1, vec![255, 0, 0, 255, 0, 0, 255, 255]).unwrap();
        let r = super::turned(&f, 1);
        assert_eq!(r.dimensions(), (1, 2));
        // Turned right, the left end is at the top.
        assert_eq!(r.get_pixel(0, 0).0, [255, 0, 0, 255]);
        let back = super::turned(&r, 3);
        assert_eq!(back, f);
        // Mirrored: blue then red; and back from turned and mirrored to plain.
        let m = super::turned(&f, super::MIRROR);
        assert_eq!(m.get_pixel(0, 0).0, [0, 0, 255, 255]);
        let both = super::turned(&f, 1 | super::MIRROR);
        assert_eq!(super::returned(both, 1 | super::MIRROR, 0), f);
        assert_eq!(
            super::returned(r.clone(), 1, 1 | super::MIRROR),
            super::turned(&f, 5)
        );
    }
}
