//! The player (the Tauri app's `src/app/video.rs`), in a pane in place of the files: a video or
//! a sound file decoded by ffmpeg (ferry-core's `ffmpeg::decode`), its pictures drawn as frames
//! and its sound played through the system's output (rodio). Seeking starts ffmpeg again at the
//! second asked for. The pictures follow the clock, which starts when the sound does.

use crate::icons::Icon;
use crate::theme::theme;
use crate::widgets::{icon, icon_button, word_button};
use ferry_core::device::Device;
use ferry_core::preview::ffmpeg::decode::{self, Info, CHANNELS, FPS, RATE};
use gpui::{
    actions, canvas, div, img, prelude::*, px, App, Bounds, Context, EventEmitter, KeyBinding,
    MouseButton, MouseDownEvent, ObjectFit, Pixels, RenderImage, Window,
};
use std::cell::Cell;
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

actions!(player, [PlayPause, Back, Forward, Mute]);

/// The key context the pane has while it shows the player.
pub const CONTEXT: &str = "Player";

/// The Tauri app's media keys (`keymap.rs`): K, J, L and M, as in video sites.
pub fn bind_keys(cx: &mut App) {
    let at = Some(CONTEXT);
    cx.bind_keys([
        KeyBinding::new("k", PlayPause, at),
        KeyBinding::new("j", Back, at),
        KeyBinding::new("l", Forward, at),
        KeyBinding::new("m", Mute, at),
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
    name: String,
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
    pub fn new(
        dev: Arc<Device>,
        path: String,
        size: u64,
        on_computer: bool,
        name: String,
        cx: &mut Context<Self>,
    ) -> Self {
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
                        this.input = Some(input);
                        this.info = Some(info);
                        if this.error.is_none() {
                            this.start(0.0, cx);
                        }
                    }
                    Err(e) => this.error = Some(e),
                }
                cx.notify();
            });
        })
        .detach();
        PlayerView {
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

    fn pause(&mut self) {
        if self.since.is_none() {
            return;
        }
        self.from = self.at();
        self.since = None;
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
        let playing = self.since.is_some();
        self.start(at, cx);
        if !playing {
            // Shows the frame there, then waits.
            self.pause();
        }
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        self.run = None;
        self.since = None;
        cx.emit(PlayerEvent::Close);
    }
}

impl Drop for PlayerView {
    fn drop(&mut self) {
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
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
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
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(t.bg)
            .child(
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
                    .child(icon_button(
                        "player-close",
                        Icon::Close,
                        "Close the player",
                        true,
                        t,
                        cx.listener(|this, _, _, cx| this.close(cx)),
                    )),
            )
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
                    .child(picture),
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
                    )),
            )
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
}
