//! The player's playing: the clock, ffmpeg's start and seeking, speed and volume, full screen and pop-out.

use super::*;

impl PlayerView {
    /// Where playing is now, in seconds.
    pub(super) fn at(&self) -> f64 {
        self.from
            + self
                .since
                .map_or(0.0, |s| s.elapsed().as_secs_f64() * self.rate)
    }

    pub(super) fn duration(&self) -> f64 {
        self.info.as_ref().map_or(0.0, |i| i.duration)
    }

    /// Plays from `at` seconds: ffmpeg is started again there.
    pub(super) fn start(&mut self, at: f64, cx: &mut Context<Self>) {
        self.begin(at, true, cx)
    }

    /// Starts ffmpeg at `at` seconds, playing, or (`play` false) waiting there on its picture.
    pub(super) fn begin(&mut self, at: f64, play: bool, cx: &mut Context<Self>) {
        let (Some(input), Some(info)) = (self.input.clone(), self.info.clone()) else {
            return;
        };
        self.run = None;
        self.ended = false;
        self.runs += 1;
        // With no known length there is no end to clamp to.
        let at = if self.duration() > 0.0 {
            at.clamp(0.0, (self.duration() - 0.1).max(0.0))
        } else {
            at.max(0.0)
        };
        let mut run = Run {
            children: vec![],
            frames: None,
            sound: None,
        };
        let (w, h) = self.size;
        if info.size.is_some() && w > 0 {
            match decode::frames(&input, at, w, h) {
                Ok(mut child) => {
                    let n = (w * h * 4) as usize;
                    if let Some(frames) = child.take_frames(n) {
                        // A few frames ahead at most: decoding waits while they're unshown.
                        let (tx, rx): (SyncSender<(image::RgbaImage, u8)>, _) =
                            mpsc::sync_channel(6);
                        let turns = self.turns.clone();
                        std::thread::spawn(move || {
                            for buf in frames {
                                let Some(f) = image::RgbaImage::from_raw(w, h, buf) else {
                                    break;
                                };
                                let q = turns.load(Ordering::Relaxed);
                                let sent = if q == 0 { f } else { turned(&f, q) };
                                if tx.send((sent, q)).is_err() {
                                    break;
                                }
                            }
                        });
                        run.frames = Some(rx);
                    }
                    run.children.push(child);
                }
                Err(e) => self.error = Some(e),
            }
        }
        self.run = Some(run);
        // The sound only once it plays: a video waiting paused (the preview's, a step through
        // a folder) doesn't start a second ffmpeg or open the sound device.
        if play {
            self.start_sound(at);
        }
        self.origin = at;
        self.from = at;
        self.shown = 0;
        self.since = play.then(Instant::now);
        if play {
            self.tick(cx);
        } else {
            self.peek(cx);
        }
        cx.notify();
    }

    /// Starts the sound at `at` seconds, playing, for the run going on, if it has sound and
    /// none yet.
    fn start_sound(&mut self, at: f64) {
        let (Some(input), Some(info)) = (self.input.clone(), self.info.as_ref()) else {
            return;
        };
        if !info.sound || self.run.as_ref().is_none_or(|r| r.sound.is_some()) {
            return;
        }
        let (volume, rate) = (self.volume, self.rate as f32);
        match decode::sound(&input, at) {
            Ok(mut child) => {
                let out = child.take_out();
                let Some(run) = self.run.as_mut() else {
                    return;
                };
                if let Some(out) = out {
                    let (tx, rx) = mpsc::channel();
                    std::thread::spawn(move || play_sound(out, rx, volume, rate));
                    run.sound = Some(tx);
                }
                run.children.push(child);
            }
            Err(e) => self.error = Some(e),
        }
    }

