//! The player's plain arithmetic, apart from any drawing: where a point on the seek bar is in
//! time, which edge the controls sit on, how big a pop-out window is, when the controls hide and
//! how a word over the picture fades. Tested on its own.

use std::time::Duration;

/// How long the pointer is still in full screen before the controls hide.
pub const IDLE: Duration = Duration::from_millis(2500);
/// How long a word over the picture lasts, and how much of that it's fully there.
pub const BADGE: Duration = Duration::from_millis(1000);
const BADGE_FULL: Duration = Duration::from_millis(600);
/// The least time between two pictures asked of ffmpeg while the pointer moves on the bar.
pub const STILL_GAP: Duration = Duration::from_millis(80);
/// The size a seek bar's preview picture is fitted in.
pub const THUMB: (u32, u32) = (160, 120);
/// The biggest picture shown while the bar is dragged (it's drawn grown to fit).
pub const SCRUB: (u32, u32) = (640, 360);
/// A pop-out window's controls, added to its height (or its width, at the side).
const CONTROLS_PX: f32 = 64.0;

/// Which edge of the picture the controls sit along.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Edge {
    Bottom,
    Top,
    Left,
    Right,
}

impl Edge {
    /// Whether the controls run up and down (the seek bar too).
    pub fn vertical(self) -> bool {
        matches!(self, Edge::Left | Edge::Right)
    }

    /// Whether time runs the other way along the bar (to the left, or upward).
    pub fn reversed(self) -> bool {
        matches!(self, Edge::Top | Edge::Right)
    }
}

/// The edge the controls are on: the bottom, unless they turn with a video turned `turns`
/// quarters to the right, which takes its bottom edge to the left, then the top, then the right.
pub fn controls_edge(turns: u8, with_video: bool) -> Edge {
    if !with_video {
        return Edge::Bottom;
    }
    // Mirrored (bit 4), the picture's left and right sides change places.
    let mirrored = turns & 4 != 0;
    match (turns % 4, mirrored) {
        (1, false) | (3, true) => Edge::Left,
        (2, _) => Edge::Top,
        (3, false) | (1, true) => Edge::Right,
        _ => Edge::Bottom,
    }
}

/// How far along a bar of `len` the point `pos` is (0 to 1), counted from the end time starts at
/// (`reversed`: the far one).
pub fn fraction(pos: f32, len: f32, reversed: bool) -> f64 {
    if len <= 0.0 {
        return 0.0;
    }
    let f = (pos / len).clamp(0.0, 1.0) as f64;
    if reversed {
        1.0 - f
    } else {
        f
    }
}

/// The second a point `pos` along a bar of `len` stands for, in a video `duration` long.
pub fn time_at(pos: f32, len: f32, duration: f64, reversed: bool) -> f64 {
    fraction(pos, len, reversed) * duration.max(0.0)
}

/// Where along the bar the second `t` is, in pixels (the other way round of `time_at`).
pub fn pos_of(t: f64, len: f32, duration: f64, reversed: bool) -> f32 {
    if duration <= 0.0 {
        return 0.0;
    }
    let f = (t / duration).clamp(0.0, 1.0) as f32;
    len * if reversed { 1.0 - f } else { f }
}

/// Where a preview `tip` long starts along a bar `len` long when it's centred on `pos`, kept
/// inside the bar (a bar shorter than the preview starts it at 0).
pub fn tip_start(pos: f32, len: f32, tip: f32) -> f32 {
    (pos - tip / 2.0).clamp(0.0, (len - tip).max(0.0))
}

/// The second the preview is made for: the pointer's second to the nearest whole step, so
/// moving a pixel doesn't ask for a new picture each time.
pub fn thumb_second(t: f64, duration: f64) -> f64 {
    let step = (duration / 100.0).max(1.0);
    ((t / step).round() * step).clamp(0.0, duration.max(0.0))
}

/// A video's picture size as it's seen: width and height swap when it's on its side.
pub fn seen_size(w: u32, h: u32, turns: u8) -> (u32, u32) {
    if turns % 2 == 1 {
        (h, w)
    } else {
        (w, h)
    }
}

/// A pop-out window's size: the video (its size, 16:9 when not known) seen as turned, about 480
/// across, with room for the controls (below, or beside a video on its side when they turn with
/// it), kept between 240×180 and 1600×1200.
pub fn window_size(video: (u32, u32), turns: u8, side_controls: bool) -> (f32, f32) {
    let (w, h) = if video.0 > 0 && video.1 > 0 {
        video
    } else {
        (16, 9)
    };
    let (vw, vh) = seen_size(w, h, turns);
    let (vw, vh) = (vw as f32, vh as f32);
    let scale = (480.0 / vw).min(480.0 / vh);
    let (cw, ch) = if side_controls {
        (CONTROLS_PX, 0.0)
    } else {
        (0.0, CONTROLS_PX)
    };
    (
        ((vw * scale).round() + cw).clamp(240.0, 1600.0),
        ((vh * scale).round() + ch).clamp(180.0, 1200.0),
    )
}

