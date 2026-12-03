//! The player's keys and mouse: holding to play faster, clicking the picture, and the seek bar.

use super::*;

impl PlayerView {
    /// Forward: from a key, played faster while the key is held, else on 10 s when let go;
    /// chosen some other way, on 10 s.
    pub(super) fn forward(&mut self, cx: &mut Context<Self>) {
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

    pub(super) fn key_up(&mut self, ev: &gpui::KeyUpEvent, cx: &mut Context<Self>) {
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
    pub(super) fn mouse_up(&mut self, inside: bool, cx: &mut Context<Self>) {
        if self.mouse_wait.take().is_none() && self.fast.is_some() {
            self.stop_fast(cx);
            self.swallow = inside;
        }
    }

    /// A click on the picture plays or pauses; a double-click goes back on its left side and
    /// forward on its right (its first click played or paused, so that's undone).
    pub(super) fn picture_click(&mut self, ev: &gpui::ClickEvent, cx: &mut Context<Self>) {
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

    pub(super) fn seek_click(&mut self, ev: &MouseDownEvent, cx: &mut Context<Self>) {
        let Some(b) = self.bar.get() else { return };
        let x: f32 = (ev.position.x - b.origin.x).into();
        let w: f32 = b.size.width.into();
        if w <= 0.0 {
            return;
        }
        if self.duration() <= 0.0 {
            // No length known: there is nowhere a click on the bar means.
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
}
