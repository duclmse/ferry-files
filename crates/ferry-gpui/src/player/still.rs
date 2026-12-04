//! Single pictures of the video: the small one over the seek bar where the pointer is, and the
//! bigger ones shown while the bar is dragged. Each is one ffmpeg run (`decode::still`); one runs
//! at a time, spaced, and the newest ask is the one that's made (`shape::Latest`), so a pointer
//! racing along the bar doesn't start a process for each pixel. The bar is dragged here too: the
//! video is moved when the pointer is let go, and the picture follows the pointer meanwhile.

use super::playback::retire;
use super::shape::{self, Edge};
use super::*;

/// What a picture is for.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Kind {
    /// The small one over the bar.
    Thumb,
    /// The one shown while dragging.
    Scrub,
}

impl PlayerView {
    /// Where on the seek bar (its length, in px) a point is, and how long the bar is.
    fn along(&self, p: gpui::Point<Pixels>, edge: Edge) -> Option<(f32, f32)> {
        let b = self.bar.get()?;
        let (pos, len) = if edge.vertical() {
            (p.y - b.origin.y, b.size.height)
        } else {
            (p.x - b.origin.x, b.size.width)
        };
        let len: f32 = len.into();
        (len > 0.0).then(|| (f32::from(pos), len))
    }

    /// The edge the controls are on now.
    pub(super) fn edge(&self, cx: &App) -> Edge {
        shape::controls_edge(self.turns.load(Ordering::Relaxed), self.controls_turn(cx))
    }

    /// Whether the controls turn with the video (Settings > Video).
    pub(super) fn controls_turn(&self, cx: &App) -> bool {
        crate::settings::prefs_ref(cx).turn_controls
    }

    /// The pointer moved over the seek bar: shows the time there, and asks for its picture.
    pub(super) fn bar_hover(&mut self, p: gpui::Point<Pixels>, cx: &mut Context<Self>) {
        let edge = self.edge(cx);
        let Some((pos, len)) = self.along(p, edge) else {
            return;
        };
        let dur = self.duration();
        if dur <= 0.0 || self.drag.is_some() {
            return;
        }
        let t = shape::time_at(pos, len, dur, edge.reversed());
        self.hover = Some((pos.clamp(0.0, len), t));
        let at = shape::thumb_second(t, dur);
        let has_picture = self.info.as_ref().is_some_and(|i| i.size.is_some());
        if has_picture && self.thumb.as_ref().map(|(s, _)| *s) != Some(at) {
            self.ask_still(Kind::Thumb, at, cx);
        }
        cx.notify();
    }

    /// The pointer left the seek bar.
    pub(super) fn bar_leave(&mut self, cx: &mut Context<Self>) {
        if self.hover.take().is_some() {
            self.stills.drop_waiting();
            self.set_thumb(None);
            cx.notify();
        }
    }

    /// Replaces the preview picture (its old one is freed at the next render if it was drawn).
    fn set_thumb(&mut self, new: Option<(f64, Arc<RenderImage>)>) {
        if let Some((_, old)) = std::mem::replace(&mut self.thumb, new) {
            retire(&mut self.freed, old, self.thumb_painted);
        }
        self.thumb_painted = false;
    }

    /// Asks for a picture at `at`: it's made now, or when the one being made is done.
    fn ask_still(&mut self, kind: Kind, at: f64, cx: &mut Context<Self>) {
        if let Some(job) = self.stills.ask((kind, at)) {
            self.run_still(job, cx);
        }
    }

    fn run_still(&mut self, (kind, at): (Kind, f64), cx: &mut Context<Self>) {
        let (Some(input), Some(info)) = (self.input.clone(), self.info.as_ref()) else {
            self.stills.done();
            return;
        };
        let Some((vw, vh)) = info.size else {
            self.stills.done();
            return;
        };
        let (w, h) = match kind {
            Kind::Thumb => decode::fit(vw, vh, shape::THUMB.0, shape::THUMB.1),
            Kind::Scrub => decode::fit(vw, vh, shape::SCRUB.0, shape::SCRUB.1),
        };
        let wait = shape::still_wait(self.still_at.elapsed());
        self.still_at = Instant::now() + wait;
        cx.spawn(async move |this, cx| {
            if !wait.is_zero() {
                cx.background_executor().timer(wait).await;
            }
            let got = cx
                .background_executor()
                .spawn(async move { decode::still(&input, at, w, h) })
                .await;
            let _ = this.update(cx, |this, cx| {
                // The picture is only wanted while what it was for is still going on.
                let wanted = match kind {
                    Kind::Thumb => this.hover.is_some() && this.drag.is_none(),
                    Kind::Scrub => this.drag.is_some(),
                };
                if let (Ok(bytes), true) = (got, wanted) {
                    if let Some(f) = image::RgbaImage::from_raw(w, h, bytes) {
                        let q = this.turns.load(Ordering::Relaxed) % 4;
                        let f = turned(&f, q);
                        match kind {
                            Kind::Thumb => this.set_thumb(Some((
                                at,
                                Arc::new(RenderImage::new(vec![image::Frame::new(f)])),
                            ))),
                            Kind::Scrub => this.put_frame(f, q),
                        }
                        cx.notify();
                    }
                }
                if let Some(next) = this.stills.done() {
                    this.run_still(next, cx);
                }
            });
        })
        .detach();
    }

    /// The seek bar was pressed: the video waits, and follows the pointer till it's let go.
    pub(super) fn seek_down(&mut self, p: gpui::Point<Pixels>, cx: &mut Context<Self>) {
        let edge = self.edge(cx);
        let dur = self.duration();
        let (Some((pos, len)), true) = (self.along(p, edge), dur > 0.0 && self.run.is_some())
        else {
            // No length known: there is nowhere a click on the bar means.
            return;
        };
        let at = shape::time_at(pos, len, dur, edge.reversed());
        self.resumed = None;
        self.drag = Some(Drag {
            at,
            was_playing: self.since.is_some(),
        });
        self.hover = None;
        self.set_thumb(None);
        self.stills.drop_waiting();
        self.pause();
        self.ask_still(Kind::Scrub, at, cx);
        cx.notify();
    }

    /// The pointer moved while the bar is held (it may be well off the bar).
    pub(super) fn drag_to(&mut self, p: gpui::Point<Pixels>, cx: &mut Context<Self>) {
        let Some(d) = self.drag else { return };
        let edge = self.edge(cx);
        let Some((pos, len)) = self.along(p, edge) else {
            return;
        };
        let at = shape::time_at(pos, len, self.duration(), edge.reversed());
        if (at - d.at).abs() < 0.01 {
            return;
        }
        self.drag = Some(Drag { at, ..d });
        self.ask_still(Kind::Scrub, at, cx);
        cx.notify();
    }

    /// The bar was let go: the video goes to where it was dragged, playing or paused as it was.
    pub(super) fn drag_end(&mut self, cx: &mut Context<Self>) {
        let Some(d) = self.drag.take() else { return };
        self.stills.drop_waiting();
        self.begin(d.at, d.was_playing, cx);
    }
}
