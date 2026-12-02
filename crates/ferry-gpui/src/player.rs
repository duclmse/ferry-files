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

use crate::icons::Icon;
use crate::theme::theme;
use crate::widgets::{icon, icon_button, word_button};
use ferry_core::device::Device;
use ferry_core::preview::ffmpeg::decode::{self, Info, CHANNELS, FPS, RATE};
use ferry_core::preview::subs;
use gpui::{
    actions, canvas, div, img, prelude::*, px, App, Bounds, Context, EventEmitter, FocusHandle,
    KeyBinding, MouseButton, MouseDownEvent, ObjectFit, Pixels, RenderImage, Window,
};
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
fn turned(f: image::RgbaImage, q: u8) -> image::RgbaImage {
    match q % 4 {
        1 => image::imageops::rotate90(&f),
        2 => image::imageops::rotate180(&f),
        3 => image::imageops::rotate270(&f),
        _ => f,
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

/// Where each file was stopped: "path|size|mtime" → (seconds, when, in seconds since 1970).
type Resumes = BTreeMap<String, (f64, u64)>;
/// How many are remembered; the ones played longest ago are forgotten first.
const RESUME_KEEP: usize = 300;
/// Stopped before this, or this close to the end: it starts from the beginning next time.
const RESUME_EDGE: f64 = 5.0;

fn resume_file() -> std::path::PathBuf {
    crate::store::file().with_file_name("resume.json")
}

fn resumes() -> Resumes {
    std::fs::read(resume_file())
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

/// Where `key` was stopped, if it's worth going on from.
fn resume_at(key: &str, duration: f64) -> Option<f64> {
    let (t, _) = *resumes().get(key)?;
    (t >= RESUME_EDGE && t < duration - RESUME_EDGE).then_some(t)
}

/// Notes `t` (of `duration`) as where `key` is, or forgets it near the start or the end; false
/// when nothing changed.
fn note_resume(all: &mut Resumes, key: &str, t: f64, duration: f64, now: u64) -> bool {
    if duration <= 0.0 {
        return false;
    }
    if t >= RESUME_EDGE && t < duration - RESUME_EDGE {
        all.insert(key.to_string(), (t, now));
        while all.len() > RESUME_KEEP {
            let oldest = all.iter().min_by_key(|(_, v)| v.1).map(|(k, _)| k.clone());
            match oldest {
                Some(k) => all.remove(&k),
                None => break,
            };
        }
        true
    } else {
        all.remove(key).is_some()
    }
}

fn remember(key: &str, t: f64, duration: f64) {
    let mut all = resumes();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    if note_resume(&mut all, key, t, duration, now) {
        let at = resume_file();
        if let Some(dir) = at.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Ok(text) = serde_json::to_vec(&all) {
            let part = at.with_extension("json.part");
            if std::fs::write(&part, text).is_ok() {
                let _ = std::fs::rename(&part, &at);
            }
        }
    }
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
    /// The last frame and the turns it has, to turn it again while paused.
    last: Option<(image::RgbaImage, u8)>,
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
            last: None,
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
        }
    }

    /// Where playing is now, in seconds.
    fn at(&self) -> f64 {
        self.from
            + self
                .since
                .map_or(0.0, |s| s.elapsed().as_secs_f64() * self.rate)
    }

    fn duration(&self) -> f64 {
        self.info.as_ref().map_or(0.0, |i| i.duration)
    }

    /// Plays from `at` seconds: ffmpeg is started again there.
    fn start(&mut self, at: f64, cx: &mut Context<Self>) {
        let (Some(input), Some(info)) = (self.input.clone(), self.info.clone()) else {
            return;
        };
        self.run = None;
        let at = at.clamp(0.0, (self.duration() - 0.1).max(0.0));
        let mut run = Run {
            children: vec![],
            frames: None,
            sound: None,
        };
        let (w, h) = self.size;
        if info.size.is_some() && w > 0 {
            match decode::frames(&input, at, w, h) {
                Ok(mut child) => {
                    if let Some(mut out) = child.stdout.take() {
                        // A few frames ahead at most: ffmpeg waits while they're unshown.
                        let (tx, rx): (SyncSender<(image::RgbaImage, u8)>, _) =
                            mpsc::sync_channel(6);
                        let n = (w * h * 4) as usize;
                        let turns = self.turns.clone();
                        std::thread::spawn(move || loop {
                            let mut buf = vec![0u8; n];
                            if out.read_exact(&mut buf).is_err() {
                                break;
                            }
                            let Some(f) = image::RgbaImage::from_raw(w, h, buf) else {
                                break;
                            };
                            let q = turns.load(Ordering::Relaxed) % 4;
                            if tx.send((turned(f, q), q)).is_err() {
                                break;
                            }
                        });
                        run.frames = Some(rx);
                    }
                    run.children.push(child);
                }
                Err(e) => self.error = Some(e),
            }
        }
        if info.sound {
            match decode::sound(&input, at) {
                Ok(mut child) => {
                    if let Some(out) = child.stdout.take() {
                        let (tx, rx) = mpsc::channel();
                        let (volume, rate) = (self.volume, self.rate as f32);
                        std::thread::spawn(move || play_sound(out, rx, volume, rate));
                        run.sound = Some(tx);
                    }
                    run.children.push(child);
                }
                Err(e) => self.error = Some(e),
            }
        }
        self.run = Some(run);
        self.origin = at;
        self.from = at;
        self.shown = 0;
        self.since = Some(Instant::now());
        self.tick(cx);
        cx.notify();
    }

    /// While playing: the frame due now is shown, about each frame's time.
    fn tick(&mut self, cx: &mut Context<Self>) {
        if self.ticking {
            return;
        }
        self.ticking = true;
        cx.spawn(async move |this, cx| loop {
            cx.background_executor()
                .timer(Duration::from_millis(1000 / FPS as u64 / 2))
                .await;
            let more = this
                .update(cx, |this, cx| {
                    let on = this.since.is_some();
                    if on {
                        if this.noted.elapsed() > Duration::from_secs(5) {
                            this.note_place();
                        }
                        if this.resumed.is_some_and(|r| this.at() > r + 10.0) {
                            this.resumed = None;
                        }
                        this.next_frame();
                        if this.at() >= this.duration() && this.duration() > 0.0 {
                            this.pause();
                        }
                        cx.notify();
                    }
                    if !on {
                        this.ticking = false;
                    }
                    on
                })
                .unwrap_or(false);
            if !more {
                break;
            }
        })
        .detach();
    }

    fn next_frame(&mut self) {
        if self.since.is_none() {
            return;
        }
        let due = ((self.at() - self.origin) * FPS as f64) as u64;
        let Some(rx) = self.run.as_ref().and_then(|r| r.frames.as_ref()) else {
            return;
        };
        let mut last = None;
        while self.shown <= due {
            match rx.try_recv() {
                Ok(f) => {
                    self.shown += 1;
                    last = Some(f);
                }
                Err(_) => break,
            }
        }
        if let Some(f) = last {
            self.last = Some(f);
            self.show_last();
        }
    }

    /// Shows the last frame, turned as the player is now.
    fn show_last(&mut self) {
        let want = self.turns.load(Ordering::Relaxed) % 4;
        let Some((f, q)) = self.last.take() else {
            return;
        };
        let f = if q == want {
            f
        } else {
            turned(f, (want + 4 - q) % 4)
        };
        self.frame = Some(Arc::new(RenderImage::new(vec![image::Frame::new(
            f.clone(),
        )])));
        self.last = Some((f, want));
    }

    /// Turns the video `by` quarter turns (to the left when below 0); the next video is turned
    /// the same.
    fn turn(&mut self, by: i8, cx: &mut Context<Self>) {
        let q = (self.turns.load(Ordering::Relaxed) as i8 + by).rem_euclid(4) as u8;
        self.turns.store(q, Ordering::Relaxed);
        VIDEO_TURNS.store(q, Ordering::Relaxed);
        self.show_last();
        cx.notify();
    }

    /// Sets how fast the clock (and the sound) runs, from where it is now.
    fn set_rate(&mut self, r: f64) {
        if self.since.is_some() {
            self.from = self.at();
            self.since = Some(Instant::now());
        }
        self.rate = r;
        if let Some(s) = self.run.as_ref().and_then(|r| r.sound.as_ref()) {
            let _ = s.send(SoundCtl::Speed(r as f32));
        }
    }

    /// Plays at the speed in Settings > Video, from paused too, till `stop_fast`.
    fn start_fast(&mut self, cx: &mut Context<Self>) {
        if self.fast.is_some() || self.run.is_none() {
            return;
        }
        let paused = self.since.is_none();
        self.fast = Some(paused);
        self.set_rate(crate::settings::prefs(cx).hold_speed);
        if paused {
            self.toggle(cx);
        }
        cx.notify();
    }

    /// Back to the usual speed, and paused again if it was.
    fn stop_fast(&mut self, cx: &mut Context<Self>) {
        let Some(paused) = self.fast.take() else {
            return;
        };
        self.set_rate(1.0);
        if paused {
            self.pause();
        }
        cx.notify();
    }

    /// Starts waiting to see whether a press is held: the mouse's, or a key's.
    fn wait(&mut self, key: bool, cx: &mut Context<Self>) {
        self.waits += 1;
        let n = self.waits;
        if key {
            self.key_wait = Some(n);
        } else {
            self.mouse_wait = Some(n);
        }
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(HOLD).await;
            let _ = this.update(cx, |this, cx| {
                let slot = if key {
                    &mut this.key_wait
                } else {
                    &mut this.mouse_wait
                };
                if *slot == Some(n) {
                    *slot = None;
                    this.start_fast(cx);
                }
            });
        })
        .detach();
    }

    /// Forward: from a key, played faster while the key is held, else on 10 s when let go;
    /// chosen some other way, on 10 s.
    fn forward(&mut self, cx: &mut Context<Self>) {
        let key = self
            .last_key
            .as_ref()
            .filter(|(_, at)| at.elapsed() < Duration::from_millis(100))
            .map(|(k, _)| k.clone());
        match key {
            // The key's repeats while it's held.
            Some(_) if self.key_wait.is_some() || self.fast.is_some() => {}
            Some(k) => {
                self.held_key = Some(k);
                self.wait(true, cx);
            }
            None => self.skip(FORWARD_S, cx),
        }
    }

    fn key_up(&mut self, ev: &gpui::KeyUpEvent, cx: &mut Context<Self>) {
        if self.held_key.as_deref() != Some(ev.keystroke.key.as_str()) {
            return;
        }
        self.held_key = None;
        if self.key_wait.take().is_some() {
            self.skip(FORWARD_S, cx);
        } else {
            self.stop_fast(cx);
        }
    }

    /// The mouse let go on the picture (`inside`) or elsewhere: a hold ends.
    fn mouse_up(&mut self, inside: bool, cx: &mut Context<Self>) {
        if self.mouse_wait.take().is_none() && self.fast.is_some() {
            self.stop_fast(cx);
            self.swallow = inside;
        }
    }

    /// A click on the picture plays or pauses; a double-click goes back on its left side and
    /// forward on its right (its first click played or paused, so that's undone).
    fn picture_click(&mut self, ev: &gpui::ClickEvent, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.swallow) || self.run.is_none() {
            return;
        }
        self.toggle(cx);
        if ev.click_count() == 2 {
            let left = self.area.get().is_some_and(|b| {
                let x: f32 = (ev.position().x - b.origin.x).into();
                let w: f32 = b.size.width.into();
                x < w / 2.0
            });
            self.skip(if left { -BACK_S } else { FORWARD_S }, cx);
        }
    }

    /// Remembers where it is, to go on from there next time.
    fn note_place(&mut self) {
        self.noted = Instant::now();
        if self.run.is_some() {
            remember(&self.media.key(), self.at(), self.duration());
        }
    }

    /// Shows the subtitle file `i` of `tracks` too, read in the background; with as many shown
    /// as there can be, in place of the first of them.
    fn show_track(&mut self, i: usize, cx: &mut Context<Self>) {
        if self.subs_on.iter().any(|(j, _)| *j == i) {
            return;
        }
        let Some(Track { path, dev, .. }) = self.tracks.get(i).cloned() else {
            return;
        };
        if self.subs_on.len() >= subs::SHOWN_MAX {
            self.subs_on.remove(0);
        }
        self.subs_on.push((i, vec![]));
        self.sub_error = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let read = cx
                .background_executor()
                .spawn(async move { subs::read(&dev, &path).map(|v| subs::cues(&v)) })
                .await;
            let _ = this.update(cx, |this, cx| {
                let Some(at) = this.subs_on.iter().position(|(j, _)| *j == i) else {
                    return;
                };
                match read {
                    Ok(c) => this.subs_on[at].1 = c,
                    Err(e) => {
                        this.subs_on.remove(at);
                        this.sub_error = Some(format!("Couldn't show the subtitles: {e}"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn hide_track(&mut self, i: usize, cx: &mut Context<Self>) {
        self.subs_on.retain(|(j, _)| *j != i);
        cx.notify();
    }

    /// Shows the subtitle files `on` in place of those shown.
    fn set_shown(&mut self, on: Vec<usize>, cx: &mut Context<Self>) {
        self.subs_on.clear();
        self.sub_error = None;
        for i in on {
            self.show_track(i, cx);
        }
        cx.notify();
    }

    /// Adds a subtitle file, in place of one with the same name; its index.
    fn add_track(&mut self, t: Track) -> usize {
        match self.tracks.iter().position(|o| o.name == t.name) {
            Some(i) => {
                self.tracks[i] = t;
                // Read again, as the file may differ.
                self.subs_on.retain(|(j, _)| *j != i);
                i
            }
            None => {
                self.tracks.push(t);
                self.tracks.len() - 1
            }
        }
    }

    /// Subtitle files dropped on the player, from `src` ("mac" for the computer): added and
    /// shown.
    fn take_drop(&mut self, src: &str, paths: &[String], cx: &mut Context<Self>) {
        let dev = if src == self.media.src {
            self.media.dev.clone()
        } else if src == "mac" {
            self.media.mac.clone()
        } else {
            self.sub_error =
                Some("Drop subtitle files from the computer or from beside the video.".into());
            cx.notify();
            return;
        };
        let subs: Vec<&String> = paths
            .iter()
            .filter(|p| subs::is_subtitle(ferry_core::device::basename(p)))
            .collect();
        if subs.is_empty() {
            self.sub_error = Some("Only .srt, .sub and .vtt files can be dropped here.".into());
            cx.notify();
            return;
        }
        for path in subs {
            let i = self.add_track(Track {
                name: ferry_core::device::basename(path).to_string(),
                path: path.clone(),
                dev: dev.clone(),
            });
            self.show_track(i, cx);
        }
    }

    /// C: the subtitles off, or back on (those shown last, else `first_tracks`).
    fn toggle_subs(&mut self, cx: &mut Context<Self>) {
        if self.tracks.is_empty() {
            return;
        }
        if !self.subs_on.is_empty() {
            self.last_shown = self.subs_on.iter().map(|(i, _)| *i).collect();
            self.set_shown(vec![], cx);
            return;
        }
        let n = self.tracks.len();
        let last: Vec<usize> = self.last_shown.iter().copied().filter(|i| *i < n).collect();
        let on = if last.is_empty() {
            self.first_tracks(cx)
        } else {
            last
        };
        self.set_shown(on, cx);
    }

    /// The subtitle files shown first: one in each of the languages in Settings > Video, in
    /// that order; none of them there, the first file.
    fn first_tracks(&self, cx: &App) -> Vec<usize> {
        let names: Vec<String> = self.tracks.iter().map(|t| t.name.clone()).collect();
        let langs = subs::pref_langs(&crate::settings::prefs(cx).sub_langs);
        subs::default_shown(&names, &langs)
    }

    /// The subtitles menu: Off, then each file, ticked when shown; drawn over what's drawn
    /// with a lower `priority`.
    fn subs_menu_view(&self, priority: usize, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let at = self.subs_menu?;
        let t = theme(cx);
        let shown: Vec<usize> = self.subs_on.iter().map(|(i, _)| *i).collect();
        let mut m = crate::widgets::menu_box(t).child(crate::widgets::menu_item(
            "subs-off",
            if shown.is_empty() {
                Icon::Check
            } else {
                Icon::Blank
            },
            "Off",
            "",
            true,
            t,
            cx.listener(|this, _, _, cx| {
                this.subs_menu = None;
                this.set_shown(vec![], cx)
            }),
        ));
        for (i, Track { name, .. }) in self.tracks.iter().enumerate() {
            let on = shown.contains(&i);
            m = m.child(crate::widgets::menu_item(
                ("subs-track", i),
                if on { Icon::Check } else { Icon::Blank },
                name.clone(),
                if shown.get(1) == Some(&i) { "top" } else { "" },
                true,
                t,
                cx.listener(move |this, _, _, cx| {
                    if on {
                        this.hide_track(i, cx)
                    } else {
                        this.show_track(i, cx)
                    }
                }),
            ));
        }
        let m = m.child(crate::widgets::separator(t)).child(
            div()
                .px_2()
                .py_1()
                .max_w(px(260.))
                .text_xs()
                .text_color(t.muted)
                .child("Up to two at once: the second shows at the top."),
        );
        Some(
            gpui::deferred(
                gpui::anchored().position(at).snap_to_window().child(
                    m.id("subs-menu")
                        .occlude()
                        .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                            this.subs_menu = None;
                            cx.notify();
                        })),
                ),
            )
            .with_priority(priority),
        )
    }

    fn set_full(&mut self, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        if on == self.full {
            return;
        }
        self.full = on;
        if on {
            self.full_os = !window.is_fullscreen();
            if self.full_os {
                window.toggle_fullscreen();
            }
        } else if std::mem::take(&mut self.full_os) && window.is_fullscreen() {
            window.toggle_fullscreen();
        }
        window.focus(&self.focus);
        cx.notify();
    }

    /// Opens this file in a window of its own, at the moment it's at, and closes it here.
    fn pop_out(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (m, at) = (self.media.clone(), self.at());
        let title = m.name.clone();
        let bounds = Bounds::centered(None, gpui::size(px(960.), px(600.)), cx);
        let opened = cx.open_window(
            gpui::WindowOptions {
                titlebar: Some(gpui::TitlebarOptions {
                    title: Some(title.into()),
                    ..Default::default()
                }),
                window_bounds: Some(gpui::WindowBounds::Windowed(bounds)),
                ..Default::default()
            },
            move |window, cx| {
                let v = cx.new(|cx| PlayerView::new(m, Some(at), true, cx));
                window.focus(&v.read(cx).focus);
                v
            },
        );
        match opened {
            Ok(_) => self.close(window, cx),
            Err(e) => {
                self.error = Some(format!("Couldn't open a window for it: {e}"));
                cx.notify();
            }
        }
    }

    fn pause(&mut self) {
        if self.since.is_none() {
            return;
        }
        self.from = self.at();
        self.since = None;
        self.noted = Instant::now();
        if self.run.is_some() {
            remember(&self.media.key(), self.from, self.duration());
        }
        if let Some(s) = self.run.as_ref().and_then(|r| r.sound.as_ref()) {
            let _ = s.send(SoundCtl::Pause);
        }
    }

    pub fn toggle(&mut self, cx: &mut Context<Self>) {
        if self.since.is_some() {
            self.pause();
        } else if self.run.is_none() || self.at() >= self.duration() - 0.2 {
            let at = if self.at() >= self.duration() - 0.2 {
                0.0
            } else {
                self.from
            };
            self.start(at, cx);
        } else {
            // Going on from where it paused: the frames waiting are timed from now.
            self.from = self.origin + self.shown as f64 / FPS as f64;
            self.since = Some(Instant::now());
            if let Some(s) = self.run.as_ref().and_then(|r| r.sound.as_ref()) {
                let _ = s.send(SoundCtl::Play);
            }
            self.tick(cx);
        }
        cx.notify();
    }

    /// Sound off, or back on at the volume it had.
    pub fn toggle_mute(&mut self, cx: &mut Context<Self>) {
        let v = match self.unmuted.take() {
            Some(v) => v,
            None if self.volume > 0.0 => {
                self.unmuted = Some(self.volume);
                0.0
            }
            None => 1.0,
        };
        self.set_volume(v, cx);
    }

    /// Goes `by` seconds on (back when below 0), playing or paused as it was.
    pub fn skip(&mut self, by: f64, cx: &mut Context<Self>) {
        if self.run.is_none() {
            return;
        }
        self.resumed = None;
        let playing = self.since.is_some();
        self.start(self.at() + by, cx);
        if !playing {
            self.pause();
        }
    }

    fn set_volume(&mut self, v: f32, cx: &mut Context<Self>) {
        self.volume = v.clamp(0.0, 1.0);
        if self.volume > 0.0 {
            self.unmuted = None;
        }
        if let Some(s) = self.run.as_ref().and_then(|r| r.sound.as_ref()) {
            let _ = s.send(SoundCtl::Volume(self.volume));
        }
        cx.notify();
    }

    fn seek_click(&mut self, ev: &MouseDownEvent, cx: &mut Context<Self>) {
        let Some(b) = self.bar.get() else { return };
        let x: f32 = (ev.position.x - b.origin.x).into();
        let w: f32 = b.size.width.into();
        if w <= 0.0 {
            return;
        }
        let at = (x / w).clamp(0.0, 1.0) as f64 * self.duration();
        self.resumed = None;
        let playing = self.since.is_some();
        self.start(at, cx);
        if !playing {
            // Shows the frame there, then waits.
            self.pause();
        }
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.note_place();
        self.set_full(false, window, cx);
        self.run = None;
        self.since = None;
        if self.popped {
            window.remove_window();
        } else {
            cx.emit(PlayerEvent::Close);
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

/// Plays 16-bit samples read from `out` until it ends or the player stops it (the sender gone).
fn play_sound(
    out: impl Read + Send + 'static,
    ctl: mpsc::Receiver<SoundCtl>,
    volume: f32,
    speed: f32,
) {
    let Ok((_stream, handle)) = rodio::OutputStream::try_default() else {
        return;
    };
    let Ok(sink) = rodio::Sink::try_new(&handle) else {
        return;
    };
    sink.set_volume(volume);
    sink.set_speed(speed);
    sink.append(Pcm {
        out: std::io::BufReader::with_capacity(64 * 1024, out),
    });
    loop {
        match ctl.recv_timeout(Duration::from_millis(200)) {
            Ok(SoundCtl::Pause) => sink.pause(),
            Ok(SoundCtl::Play) => sink.play(),
            Ok(SoundCtl::Volume(v)) => sink.set_volume(v),
            Ok(SoundCtl::Speed(s)) => sink.set_speed(s),
            Err(mpsc::RecvTimeoutError::Timeout) if sink.empty() => break,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
    sink.stop();
}

/// ffmpeg's sound as rodio takes it.
struct Pcm<R: Read> {
    out: std::io::BufReader<R>,
}

impl<R: Read> Iterator for Pcm<R> {
    type Item = i16;

    fn next(&mut self) -> Option<i16> {
        let mut b = [0u8; 2];
        self.out.read_exact(&mut b).ok()?;
        Some(i16::from_le_bytes(b))
    }
}

impl<R: Read> rodio::Source for Pcm<R> {
    fn current_frame_len(&self) -> Option<usize> {
        None
    }

    fn channels(&self) -> u16 {
        CHANNELS
    }

    fn sample_rate(&self) -> u32 {
        RATE
    }

    fn total_duration(&self) -> Option<Duration> {
        None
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
                        .child(word_button(
                            "player-play",
                            None,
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
                            Icon::Down,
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
                            Icon::Plus,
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
        let r = super::turned(f.clone(), 1);
        assert_eq!(r.dimensions(), (1, 2));
        // Turned right, the left end is at the top.
        assert_eq!(r.get_pixel(0, 0).0, [255, 0, 0, 255]);
        let back = super::turned(r, 3);
        assert_eq!(back, f);
        assert_eq!(super::turned(f.clone(), 4), f);
    }

    #[test]
    fn where_it_stopped_is_kept_unless_near_an_edge() {
        let mut all = super::Resumes::new();
        assert!(super::note_resume(&mut all, "a", 60.0, 600.0, 1));
        assert_eq!(all["a"], (60.0, 1));
        // Near the start or the end: forgotten.
        assert!(super::note_resume(&mut all, "a", 597.0, 600.0, 2));
        assert!(all.is_empty());
        assert!(!super::note_resume(&mut all, "b", 2.0, 600.0, 3));
        // Past the most kept, the one played longest ago goes.
        for i in 0..=super::RESUME_KEEP as u64 {
            super::note_resume(&mut all, &format!("k{i}"), 30.0, 600.0, 10 + i);
        }
        assert_eq!(all.len(), super::RESUME_KEEP);
        assert!(!all.contains_key("k0") && all.contains_key("k1"));
    }
}
