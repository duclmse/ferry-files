//! The player (the Tauri app's `src/app/video.rs`), in a pane in place of the files: a video or
//! a sound file decoded by ffmpeg (ferry-core's `ffmpeg::decode`), its pictures drawn as frames
//! and its sound played through the system's output (rodio). Seeking starts ffmpeg again at the
//! second asked for. The pictures follow the clock, which starts when the sound does.
//!
//! Also as there: the keys (Space or K, ← or J, → or L, M, F for full screen, C for subtitles),
//! going on from where each file was stopped (`resume.json`, beside `gpui.json`), the subtitle
//! files beside a video (`subs::beside`), and a window of its own (pop-out).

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
}

/// ffmpeg running for one start: its pictures and sound, and what stops them.
struct Run {
    children: Vec<Child>,
    frames: Option<Receiver<Vec<u8>>>,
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
    /// The subtitle files beside it (name, path), which is shown, and its cues.
    tracks: Vec<(String, String)>,
    sub_on: Option<usize>,
    cues: Vec<subs::Cue>,
    sub_error: Option<String>,
    input: Option<String>,
    info: Option<Info>,
    error: Option<String>,
    /// The picture's decoded size.
    size: (u32, u32),
    /// Where playing started from, and when (None while paused).
    from: f64,
    since: Option<Instant>,
    /// Frames shown since `from`.
    shown: u64,
    frame: Option<Arc<RenderImage>>,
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
                    this.tracks = found;
                    if let Some(i) = this.first_track(cx) {
                        this.show_track(Some(i), cx);
                    }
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
        PlayerView {
            media: m,
            focus: cx.focus_handle(),
            popped,
            full: false,
            full_os: false,
            resumed: None,
            noted: Instant::now(),
            tracks: vec![],
            sub_on: None,
            cues: vec![],
            sub_error: None,
            name,
            input: None,
            info: None,
            error: None,
            size: (0, 0),
            from: 0.0,
            since: None,
            shown: 0,
            frame: None,
            run: None,
            volume: 1.0,
            unmuted: None,
            bar: Rc::new(Cell::new(None)),
            ticking: false,
        }
    }

    /// Where playing is now, in seconds.
    fn at(&self) -> f64 {
        self.from + self.since.map_or(0.0, |s| s.elapsed().as_secs_f64())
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
                        let (tx, rx): (SyncSender<Vec<u8>>, _) = mpsc::sync_channel(6);
                        let n = (w * h * 4) as usize;
                        std::thread::spawn(move || loop {
                            let mut buf = vec![0u8; n];
                            if out.read_exact(&mut buf).is_err() || tx.send(buf).is_err() {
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
                        let volume = self.volume;
                        std::thread::spawn(move || play_sound(out, rx, volume));
                        run.sound = Some(tx);
                    }
                    run.children.push(child);
                }
                Err(e) => self.error = Some(e),
            }
        }
        self.run = Some(run);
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
        let Some(since) = self.since else { return };
        let due = (since.elapsed().as_secs_f64() * FPS as f64) as u64;
        let (w, h) = self.size;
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
        if let Some(px) = last {
            if let Some(frame) = image::RgbaImage::from_raw(w, h, px) {
                self.frame = Some(Arc::new(RenderImage::new(vec![image::Frame::new(frame)])));
            }
        }
    }

    /// Remembers where it is, to go on from there next time.
    fn note_place(&mut self) {
        self.noted = Instant::now();
        if self.run.is_some() {
            remember(&self.media.key(), self.at(), self.duration());
        }
    }

    /// Shows the subtitle file `i` of `tracks` (None: none), read in the background.
    fn show_track(&mut self, i: Option<usize>, cx: &mut Context<Self>) {
        self.sub_on = i;
        self.cues.clear();
        self.sub_error = None;
        cx.notify();
        let Some((_, path)) = i.and_then(|i| self.tracks.get(i)).cloned() else {
            return;
        };
        let dev = self.media.dev.clone();
        cx.spawn(async move |this, cx| {
            let read = cx
                .background_executor()
                .spawn(async move { subs::read(&dev, &path).map(|v| subs::cues(&v)) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.sub_on == i {
                    match read {
                        Ok(c) => this.cues = c,
                        Err(e) => {
                            this.sub_error = Some(format!("Couldn't show the subtitles: {e}"))
                        }
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// C: the subtitles off, or back on (`first_track`).
    fn toggle_subs(&mut self, cx: &mut Context<Self>) {
        if self.tracks.is_empty() {
            return;
        }
        let next = match self.sub_on {
            Some(_) => None,
            None => self.first_track(cx),
        };
        self.show_track(next, cx);
    }

    /// The subtitle file shown first: one in the first of the languages in Settings > Video
    /// that has one, else the first file.
    fn first_track(&self, cx: &App) -> Option<usize> {
        let names: Vec<String> = self.tracks.iter().map(|(n, _)| n.clone()).collect();
        let langs = subs::pref_langs(&crate::settings::prefs(cx).sub_langs);
        subs::default_shown(&names, &langs).first().copied()
    }

    /// The subtitles button: the next file, then none.
    fn next_track(&mut self, cx: &mut Context<Self>) {
        let next = match self.sub_on {
            None => Some(0),
            Some(i) if i + 1 < self.tracks.len() => Some(i + 1),
            Some(_) => None,
        };
        self.show_track(next, cx);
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
            let done = self.shown as f64 / FPS as f64;
            self.since = Some(Instant::now() - Duration::from_secs_f64(done));
            self.from -= done;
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
fn play_sound(out: impl Read + Send + 'static, ctl: mpsc::Receiver<SoundCtl>, volume: f32) {
    let Ok((_stream, handle)) = rodio::OutputStream::try_default() else {
        return;
    };
    let Ok(sink) = rodio::Sink::try_new(&handle) else {
        return;
    };
    sink.set_volume(volume);
    sink.append(Pcm {
        out: std::io::BufReader::with_capacity(64 * 1024, out),
    });
    loop {
        match ctl.recv_timeout(Duration::from_millis(200)) {
            Ok(SoundCtl::Pause) => sink.pause(),
            Ok(SoundCtl::Play) => sink.play(),
            Ok(SoundCtl::Volume(v)) => sink.set_volume(v),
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
        let words = if self.sub_on.is_some() {
            subs::at(&self.cues, self.at())
        } else {
            String::new()
        };
        let playing = self.since.is_some();
        let (at, dur) = (self.at().min(self.duration()), self.duration());
        let frac = if dur > 0.0 { (at / dur) as f32 } else { 0.0 };
        let bar = self.bar.clone();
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
        let body = div()
            .id("player")
            .track_focus(&self.focus)
            .key_context(CONTEXT)
            .on_action(cx.listener(|this, _: &PlayPause, _, cx| this.toggle(cx)))
            .on_action(cx.listener(|this, _: &Back, _, cx| this.skip(-BACK_S, cx)))
            .on_action(cx.listener(|this, _: &Forward, _, cx| this.skip(FORWARD_S, cx)))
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
                    .flex_1()
                    .min_h_0()
                    .relative()
                    .overflow_hidden()
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(gpui::rgb(0x000000))
                    .child(picture)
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
                                        .text_size(px(if self.full { 28. } else { 18. }))
                                        .text_center()
                                        .child(words),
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
                        let label = match self.sub_on.and_then(|i| self.tracks.get(i)) {
                            Some((n, _)) => format!("Subtitles: {n} (C). Click for the next."),
                            None => "Subtitles: off (C). Click to show them.".to_string(),
                        };
                        d.child(
                            div()
                                .rounded_md()
                                .when(self.sub_on.is_some(), |d| d.bg(t.selected))
                                .child(icon_button(
                                    "player-subs",
                                    Icon::Subtitles,
                                    label,
                                    true,
                                    t,
                                    cx.listener(|this, _, _, cx| this.next_track(cx)),
                                )),
                        )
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
                .into_any_element()
        } else {
            body.into_any_element()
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
