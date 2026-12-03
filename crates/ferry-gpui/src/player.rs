//! The player (the Tauri app's `src/app/video.rs`), in a pane in place of the files: a video or
//! a sound file decoded by ffmpeg (ferry-core's `ffmpeg::decode`), its pictures drawn as frames
//! and its sound played through the system's output (rodio). Seeking starts ffmpeg again at the
//! second asked for. The pictures follow the clock, which starts when the sound does.
//!
//! Also as there: the keys (Space or K, ← or J, → or L, M, F for full screen, C for subtitles),
//! going on from where each file was stopped (`resume.json`, beside `gpui.json`), the subtitle
//! files beside a video (`subs::beside`), and a window of its own (pop-out). On the picture: click
//! to play or pause, hold (or hold → or L) to play faster (Settings > Video), double-click the
//! left side to go back and the right side to go forward. A video can be turned by quarters.

mod audio;
mod input;
mod playback;
mod resume;
mod tracks;

use crate::icons::Icon;
use crate::theme::theme;
use crate::widgets::{icon, icon_button, word_button};
use audio::play_sound;
use ferry_core::device::Device;
use ferry_core::preview::ffmpeg::decode::{self, Info, CHANNELS, FPS, RATE};
use ferry_core::preview::subs;
use gpui::{
    actions, canvas, div, img, prelude::*, px, App, Bounds, Context, EventEmitter, FocusHandle,
    KeyBinding, MouseButton, MouseDownEvent, ObjectFit, Pixels, RenderImage, Window,
};
use resume::{remember, resume_at};
use std::cell::Cell;
use std::collections::BTreeMap;
use std::io::Read;
use std::process::Child;
use std::rc::Rc;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::sync::Arc;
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

/// The Tauri app's media keys (`keymap.rs`): K, J, L and M, as in video sites.
pub fn bind_keys(cx: &mut App) {
    let at = Some(CONTEXT);
    cx.bind_keys([
        KeyBinding::new("k", PlayPause, at),
        KeyBinding::new("space", PlayPause, at),
        KeyBinding::new("j", Back, at),
        KeyBinding::new("left", Back, at),
        KeyBinding::new("l", Forward, at),
        KeyBinding::new("right", Forward, at),
        KeyBinding::new("m", Mute, at),
        KeyBinding::new("f", FullScreen, at),
        KeyBinding::new("c", Subtitles, at),
        KeyBinding::new("escape", Leave, at),
    ]);
}

/// How long the picture (or → or L) is held before it plays faster.
const HOLD: Duration = Duration::from_millis(300);
/// The speeds offered for holding (Settings > Video).
pub const HOLD_SPEEDS: &[f64] = &[1.5, 2.0, 3.0, 4.0];

/// A video's quarter turns, kept from one video to the next.
static VIDEO_TURNS: AtomicU8 = AtomicU8::new(0);

/// A frame turned `q` quarter turns to the right.
fn turned(f: &image::RgbaImage, q: u8) -> image::RgbaImage {
    match q % 4 {
        1 => image::imageops::rotate90(f),
        2 => image::imageops::rotate180(f),
        3 => image::imageops::rotate270(f),
        _ => f.clone(),
    }
}

/// How far J goes back and L forward, in seconds.
pub const BACK_S: f64 = 5.0;
pub const FORWARD_S: f64 = 10.0;

pub fn plays(name: &str) -> bool {
    let x = name
        .rsplit_once('.')
        .map(|(_, x)| x.to_lowercase())
        .unwrap_or_default();
    VIDEO.contains(&x.as_str()) || AUDIO.contains(&x.as_str())
}

pub enum PlayerEvent {
    Close,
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
    /// Where it is (a pane's source key, "mac" for the computer), and the computer, for
    /// subtitle files dropped from either.
    pub src: String,
    pub mac: Arc<Device>,
}

/// A subtitle file: its name, its path and the device it is on.
#[derive(Clone)]
struct Track {
    name: String,
    path: String,
    dev: Arc<Device>,
}

impl Media {
    fn key(&self) -> String {
        format!("{}|{}|{}", self.path, self.size, self.mtime)
    }
}

/// What the sound's thread is told.
enum SoundCtl {
    Pause,
    Play,
    Volume(f32),
    Speed(f32),
}