    /// Waiting paused: shows the first picture when ffmpeg has it (looked for every 8 ms, for
    /// up to 3 s: it comes in about 90 ms from a file on the computer).
    fn peek(&mut self, cx: &mut Context<Self>) {
        let n = self.runs;
        cx.spawn(async move |this, cx| {
            for _ in 0..375 {
                cx.background_executor()
                    .timer(Duration::from_millis(8))
                    .await;
                let more = this
                    .update(cx, |this, cx| {
                        if this.runs != n || this.since.is_some() {
                            return false;
                        }
                        let Some(rx) = this.run.as_ref().and_then(|r| r.frames.as_ref()) else {
                            return false;
                        };
                        match rx.try_recv() {
                            Ok((f, q)) => {
                                this.shown += 1;
                                this.put_frame(f, q);
                                cx.notify();
                                false
                            }
                            Err(mpsc::TryRecvError::Empty) => true,
                            Err(mpsc::TryRecvError::Disconnected) => {
                                this.ended = true;
                                false
                            }
                        }
                    })
                    .unwrap_or(false);
                if !more {
                    break;
                }
            }
        })
        .detach();
    }

    /// Puts a frame to be freed at the next render, if it was ever drawn: one that never was
    /// isn't in the atlas, so dropping it is enough (a video playing where nothing renders it
    /// would otherwise pile up a picture a frame).
    fn free_frame(&mut self) {
        if let Some(old) = self.frame.take() {
            retire(&mut self.freed, old, self.painted);
        }
        self.painted = false;
    }

    /// Hands over every picture still held, for the caller to free from the atlas (the player
    /// is going away without `close`).
    pub fn take_images(&mut self) -> Vec<Arc<RenderImage>> {
        let mut out = std::mem::take(&mut self.freed);
        // The frame is only in the atlas when it was drawn.
        if let Some(f) = self.frame.take().filter(|_| self.painted) {
            out.push(f);
        }
        self.painted = false;
        if let Some((_, t)) = self.thumb.take().filter(|_| self.thumb_painted) {
            out.push(t);
        }
        self.thumb_painted = false;
        out
    }

    /// While playing: the frame due now is shown, about each frame's time.
    pub(super) fn tick(&mut self, cx: &mut Context<Self>) {
        if self.ticking {
            return;
        }
        self.ticking = true;
        cx.spawn(async move |this, cx| {
            loop {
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
                            let fresh = this.next_frame();
                            let sec = this.at().max(0.0) as u64;
                            let moved = std::mem::replace(&mut this.sec, sec) != sec;
                            let over = if this.duration() > 0.0 {
                                this.at() >= this.duration()
                            } else {
                                this.ended
                            };
                            if over {
                                this.pause();
                            }
                            // Only a new picture, a new second or words to follow need a paint.
                            if fresh || moved || over || !this.subs_on.is_empty() {
                                cx.notify();
                            }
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
            }
        })
        .detach();
    }