/// Whether the controls show: always, but in full screen, where they hide after the pointer has
/// been still for `IDLE` while it plays, unless the pointer is on them, or something of theirs is
/// open (`busy`: a menu, a drag).
pub fn controls_shown(
    full: bool,
    idle: Duration,
    playing: bool,
    on_controls: bool,
    busy: bool,
) -> bool {
    !full || !playing || on_controls || busy || idle < IDLE
}

/// How solid a word over the picture is `age` after it appeared (1 to 0).
pub fn badge_alpha(age: Duration) -> f32 {
    if age <= BADGE_FULL {
        1.0
    } else if age >= BADGE {
        0.0
    } else {
        1.0 - (age - BADGE_FULL).as_secs_f32() / (BADGE - BADGE_FULL).as_secs_f32()
    }
}

/// How long to wait before starting the next picture, `since` the last one started.
pub fn still_wait(since: Duration) -> Duration {
    STILL_GAP.saturating_sub(since)
}

/// One job at a time, the newest waiting: what's asked while one runs replaces any asked before
/// it, so a pointer that races along a bar leaves one picture to make, not hundreds.
pub struct Latest<T> {
    busy: bool,
    next: Option<T>,
}

impl<T> Default for Latest<T> {
    fn default() -> Self {
        Latest {
            busy: false,
            next: None,
        }
    }
}

impl<T> Latest<T> {
    /// Asks for `job`: it's given back to run now when none is running, else it waits.
    pub fn ask(&mut self, job: T) -> Option<T> {
        if self.busy {
            self.next = Some(job);
            None
        } else {
            self.busy = true;
            Some(job)
        }
    }

    /// The running job is over: the one that waited, to run now, if any.
    pub fn done(&mut self) -> Option<T> {
        self.next.take().or_else(|| {
            self.busy = false;
            None
        })
    }

    /// Forgets any job that waits (the running one finishes).
    pub fn drop_waiting(&mut self) {
        self.next = None;
    }
}