/// ffmpeg running for one start: its pictures and sound, and what stops them.
struct Run {
    children: Vec<Child>,
    frames: Option<Receiver<(image::RgbaImage, u8)>>,
    sound: Option<mpsc::Sender<SoundCtl>>,
}

impl Drop for Run {
    fn drop(&mut self) {
        for c in &mut self.children {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

pub struct PlayerView {
    media: Media,
    name: String,
    /// The keys, once the player is clicked (or in a window of its own).
    pub focus: FocusHandle,
    /// In a window of its own.
    popped: bool,
    /// Full screen; whether the window was made full screen for it, and what had the keys.
    full: bool,
    full_os: bool,
    /// Gone on from where it was stopped last time (the second), till played on or moved.
    resumed: Option<f64>,
    /// When where it is was last noted.
    noted: Instant,
    /// The subtitle files beside it and those dropped on it; those shown (`subs_on`) (up to `subs::SHOWN_MAX`, the
    /// second at the top), with their cues once read; and those shown before C hid them.
    tracks: Vec<Track>,
    subs_on: Vec<(usize, Vec<subs::Cue>)>,
    last_shown: Vec<usize>,
    sub_error: Option<String>,
    /// The subtitles menu, open where it was asked for.
    subs_menu: Option<gpui::Point<Pixels>>,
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
    ticking: bool,
    /// The decoder has no more frames: where a video of unknown length ends.
    ended: bool,
}

impl EventEmitter<PlayerEvent> for PlayerView {}

impl PlayerView {
    /// A player for `m`, starting at `start` seconds (None: where it was stopped last time).
    pub fn new(m: Media, start: Option<f64>, popped: bool, cx: &mut Context<Self>) -> Self {
        let (dev, path, size, on_computer) = (m.dev.clone(), m.path.clone(), m.size, m.on_computer);
        let key = m.key();
        {
            let (dev, path) = (dev.clone(), path.clone());
            cx.spawn(async move |this, cx| {
                let found = cx
                    .background_executor()
                    .spawn(async move { subs::beside(&dev, &path) })
                    .await
                    .unwrap_or_default();
                let _ = this.update(cx, |this, cx| {
                    let dev = this.media.dev.clone();
                    let dropped = std::mem::take(&mut this.tracks);
                    this.tracks = found
                        .into_iter()
                        .map(|(name, path)| Track {
                            name,
                            path,
                            dev: dev.clone(),
                        })
                        .collect();
                    // Any dropped before these were found stay, shown.
                    if !dropped.is_empty() {
                        let shown: Vec<String> = this
                            .subs_on
                            .iter()
                            .filter_map(|(i, _)| dropped.get(*i).map(|t| t.name.clone()))
                            .collect();
                        this.subs_on.clear();
                        for t in dropped {
                            let on = shown.contains(&t.name);
                            let i = this.add_track(t);
                            if on {
                                this.show_track(i, cx);
                            }
                        }
                        return;
                    }
                    let first = this.first_tracks(cx);
                    this.set_shown(first, cx);
                });
            })
            .detach();
        }
        cx.spawn(async move |this, cx| {
            let got = cx
                .background_executor()
                .spawn(async move {
                    let input = decode::input(dev, &path, size, on_computer)?;
                    let info = decode::info(&input)?;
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
                        this.info = Some(info);
                        if this.error.is_none() {
                            this.resumed = back;
                            this.start(start.or(back).unwrap_or(0.0), cx);
                        }
                    }
                    Err(e) => this.error = Some(e),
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
        PlayerView {
            media: m,
            focus,
            popped,
            full: false,
            full_os: false,
            resumed: None,
            noted: Instant::now(),
            tracks: vec![],
            subs_on: vec![],
            last_shown: vec![],
            sub_error: None,
            subs_menu: None,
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
            turns: Arc::new(AtomicU8::new(VIDEO_TURNS.load(Ordering::Relaxed))),
            mouse_wait: None,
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
            ticking: false,
            ended: false,
        }
    }
}

impl Drop for PlayerView {
    fn drop(&mut self) {
        if self.run.is_some() {
            remember(&self.media.key(), self.at(), self.duration());
        }
        self.run = None;
    }
}

/// A speed as "1.5×".
pub fn speed_label(s: f64) -> String {
    format!("{s}×")
}

/// Seconds as 1:05 or 1:02:05.
fn clock(s: f64) -> String {
    let s = s.max(0.0) as u64;
    let (h, m, s) = (s / 3600, s / 60 % 60, s % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

impl Render for PlayerView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        for old in std::mem::take(&mut self.freed) {
            cx.drop_image(old, Some(window));
        }
        // Full screen left some other way (the window's own button).
        if self.full && self.full_os && !window.is_fullscreen() {
            self.full_os = false;
            self.full = false;
        }
        let words = self
            .subs_on
            .first()
            .map_or(String::new(), |(_, c)| subs::at(c, self.at()));
        let top_words = self
            .subs_on
            .get(1)
            .map_or(String::new(), |(_, c)| subs::at(c, self.at()));
        let sub_size = px(if self.full { 28. } else { 18. });
        let playing = self.since.is_some();
        let (at, dur) = (self.at().min(self.duration()), self.duration());
        let frac = if dur > 0.0 { (at / dur) as f32 } else { 0.0 };
        let bar = self.bar.clone();
        let area = self.area.clone();
        let video = self.info.as_ref().is_some_and(|i| i.size.is_some());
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
        let vp = window.viewport_size();
        let body =
            div()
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
                    cx.listener(|this, _, window, _| window.focus(&this.focus)),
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
                    this.take_drop("mac", &paths, cx)
                }))
                .when(self.full, |d| d.w(vp.width).h(vp.height))
                .when(!self.full, |d| d.size_full())
                .flex()
                .flex_col()
                .bg(t.bg)
                .when(!self.full, |d| {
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
                .when_some(self.resumed, |d, r| {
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
                            .child(word_button(
                                "player-over",
                                None,
                                "Start over",
                                false,
                                t,
                                cx.listener(|this, _, _, cx| {
                                    this.resumed = None;
                                    let playing = this.since.is_some();
                                    this.start(0.0, cx);
                                    if !playing {
                                        this.pause();
                                    }
                                }),
                            )),
                    )
                })
                .child(
                    div()
                        .id("player-picture")
                        .flex_1()
                        .min_h_0()
                        .relative()
                        .overflow_hidden()
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(gpui::rgb(0x000000))
                        .child(
                            canvas(move |b, _, _| area.set(Some(b)), |_, _, _, _| {})
                                .absolute()
                                .size_full(),
                        )
                        .child(picture)
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                if this.run.is_some() {
                                    this.wait(false, cx)
                                }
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
                        .on_click(cx.listener(|this, ev: &gpui::ClickEvent, _, cx| {
                            this.picture_click(ev, cx)
                        }))
                        .when(self.fast.is_some(), |d| {
                            d.child(
                                div()
                                    .absolute()
                                    .top_2()
                                    .right_2()
                                    .px_2()
                                    .rounded_md()
                                    .bg(gpui::rgba(0x000000b0))
                                    .text_color(gpui::white())
                                    .child(speed_label(self.rate)),
                            )
                        })
                        .when(!words.is_empty(), |d| {
                            d.child(
                                div()
                                    .absolute()
                                    .bottom(px(24.))
                                    .left_0()
                                    .right_0()
                                    .flex()
                                    .justify_center()
                                    .child(
                                        div()
                                            .max_w(gpui::relative(0.9))
                                            .px_2()
                                            .py_1()
                                            .rounded_md()
                                            .bg(gpui::rgba(0x000000b0))
                                            .text_color(gpui::white())
                                            .text_size(sub_size)
                                            .text_center()
                                            .child(words),
                                    ),
                            )
                        })
                        .when(!top_words.is_empty(), |d| {
                            d.child(
                                div()
                                    .absolute()
                                    .top(px(24.))
                                    .left_0()
                                    .right_0()
                                    .flex()
                                    .justify_center()
                                    .child(
                                        div()
                                            .max_w(gpui::relative(0.9))
                                            .px_2()
                                            .py_1()
                                            .rounded_md()
                                            .bg(gpui::rgba(0x000000b0))
                                            .text_color(gpui::white())
                                            .text_size(sub_size)
                                            .text_center()
                                            .child(top_words),
                                    ),
                            )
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
                        }),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .px_3()
                        .h(px(40.))
                        .child(icon_button(
                            "player-play",
                            if playing { Icon::Pause } else { Icon::Play },
                            if playing { "Pause" } else { "Play" },
                            true,
                            t,
                            cx.listener(|this, _, _, cx| this.toggle(cx)),
                        ))
                        .child(
                            div()
                                .w(px(110.))
                                .text_sm()
                                .text_color(t.muted)
                                .child(format!("{} / {}", clock(at), clock(dur))),
                        )
                        .child(
                            div()
                                .id("player-seek")
                                .relative()
                                .flex_1()
                                .h(px(8.))
                                .rounded_md()
                                .bg(t.line)
                                .child(
                                    canvas(move |b, _, _| bar.set(Some(b)), |_, _, _, _| {})
                                        .absolute()
                                        .size_full(),
                                )
                                .child(
                                    div()
                                        .absolute()
                                        .left_0()
                                        .top_0()
                                        .h_full()
                                        .w(gpui::relative(frac.clamp(0.0, 1.0)))
                                        .rounded_md()
                                        .bg(t.accent),
                                )
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, ev: &MouseDownEvent, _, cx| {
                                        this.seek_click(ev, cx)
                                    }),
                                ),
                        )
                        .child(icon_button(
                            "player-quieter",
                            Icon::Quieter,
                            "Quieter",
                            self.volume > 0.0,
                            t,
                            cx.listener(|this, _, _, cx| {
                                let v = this.volume - 0.1;
                                this.set_volume(v, cx)
                            }),
                        ))
                        .child(
                            div()
                                .w(px(40.))
                                .text_sm()
                                .text_color(t.muted)
                                .child(format!("{}%", (self.volume * 100.0).round())),
                        )
                        .child(icon_button(
                            "player-louder",
                            Icon::Louder,
                            "Louder",
                            self.volume < 1.0,
                            t,
                            cx.listener(|this, _, _, cx| {
                                let v = this.volume + 0.1;
                                this.set_volume(v, cx)
                            }),
                        ))
                        .when(!self.tracks.is_empty(), |d| {
                            d.child(
                                div()
                                    .rounded_md()
                                    .when(!self.subs_on.is_empty(), |d| d.bg(t.selected))
                                    .child(icon_button(
                                        "player-subs",
                                        Icon::Subtitles,
                                        "Subtitles (C)",
                                        true,
                                        t,
                                        cx.listener(|this, _, window, cx| {
                                            this.subs_menu = match this.subs_menu {
                                                Some(_) => None,
                                                None => Some(window.mouse_position()),
                                            };
                                            cx.notify();
                                        }),
                                    )),
                            )
                        })
                        .when(video, |d| {
                            d.child(icon_button(
                                "player-turn-left",
                                Icon::TurnLeft,
                                "Turn left",
                                true,
                                t,
                                cx.listener(|this, _, _, cx| this.turn(-1, cx)),
                            ))
                            .child(icon_button(
                                "player-turn-right",
                                Icon::TurnRight,
                                "Turn right",
                                true,
                                t,
                                cx.listener(|this, _, _, cx| this.turn(1, cx)),
                            ))
                        })
                        .child(icon_button(
                            "player-full",
                            Icon::FullScreen,
                            if self.full {
                                "Leave full screen (F or Esc)"
                            } else {
                                "Full screen (F)"
                            },
                            true,
                            t,
                            cx.listener(|this, _, window, cx| {
                                let on = !this.full;
                                this.set_full(on, window, cx)
                            }),
                        )),
                );
        // Over the full-screen picture too.
        let menu = self.subs_menu_view(3, cx);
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
                .into_any_element()
        } else {
            body.children(menu).into_any_element()
        }
    }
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
    fn frames_turn_by_quarters() {
        // 2 wide, 1 high: red then blue.
        let f = image::RgbaImage::from_raw(2, 1, vec![255, 0, 0, 255, 0, 0, 255, 255]).unwrap();
        let r = super::turned(&f, 1);
        assert_eq!(r.dimensions(), (1, 2));
        // Turned right, the left end is at the top.
        assert_eq!(r.get_pixel(0, 0).0, [255, 0, 0, 255]);
        let back = super::turned(&r, 3);
        assert_eq!(back, f);
        assert_eq!(super::turned(&f, 4), f);
    }
}
