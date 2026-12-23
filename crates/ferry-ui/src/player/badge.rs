//! Words over the picture for a moment ("+10 s", "Subtitles off"), and the pointer's rest in
//! full screen, after which the controls hide.

use super::shape;
use super::*;

impl PlayerView {
    /// Shows `what` over the picture; it fades in about a second.
    pub(super) fn flash(&mut self, what: String, cx: &mut Context<Self>) {
        self.badges += 1;
        let n = self.badges;
        self.badge = Some((what, Instant::now(), n));
        cx.notify();
        cx.spawn(async move |this, cx| {
            // A paint each tick while it fades.
            let mut left = shape::BADGE;
            let tick = Duration::from_millis(50);
            while !left.is_zero() {
                cx.background_executor().timer(tick).await;
                left = left.saturating_sub(tick);
                let more = this
                    .update(cx, |this, cx| {
                        if this.badge.as_ref().map(|b| b.2) != Some(n) {
                            return false;
                        }
                        cx.notify();
                        true
                    })
                    .unwrap_or(false);
                if !more {
                    return;
                }
            }
            let _ = this.update(cx, |this, cx| {
                if this.badge.as_ref().map(|b| b.2) == Some(n) {
                    this.badge = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// The pointer moved: the controls show, and hide again after `shape::IDLE` of rest (in full
    /// screen). One timer waits at a time; it looks again when it fires if the pointer moved.
    pub(super) fn wake(&mut self, cx: &mut Context<Self>) {
        let was_hidden = self.controls_hidden();
        self.moved = Instant::now();
        if !self.full {
            return;
        }
        if was_hidden {
            cx.notify();
        }
        if std::mem::replace(&mut self.idling, true) {
            return;
        }
        cx.spawn(async move |this, cx| {
            loop {
                let left = this
                    .update(cx, |this, _| {
                        shape::IDLE.saturating_sub(this.moved.elapsed())
                    })
                    .unwrap_or_default();
                cx.background_executor()
                    .timer(left + Duration::from_millis(20))
                    .await;
                let done = this
                    .update(cx, |this, cx| {
                        let rested = this.moved.elapsed() >= shape::IDLE;
                        if rested {
                            this.idling = false;
                            cx.notify();
                        }
                        rested
                    })
                    .unwrap_or(true);
                if done {
                    break;
                }
            }
        })
        .detach();
    }

    /// Whether the controls are hidden now (full screen, still pointer, playing).
    pub(super) fn controls_hidden(&self) -> bool {
        !shape::controls_shown(
            self.full,
            self.moved.elapsed(),
            self.since.is_some(),
            self.on_controls.get(),
            self.subs_menu.is_some() || self.ctx_menu.is_some() || self.drag.is_some(),
        )
    }
}