/// Seconds as 1:05 or 1:02:05.
pub fn clock(s: f64) -> String {
    let s = s.max(0.0) as u64;
    let (h, m, s) = (s / 3600, s / 60 % 60, s % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

/// The least the seek bar keeps along the controls before others are left out.
pub const SEEK_MIN: f32 = 96.;
/// What the volume's bar takes beside its button, and what the two turn buttons take.
pub const VOLUME_BAR: f32 = 68.;
pub const TURN_BUTTONS: f32 = 68.;

/// Which of the controls that can go are kept in `room` (the controls' length; None before
/// they're drawn), when the others take `fixed`: (the volume's bar, the turn buttons). As room
/// runs out the volume's bar goes first, then the turn buttons, so the seek bar keeps
/// `SEEK_MIN`. Without `turns` (a sound), there are none to keep.
pub fn kept_controls(room: Option<f32>, fixed: f32, turns: bool) -> (bool, bool) {
    let Some(room) = room else {
        return (true, turns);
    };
    let free = room - fixed - SEEK_MIN;
    let turn_w = if turns { TURN_BUTTONS } else { 0. };
    if free >= VOLUME_BAR + turn_w {
        (true, turns)
    } else if free >= turn_w {
        (false, turns)
    } else {
        (false, false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_volume_bar_goes_first_then_the_turns() {
        let fixed = 200.;
        let all = fixed + SEEK_MIN + VOLUME_BAR + TURN_BUTTONS;
        assert_eq!(kept_controls(None, fixed, true), (true, true));
        assert_eq!(kept_controls(Some(all), fixed, true), (true, true));
        assert_eq!(kept_controls(Some(all - 1.), fixed, true), (false, true));
        assert_eq!(
            kept_controls(Some(all - VOLUME_BAR), fixed, true),
            (false, true)
        );
        assert_eq!(
            kept_controls(Some(all - VOLUME_BAR - 1.), fixed, true),
            (false, false)
        );
        // A sound has no turns: only the volume's bar can go.
        assert_eq!(
            kept_controls(Some(fixed + SEEK_MIN + VOLUME_BAR), fixed, false),
            (true, false)
        );
        assert_eq!(
            kept_controls(Some(fixed + SEEK_MIN), fixed, false),
            (false, false)
        );
    }

    #[test]
    fn times_are_read_as_clocks() {
        assert_eq!(clock(65.4), "1:05");
        assert_eq!(clock(3725.0), "1:02:05");
        assert_eq!(clock(-3.0), "0:00");
    }

    #[test]
    fn a_point_on_the_bar_is_a_time_and_back() {
        assert_eq!(time_at(50.0, 200.0, 100.0, false), 25.0);
        // Past either end it stays on the bar.
        assert_eq!(time_at(-30.0, 200.0, 100.0, false), 0.0);
        assert_eq!(time_at(900.0, 200.0, 100.0, false), 100.0);
        // A bar that runs the other way.
        assert_eq!(time_at(50.0, 200.0, 100.0, true), 75.0);
        assert_eq!(time_at(5.0, 0.0, 100.0, false), 0.0);
        for rev in [false, true] {
            let p = pos_of(40.0, 200.0, 100.0, rev);
            assert!((time_at(p, 200.0, 100.0, rev) - 40.0).abs() < 1e-3);
        }
        assert_eq!(pos_of(5.0, 200.0, 0.0, false), 0.0);
    }

    #[test]
    fn the_controls_follow_a_turned_video() {
        assert_eq!(controls_edge(1, false), Edge::Bottom);
        assert_eq!(controls_edge(0, true), Edge::Bottom);
        assert_eq!(controls_edge(1, true), Edge::Left);
        assert_eq!(controls_edge(2, true), Edge::Top);
        assert_eq!(controls_edge(3, true), Edge::Right);
        // Mirrored too (4): the picture's left side is on the right.
        assert_eq!(controls_edge(1 | 4, true), Edge::Right);
        assert_eq!(controls_edge(3 | 4, true), Edge::Left);
        assert_eq!(controls_edge(4, true), Edge::Bottom);
        assert!(Edge::Left.vertical() && !Edge::Top.vertical());
        // Turned right, time runs down the left side; turned left, up the right side.
        assert!(!Edge::Left.reversed() && Edge::Right.reversed());
    }

    #[test]
    fn the_preview_stays_over_the_bar() {
        assert_eq!(tip_start(100.0, 400.0, 80.0), 60.0);
        assert_eq!(tip_start(10.0, 400.0, 80.0), 0.0);
        assert_eq!(tip_start(395.0, 400.0, 80.0), 320.0);
        assert_eq!(tip_start(20.0, 50.0, 80.0), 0.0);
    }

    #[test]
    fn the_preview_second_moves_in_steps() {
        assert_eq!(thumb_second(37.4, 100.0), 37.0);
        assert_eq!(thumb_second(37.4, 1000.0), 40.0);
        assert_eq!(thumb_second(999.9, 1000.0), 1000.0);
        assert_eq!(thumb_second(5.0, 0.0), 0.0);
    }

    #[test]
    fn a_video_on_its_side_swaps_its_sides() {
        assert_eq!(seen_size(1920, 1080, 0), (1920, 1080));
        assert_eq!(seen_size(1920, 1080, 1), (1080, 1920));
        assert_eq!(seen_size(1920, 1080, 2), (1920, 1080));
        assert_eq!(seen_size(1920, 1080, 3), (1080, 1920));
    }

    #[test]
    fn the_window_fits_the_video_and_stays_within_limits() {
        // 16:9: 480 across, 270 high, and the controls under it.
        assert_eq!(window_size((1920, 1080), 0, false), (480.0, 334.0));
        // On its side, the shape swaps.
        assert_eq!(window_size((1920, 1080), 1, false), (270.0, 544.0));
        // Controls beside it instead.
        assert_eq!(window_size((1920, 1080), 1, true), (334.0, 480.0));
        // Not known: 16:9.
        assert_eq!(window_size((0, 0), 0, false), (480.0, 334.0));
        // A very wide one is kept to the least.
        let (w, h) = window_size((4000, 100), 0, false);
        assert_eq!((w, h), (480.0, 180.0));
        let (w, _) = window_size((100, 4000), 0, true);
        assert_eq!(w, 240.0);
    }

    #[test]
    fn the_controls_hide_only_in_full_screen_when_idle_and_playing() {
        let still = IDLE + Duration::from_millis(1);
        assert!(controls_shown(false, still, true, false, false));
        assert!(controls_shown(
            true,
            Duration::from_millis(100),
            true,
            false,
            false
        ));
        assert!(!controls_shown(true, still, true, false, false));
        // Paused, on them, or something open: they stay.
        assert!(controls_shown(true, still, false, false, false));
        assert!(controls_shown(true, still, true, true, false));
        assert!(controls_shown(true, still, true, false, true));
    }

    #[test]
    fn a_word_fades_out_in_about_a_second() {
        assert_eq!(badge_alpha(Duration::ZERO), 1.0);
        assert_eq!(badge_alpha(Duration::from_millis(600)), 1.0);
        let mid = badge_alpha(Duration::from_millis(800));
        assert!(mid > 0.4 && mid < 0.6);
        assert_eq!(badge_alpha(BADGE), 0.0);
        assert_eq!(badge_alpha(Duration::from_secs(5)), 0.0);
    }

    #[test]
    fn pictures_are_spaced() {
        assert_eq!(still_wait(Duration::ZERO), STILL_GAP);
        assert_eq!(
            still_wait(Duration::from_millis(30)),
            Duration::from_millis(50)
        );
        assert_eq!(still_wait(Duration::from_secs(1)), Duration::ZERO);
    }

    #[test]
    fn only_the_newest_ask_waits() {
        let mut l = Latest::default();
        assert_eq!(l.ask(1), Some(1));
        assert_eq!(l.ask(2), None);
        assert_eq!(l.ask(3), None);
        // The one that ran is over: the newest of those that waited runs.
        assert_eq!(l.done(), Some(3));
        assert_eq!(l.ask(4), None);
        l.drop_waiting();
        assert_eq!(l.done(), None);
        // Idle again.
        assert_eq!(l.ask(5), Some(5));
    }
}