    /// Shows the frame due; true when it is a new one.
    pub(super) fn next_frame(&mut self) -> bool {
        if self.since.is_none() {
            return false;
        }
        let due = ((self.at() - self.origin) * FPS as f64) as u64;
        let Some(rx) = self.run.as_ref().and_then(|r| r.frames.as_ref()) else {
            return false;
        };
        let mut last = None;
        while self.shown <= due {
            match rx.try_recv() {
                Ok(f) => {
                    self.shown += 1;
                    last = Some(f);
                }
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.ended = true;
                    break;
                }
            }
        }
        let Some((f, q)) = last else {
            return false;
        };
        self.put_frame(f, q);
        true
    }

    /// Shows `f`, a frame turned `q` quarters, turned as the player is now.
    pub(super) fn put_frame(&mut self, f: image::RgbaImage, q: u8) {
        let want = self.turns.load(Ordering::Relaxed);
        let f = returned(f, q, want);
        self.free_frame();
        self.frame = Some(Arc::new(RenderImage::new(vec![image::Frame::new(f)])));
        self.painted = false;
        self.frame_turn = want;
    }

    /// Turns the picture shown as the player is turned now, from its own pixels.
    pub(super) fn show_last(&mut self) {
        let want = self.turns.load(Ordering::Relaxed);
        if want == self.frame_turn {
            return;
        }
        let Some(old) = self.frame.as_ref() else {
            return;
        };
        let size = old.size(0);
        let Some(f) = image::RgbaImage::from_raw(
            size.width.0 as u32,
            size.height.0 as u32,
            old.as_bytes(0).map(<[u8]>::to_vec).unwrap_or_default(),
        ) else {
            return;
        };
        self.free_frame();
        self.frame = Some(Arc::new(RenderImage::new(vec![image::Frame::new(
            returned(f, self.frame_turn, want),
        )])));
        self.painted = false;
        self.frame_turn = want;
    }

    /// Turns the video `by` quarter turns (to the left when below 0), as it looks.
    pub(super) fn turn(&mut self, by: i8, cx: &mut Context<Self>) {
        let q = ferry_core::preview::photo::turn_by(self.turns.load(Ordering::Relaxed), by);
        self.set_turns(q, cx);
    }

    /// Mirrors the video (left for right) or puts it back.
    pub(super) fn mirror(&mut self, cx: &mut Context<Self>) {
        let q = ferry_core::preview::photo::mirror(self.turns.load(Ordering::Relaxed));
        self.set_turns(q, cx);
    }

    /// Flips the video upside down or puts it back.
    pub(super) fn flip(&mut self, cx: &mut Context<Self>) {
        let q = ferry_core::preview::photo::flip(self.turns.load(Ordering::Relaxed));
        self.set_turns(q, cx);
    }

    fn set_turns(&mut self, q: u8, cx: &mut Context<Self>) {
        self.turns.store(q, Ordering::Relaxed);
        self.show_last();
        cx.notify();
    }

    /// Sets how fast the clock (and the sound) runs, from where it is now.
    pub(super) fn set_rate(&mut self, r: f64) {
        if self.since.is_some() {
            self.from = self.at();
            self.since = Some(Instant::now());
        }
        self.rate = r;
        if let Some(s) = self.run.as_ref().and_then(|r| r.sound.as_ref()) {
            let _ = s.send(SoundCtl::Speed(r as f32));
        }
    }

    /// Plays at the speed in Settings > Media, from paused too, till `stop_fast`.
    pub(super) fn start_fast(&mut self, cx: &mut Context<Self>) {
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
    pub(super) fn stop_fast(&mut self, cx: &mut Context<Self>) {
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
    pub(super) fn wait(&mut self, key: bool, cx: &mut Context<Self>) {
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

    /// Remembers where it is, to go on from there next time.
    pub(super) fn note_place(&mut self) {
        self.noted = Instant::now();
        if self.run.is_some() {
            remember(&self.media.key(), self.at(), self.duration());
        }
    }

    pub(super) fn set_full(&mut self, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        if on == self.full {
            return;
        }
        self.full = on;
        self.moved = Instant::now();
        if on {
            self.full_os = !window.is_fullscreen();
            if self.full_os {
                window.toggle_fullscreen();
            }
        } else if std::mem::take(&mut self.full_os) && window.is_fullscreen() {
            window.toggle_fullscreen();
        }
        window.focus(&self.focus, cx);
        cx.notify();
    }

    /// Opens this file in a window of its own, at the moment it's at, playing or paused as it
    /// is, with the subtitles it has and those shown, sized to the video, and closes it here.
    pub(super) fn pop_out(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (m, at) = (self.media.clone(), self.at());
        let carry = Carry {
            tracks: self.tracks.clone(),
            shown: self.subs_on.iter().map(|(i, _)| *i).collect(),
            play: self.since.is_some(),
            turns: self.turns.load(Ordering::Relaxed),
        };
        let turns = self.turns.load(Ordering::Relaxed);
        let side = shape::controls_edge(turns, self.controls_turn(cx)).vertical();
        let (w, h) = shape::window_size(
            self.info.as_ref().and_then(|i| i.size).unwrap_or((0, 0)),
            turns,
            side,
        );
        let title = m.name.clone();
        let bounds = Bounds::centered(None, gpui::size(px(w), px(h)), cx);
        let opened = cx.open_window(
            gpui::WindowOptions {
                titlebar: Some(gpui::TitlebarOptions {
                    title: Some(title.into()),
                    ..Default::default()
                }),
                window_bounds: Some(gpui::WindowBounds::Windowed(bounds)),
                window_min_size: Some(gpui::size(px(240.), px(180.))),
                // Above the other windows.
                kind: gpui::WindowKind::PopUp,
                ..Default::default()
            },
            move |window, cx| {
                let v = cx.new(|cx| PlayerView::open(m, Some(at), true, Some(carry), None, cx));
                let focus = v.read(cx).focus.clone();
                window.focus(&focus, cx);
                v
            },
        );
        // GPUI opens the window in a task of its own; this one closes when it's open.
        cx.spawn_in(window, async move |this, cx| {
            let opened = opened.await;
            this.update_in(cx, |this, window, cx| match opened {
                Ok(_) => {
                    // Under X11 a new window needs the icon in the accent put on it too.
                    if cx.has_global::<crate::settings::Prefs>() {
                        crate::app_icon::show(cx.global::<crate::settings::Prefs>().accent);
                    }
                    this.close(window, cx)
                }
                Err(e) => {
                    this.error = Some(format!("Couldn't open a window for it: {e}"));
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// Whether it's playing now (the sound on, when there is some).
    pub fn playing(&self) -> bool {
        self.since.is_some()
    }

    pub(super) fn pause(&mut self) {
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

    /// Played to the end: by the clock, or when the length isn't known, when ffmpeg ran out.
    fn finished(&self) -> bool {
        if self.duration() > 0.0 {
            self.at() >= self.duration() - 0.2
        } else {
            self.ended
        }
    }

    pub fn toggle(&mut self, cx: &mut Context<Self>) {
        if self.since.is_some() {
            self.pause();
        } else if self.run.is_none() || self.finished() {
            let at = if self.finished() { 0.0 } else { self.from };
            self.start(at, cx);
        } else {
            // Going on from where it paused: the frames waiting are timed from now.
            self.from = self.origin + self.shown as f64 / FPS as f64;
            self.since = Some(Instant::now());
            if let Some(s) = self.run.as_ref().and_then(|r| r.sound.as_ref()) {
                let _ = s.send(SoundCtl::Play);
            } else {
                self.start_sound(self.from);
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
        self.begin(self.at() + by, playing, cx);
        let sign = if by < 0.0 { '−' } else { '+' };
        self.flash(format!("{sign}{} s", by.abs().round()), cx);
    }

    pub(super) fn set_volume(&mut self, v: f32, cx: &mut Context<Self>) {
        self.volume = v.clamp(0.0, 1.0);
        if self.volume > 0.0 {
            self.unmuted = None;
        }
        if let Some(s) = self.run.as_ref().and_then(|r| r.sound.as_ref()) {
            let _ = s.send(SoundCtl::Volume(self.volume));
        }
        cx.notify();
    }

    pub(super) fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.note_place();
        self.set_full(false, window, cx);
        self.run = None;
        self.since = None;
        self.free_frame();
        for old in std::mem::take(&mut self.freed) {
            cx.drop_image(old, Some(window));
        }
        if self.popped {
            window.remove_window();
        } else {
            cx.emit(PlayerEvent::Close);
        }
    }
}

/// Most frames kept to be freed: a backstop, as they're drained at each render.
const FREED_CAP: usize = 8;

/// Puts `old` in `freed` if it `painted` (so it may be in the atlas); else it's just dropped.
/// Over `FREED_CAP` the oldest are dropped, so a player not rendered can't grow it.
pub(super) fn retire<T>(freed: &mut Vec<T>, old: T, painted: bool) {
    if !painted {
        return;
    }
    freed.push(old);
    if freed.len() > FREED_CAP {
        freed.remove(0);
    }
}

#[cfg(test)]
mod retire_tests {
    use super::*;

    #[test]
    fn only_drawn_frames_wait_to_be_freed() {
        let mut freed = vec![];
        retire(&mut freed, 1, false);
        assert!(freed.is_empty());
        retire(&mut freed, 2, true);
        assert_eq!(freed, vec![2]);
    }

    #[test]
    fn the_wait_is_capped_dropping_the_oldest() {
        let mut freed = vec![];
        for i in 0..FREED_CAP + 3 {
            retire(&mut freed, i, true);
        }
        assert_eq!(freed.len(), FREED_CAP);
        assert_eq!(freed[0], 3);
    }
}
