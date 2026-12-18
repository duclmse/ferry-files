//! The player's keys and mouse: holding to play faster and clicking the picture.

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
            Some(k) if crate::settings::prefs(cx).hold_play => {
                self.held_key = Some(k);
                self.wait(true, cx);
            }
            _ => self.skip(FORWARD_S, cx),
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

    /// The mouse moved with the picture pressed: moved off where it went down, it's a drag (a
    /// file dragged off, say), so it doesn't play faster, and its mouse-up may come elsewhere.
    pub(super) fn pressed_move(&mut self, ev: &gpui::MouseMoveEvent, cx: &mut Context<Self>) {
        let Some(from) = self.pressed_at else {
            return;
        };
        let moved: f32 = ((ev.position.x - from.x).abs() + (ev.position.y - from.y).abs()).into();
        // Already playing faster it was held, and a hand held still wobbles a little.
        let far = if self.fast.is_some() { 16.0 } else { 4.0 };
        if !ev.dragging() || moved > far {
            self.pressed_at = None;
            self.mouse_wait = None;
            self.stop_fast(cx);
        }
    }

    /// The mouse let go on the picture (`inside`) or elsewhere: a hold ends.
    pub(super) fn mouse_up(&mut self, inside: bool, cx: &mut Context<Self>) {
        self.pressed_at = None;
        if self.mouse_wait.take().is_none() && self.fast.is_some() {
            self.stop_fast(cx);
            self.swallow = inside;
        }
    }

    /// A click on the picture plays or pauses; a double-click goes back on its left side and
    /// forward on its right (its first click played or paused, so that's undone). In the
    /// preview, a click only gives the player the keyboard (the list beside it is often clicked
    /// back and forth), and a double-click plays or pauses.
    pub(super) fn picture_click(
        &mut self,
        ev: &gpui::ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if std::mem::take(&mut self.swallow) {
            return;
        }
        if self.inline {
            window.focus(&self.focus, cx);
            if ev.click_count() == 2 {
                self.toggle(cx);
            }
            return;
        }
        if self.run.is_none() {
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
}
