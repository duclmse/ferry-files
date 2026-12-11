//! The player's controls: play, the time, the seek bar (hovered for a preview, dragged to move),
//! volume, subtitles, turning, pop-out and full screen. They run along the picture's bottom, or
//! (Settings > Video) along the edge a turned video's bottom has gone to.

use super::shape::{self, clock, Edge};
use super::*;
use crate::theme::Theme;
use gpui::MouseMoveEvent;

impl PlayerView {
    /// The controls along `edge`.
    pub(super) fn controls(
        &mut self,
        edge: Edge,
        t: Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let vertical = edge.vertical();
        let playing = self.since.is_some();
        let dur = self.duration();
        let shown_at = self.drag.map_or(self.at(), |d| d.at).min(dur);
        let video = self.info.as_ref().is_some_and(|i| i.size.is_some());
        let on_controls = self.on_controls.clone();
        // What fits along the picture's edge: as it narrows, the volume's bar goes, then the
        // turn buttons (they're in the right-click menu too).
        let time_w = if vertical {
            32.
        } else {
            f32::from(time_width(&clock(dur), window))
        };
        let button = crate::theme::size::CTL_SM;
        let buttons = [
            true,                    // play
            true,                    // volume
            !self.tracks.is_empty(), // subtitles
            self.inline,             // pop out
            true,                    // full screen
        ]
        .iter()
        .filter(|b| **b)
        .count();
        // Those, the time, the seek bar and the folder's steps, each 8 apart.
        let items_n = buttons + 2 + usize::from(self.inline);
        let fixed = buttons as f32 * button
            + time_w
            + if self.inline { button } else { 0. }
            + (items_n - 1) as f32 * 8.
            + if vertical { 16. } else { 24. };
        let room = self.area.get().map(|b| {
            f32::from(if vertical {
                b.size.height
            } else {
                b.size.width
            })
        });
        let (volume_bar, turns) = shape::kept_controls(room, fixed, video);
        let mut items: Vec<gpui::AnyElement> = vec![];
        // In the preview: the folder's media before and after, left of Play.
        if self.inline {
            items.push(
                crate::widgets::prev_next(
                    "player-steps",
                    (Icon::Back, Icon::Forward),
                    (
                        "Previous video or sound in the folder",
                        "Next video or sound in the folder",
                    ),
                    (true, true),
                    t,
                    cx.listener(|_, _, _, cx| cx.emit(PlayerEvent::Step(-1))),
                    cx.listener(|_, _, _, cx| cx.emit(PlayerEvent::Step(1))),
                )
                .into_any_element(),
            );
        }
        items.push(
            icon_button(
                "player-play",
                if playing { Icon::Pause } else { Icon::Play },
                if playing { "Pause" } else { "Play" },
                true,
                t,
                cx.listener(|this, _, _, cx| this.toggle(cx)),
            )
            .into_any_element(),
        );
        items.push(if vertical {
            div()
                .flex()
                .flex_col()
                .items_center()
                .text_xs()
                .text_color(t.muted)
                .child(clock(shown_at))
                .child(clock(dur))
                .into_any_element()
        } else {
            div()
                .flex_none()
                .w(time_width(&clock(dur), window))
                .whitespace_nowrap()
                .text_sm()
                .text_color(t.muted)
                .child(format!("{} / {}", clock(shown_at), clock(dur)))
                .into_any_element()
        });
        items.push(self.seek_bar(edge, shown_at, t, cx).into_any_element());
        items.push(
            self.volume_control(vertical, volume_bar, t, cx)
                .into_any_element(),
        );
        if !self.tracks.is_empty() {
            items.push(
                crate::widgets::icon_toggle(
                    "player-subs",
                    Icon::Subtitles,
                    "Subtitles (C)",
                    !self.subs_on.is_empty(),
                    t,
                    cx.listener(|this, _, window, cx| {
                        this.subs_menu = match this.subs_menu {
                            Some(_) => None,
                            None => Some(window.mouse_position()),
                        };
                        cx.notify();
                    }),
                )
                .into_any_element(),
            );
        }
        if turns {
            items.push(
                icon_button(
                    "player-turn-left",
                    Icon::TurnLeft,
                    "Turn left",
                    true,
                    t,
                    cx.listener(|this, _, _, cx| this.turn(-1, cx)),
                )
                .into_any_element(),
            );
            items.push(
                icon_button(
                    "player-turn-right",
                    Icon::TurnRight,
                    "Turn right",
                    true,
                    t,
                    cx.listener(|this, _, _, cx| this.turn(1, cx)),
                )
                .into_any_element(),
            );
        }
        // In the preview there's no header to hold it.
        if self.inline {
            items.push(
                icon_button(
                    "player-pop",
                    Icon::PopOut,
                    "Play in a window of its own",
                    self.run.is_some(),
                    t,
                    cx.listener(|this, _, window, cx| this.pop_out(window, cx)),
                )
                .into_any_element(),
            );
        }
        items.push(
            icon_button(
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
            )
            .into_any_element(),
        );
        div()
            .id("player-controls")
            .flex()
            // Full screen, the seek bar's time and picture stand out of them (`seek_bar`).
            .when(!self.full, |d| d.overflow_hidden())
            .items_center()
            .gap_2()
            .when(vertical, |d| d.flex_col().w(px(48.)).h_full().py_2())
            .when(!vertical, |d| d.flex_row().h(px(40.)).px_3())
            .on_hover(move |on, _, _| on_controls.set(*on))
            .children(items)
    }

    /// The menu a right-click on the picture opens: what the controls do, those they leave out
    /// when the player is small included.
    pub(super) fn ctx_menu_view(
        &self,
        priority: usize,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement> {
        use crate::widgets::{menu_box, menu_item, separator};
        let at = self.ctx_menu?;
        let t = theme(cx);
        let playing = self.since.is_some();
        let video = self.info.as_ref().is_some_and(|i| i.size.is_some());
        let close = |this: &mut PlayerView| this.ctx_menu = None;
        let mut m = menu_box(t)
            .child(menu_item(
                "player-ctx-play",
                if playing { Icon::Pause } else { Icon::Play },
                if playing { "Pause" } else { "Play" },
                "Space",
                true,
                t,
                cx.listener(move |this, _, _, cx| {
                    close(this);
                    this.toggle(cx);
                }),
            ))
            .child(menu_item(
                "player-ctx-back",
                Icon::Back,
                format!("Back {BACK_S:.0} seconds"),
                "J",
                true,
                t,
                cx.listener(move |this, _, _, cx| {
                    close(this);
                    this.skip(-BACK_S, cx);
                }),
            ))
            .child(menu_item(
                "player-ctx-forward",
                Icon::Forward,
                format!("Forward {FORWARD_S:.0} seconds"),
                "L",
                true,
                t,
                cx.listener(move |this, _, _, cx| {
                    close(this);
                    this.skip(FORWARD_S, cx);
                }),
            ));
        if self.inline {
            m = m
                .child(separator(t))
                .child(menu_item(
                    "player-ctx-prev",
                    Icon::Prev,
                    "Previous video or sound in the folder",
                    "",
                    true,
                    t,
                    cx.listener(move |this, _, _, cx| {
                        close(this);
                        cx.emit(PlayerEvent::Step(-1));
                    }),
                ))
                .child(menu_item(
                    "player-ctx-next",
                    Icon::Next,
                    "Next video or sound in the folder",
                    "",
                    true,
                    t,
                    cx.listener(move |this, _, _, cx| {
                        close(this);
                        cx.emit(PlayerEvent::Step(1));
                    }),
                ));
        }
        m = m.child(separator(t)).child(menu_item(
            "player-ctx-mute",
            if self.volume > 0.0 {
                Icon::Muted
            } else {
                Icon::Louder
            },
            if self.volume > 0.0 {
                "Sound off"
            } else {
                "Sound on"
            },
            "M",
            true,
            t,
            cx.listener(move |this, _, _, cx| {
                close(this);
                this.toggle_mute(cx);
            }),
        ));
        if !self.tracks.is_empty() {
            m = m.child(menu_item(
                "player-ctx-subs",
                Icon::Subtitles,
                "Subtitles…",
                "C",
                true,
                t,
                cx.listener(move |this, _, _, cx| {
                    this.subs_menu = this.ctx_menu.take();
                    cx.notify();
                }),
            ));
        }
        if video {
            m = m
                .child(separator(t))
                .child(menu_item(
                    "player-ctx-turn-left",
                    Icon::TurnLeft,
                    "Turn left",
                    "",
                    true,
                    t,
                    cx.listener(move |this, _, _, cx| {
                        close(this);
                        this.turn(-1, cx);
                    }),
                ))
                .child(menu_item(
                    "player-ctx-turn-right",
                    Icon::TurnRight,
                    "Turn right",
                    "",
                    true,
                    t,
                    cx.listener(move |this, _, _, cx| {
                        close(this);
                        this.turn(1, cx);
                    }),
                ))
                .child(menu_item(
                    "player-ctx-mirror",
                    Icon::Mirror,
                    "Mirror",
                    "",
                    true,
                    t,
                    cx.listener(move |this, _, _, cx| {
                        close(this);
                        this.mirror(cx);
                    }),
                ))
                .child(menu_item(
                    "player-ctx-flip",
                    Icon::FlipV,
                    "Flip upside down",
                    "",
                    true,
                    t,
                    cx.listener(move |this, _, _, cx| {
                        close(this);
                        this.flip(cx);
                    }),
                ));
        }
        m = m.child(separator(t));
        if self.inline {
            m = m.child(menu_item(
                "player-ctx-pop",
                Icon::PopOut,
                "Play in a window of its own",
                "",
                self.run.is_some(),
                t,
                cx.listener(move |this, _, window, cx| {
                    close(this);
                    this.pop_out(window, cx);
                }),
            ));
        }
        m = m.child(menu_item(
            "player-ctx-full",
            Icon::FullScreen,
            if self.full {
                "Leave full screen"
            } else {
                "Full screen"
            },
            "F",
            true,
            t,
            cx.listener(move |this, _, window, cx| {
                close(this);
                let on = !this.full;
                this.set_full(on, window, cx);
            }),
        ));
        Some(
            gpui::deferred(
                gpui::anchored().position(at).snap_to_window().child(
                    m.id("player-ctx-menu")
                        .occlude()
                        .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                            this.ctx_menu = None;
                            cx.notify();
                        })),
                ),
            )
            .with_priority(priority),
        )
    }

    /// The volume: its button (sound off, or back on) shows how loud it is, with a bar of it
    /// beside, clicked or dragged to set it; the wheel over either makes it louder or quieter,
    /// 5% a notch.
    fn volume_control(
        &mut self,
        vertical: bool,
        with_bar: bool,
        t: Theme,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let v = self.volume;
        let i = volume_icon(v);
        let tip = format!(
            "Volume {}% (M: sound off or on; the wheel or the bar: louder or quieter)",
            (v * 100.0).round()
        );
        let (long, thin, reach) = (px(64.), px(4.), px(16.));
        let vol_bar = self.vol_bar.clone();
        let line = div()
            .flex_none()
            .rounded(px(2.))
            .bg(t.hover_strong)
            .when(vertical, |d| {
                d.w(thin).h(long).flex().flex_col().justify_end()
            })
            .when(!vertical, |d| d.h(thin).w(long))
            .child(
                canvas(move |b, _, _| vol_bar.set(Some(b)), |_, _, _, _| {})
                    .absolute()
                    .size_full(),
            )
            .relative()
            .child(
                div()
                    .rounded(px(2.))
                    .bg(t.accent)
                    .when(vertical, |d| d.w_full().h(gpui::relative(v)))
                    .when(!vertical, |d| d.h_full().w(gpui::relative(v))),
            );
        // The thin line with room round it, so it's easy to hit.
        let bar = div()
            .id("player-volume-bar")
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .when(vertical, |d| d.w(reach))
            .when(!vertical, |d| d.h(reach))
            .child(line)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.volume_at(ev.position, vertical, cx)
                }),
            )
            .on_mouse_move(cx.listener(move |this, ev: &MouseMoveEvent, _, cx| {
                if ev.pressed_button == Some(MouseButton::Left) {
                    this.volume_at(ev.position, vertical, cx)
                }
            }));
        div()
            .id("player-volume")
            .flex()
            .items_center()
            .gap_1()
            .when(vertical, |d| d.flex_col())
            .child(icon_button(
                "player-mute",
                i,
                tip,
                true,
                t,
                cx.listener(|this, _, _, cx| this.toggle_mute(cx)),
            ))
            .when(with_bar, |d| d.child(bar))
            .on_scroll_wheel(cx.listener(|this, ev: &gpui::ScrollWheelEvent, _, cx| {
                cx.stop_propagation();
                let steps = match ev.delta {
                    // A mouse's notch is one event, however many lines the system scrolls.
                    gpui::ScrollDelta::Lines(l) => wheel_steps(l.y),
                    gpui::ScrollDelta::Pixels(p) => {
                        this.vol_wheel += f32::from(p.y);
                        let n = (this.vol_wheel / TOUCH_STEP).trunc();
                        this.vol_wheel -= n * TOUCH_STEP;
                        n
                    }
                };
                if steps != 0.0 {
                    let v = stepped(this.volume, steps);
                    this.set_volume(v, cx);
                }
            }))
    }

    /// The volume bar pressed or dragged at `p`: the volume there.
    fn volume_at(&mut self, p: gpui::Point<Pixels>, vertical: bool, cx: &mut Context<Self>) {
        let Some(b) = self.vol_bar.get() else { return };
        let v = if vertical {
            f32::from(b.bottom() - p.y) / f32::from(b.size.height).max(1.0)
        } else {
            f32::from(p.x - b.left()) / f32::from(b.size.width).max(1.0)
        };
        // To whole percents, so the tip says what it is.
        self.set_volume((v.clamp(0.0, 1.0) * 100.0).round() / 100.0, cx);
    }

    /// The seek bar: the time played as a fill, a time (and picture) over the pointer, and
    /// pressed and dragged to move.
    fn seek_bar(
        &mut self,
        edge: Edge,
        at: f64,
        t: Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let (vertical, reversed) = (edge.vertical(), edge.reversed());
        let dur = self.duration();
        let frac = if dur > 0.0 { (at / dur) as f32 } else { 0.0 }.clamp(0.0, 1.0);
        let bar = self.bar.clone();
        let len = self.bar.get().map_or(0.0, |b| {
            f32::from(if vertical {
                b.size.height
            } else {
                b.size.width
            })
        });
        // The pointer's place on the bar: while it's dragged, where it's dragged to.
        let tip = match (self.drag, self.hover) {
            (Some(d), _) => Some((shape::pos_of(d.at, len, dur, reversed), d.at)),
            (None, Some(h)) => Some(h),
            _ => None,
        };
        let me = cx.weak_entity();
        let fill = div()
            .absolute()
            .rounded(crate::theme::size::r6())
            .bg(t.accent);
        let fill = match (vertical, reversed) {
            (false, false) => fill.left_0().top_0().h_full().w(gpui::relative(frac)),
            (false, true) => fill.right_0().top_0().h_full().w(gpui::relative(frac)),
            (true, false) => fill.top_0().left_0().w_full().h(gpui::relative(frac)),
            (true, true) => fill.bottom_0().left_0().w_full().h(gpui::relative(frac)),
        };
        let thumb = if self.drag.is_none() {
            self.thumb.as_ref().map(|(_, i)| i.clone())
        } else {
            None
        };
        self.thumb_painted |= thumb.is_some();
        let tip = tip.map(|(pos, tt)| self.seek_tip(edge, pos, len, tt, thumb, t));
        div()
            .id("player-seek")
            .relative()
            .flex()
            .items_center()
            .justify_center()
            .flex_1()
            .when(vertical, |d| d.w(px(18.)))
            .when(!vertical, |d| d.h(px(18.)))
            .child(
                canvas(move |b, _, _| bar.set(Some(b)), |_, _, _, _| {})
                    .absolute()
                    .size_full(),
            )
            .child(
                div()
                    .relative()
                    .rounded(crate::theme::size::r6())
                    .bg(t.line)
                    .when(vertical, |d| d.w(px(8.)).h_full())
                    .when(!vertical, |d| d.h(px(8.)).w_full())
                    .child(fill),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, ev: &MouseDownEvent, _, cx| this.seek_down(ev.position, cx)),
            )
            .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, _, cx| {
                if this.drag.is_none() {
                    this.bar_hover(ev.position, cx)
                }
            }))
            .on_hover(move |on, _, cx| {
                if !*on {
                    let _ = me.update(cx, |this, cx| this.bar_leave(cx));
                }
            })
            // Painted last, past the controls' clipping and over the picture beside them. Full
            // screen, the whole player is drawn deferred already and GPUI panics on a
            // `deferred` inside another: there the controls lie over the picture, unclipped.
            .children(tip.map(|tip| match self.full {
                true => tip.into_any_element(),
                false => gpui::deferred(tip).with_priority(2).into_any_element(),
            }))
    }

    /// The time (and the picture) over the bar at `pos`, on the picture's side of it.
    fn seek_tip(
        &self,
        edge: Edge,
        pos: f32,
        len: f32,
        at: f64,
        thumb: Option<Arc<RenderImage>>,
        t: Theme,
    ) -> gpui::Div {
        let (iw, ih) = thumb.as_ref().map_or((0.0, 0.0), |i| {
            let s = i.size(0);
            (s.width.0 as f32, s.height.0 as f32)
        });
        let (tw, th) = (
            (iw + 8.0).max(52.0),
            ih + if ih > 0.0 { 8.0 } else { 0.0 } + 22.0,
        );
        let along = if edge.vertical() { th } else { tw };
        let start = shape::tip_start(pos, len, along);
        let tip = div()
            .absolute()
            .w(px(tw))
            .flex()
            .flex_col()
            .items_center()
            .gap_1()
            .p_1()
            .rounded(crate::theme::size::r6())
            .border_1()
            .border_color(t.line_strong)
            .bg(t.overlay)
            .text_xs()
            .text_color(t.text)
            .children(thumb.map(|i| {
                img(i)
                    .w(px(iw))
                    .h(px(ih))
                    .rounded(crate::theme::size::r2())
                    .object_fit(ObjectFit::Fill)
            }))
            .child(clock(at));
        // On the picture's side of the bar, past its thickness.
        match edge {
            Edge::Bottom => tip.bottom(px(22.)).left(px(start)),
            Edge::Top => tip.top(px(22.)).left(px(start)),
            Edge::Left => tip.left(px(22.)).top(px(start)),
            Edge::Right => tip.right(px(22.)).top(px(start)),
        }
    }
}

/// The volume button's picture for volume `v` (0 to 1).
fn volume_icon(v: f32) -> Icon {
    if v <= 0.0 {
        Icon::Muted
    } else if v < 0.5 {
        Icon::Quieter
    } else {
        Icon::Louder
    }
}

/// The volume's step for a notch of the wheel.
const VOLUME_STEP: f32 = 0.05;
/// A touchpad's scrolling, in pixels, that makes a step.
const TOUCH_STEP: f32 = 24.0;

/// The steps a mouse wheel's event of `lines` makes (up is louder): one a notch, whatever
/// number of lines the system scrolls by.
fn wheel_steps(lines: f32) -> f32 {
    if lines > 0.0 {
        1.0
    } else if lines < 0.0 {
        -1.0
    } else {
        0.0
    }
}

/// The volume `v` moved `steps` steps, on a 5% mark.
fn stepped(v: f32, steps: f32) -> f32 {
    let marks = (v / VOLUME_STEP).round() + steps;
    (marks * VOLUME_STEP).clamp(0.0, 1.0)
}

/// How wide "time / length" is at its widest for a length shown as `dur`, as drawn (the window's
/// font at text_sm): the box holds just that, so the seek bar starts close beside it and doesn't
/// move as the time counts up.
fn time_width(dur: &str, window: &Window) -> Pixels {
    let longest: String = dur
        .chars()
        .map(|c| if c.is_ascii_digit() { '0' } else { c })
        .collect();
    let text = format!("{longest} / {longest}");
    let run = gpui::TextRun {
        len: text.len(),
        font: window.text_style().font(),
        color: gpui::black(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let size = window.rem_size() * 0.875;
    let w = window
        .text_system()
        .shape_line(text.into(), size, &[run], None)
        .width;
    // Digits other than 0 may be a little wider in a font whose digits differ.
    w + px(4.)
}

#[cfg(test)]
mod volume_tests {
    use super::*;

    #[test]
    fn the_volume_shows_and_follows_the_wheel() {
        assert!(matches!(volume_icon(0.0), Icon::Muted));
        assert!(matches!(volume_icon(0.3), Icon::Quieter));
        assert!(matches!(volume_icon(0.8), Icon::Louder));
        // Windows scrolls 3 lines a notch: still one step.
        assert_eq!(wheel_steps(3.0), 1.0);
        assert_eq!(wheel_steps(-3.0), -1.0);
        assert_eq!(wheel_steps(0.0), 0.0);
        assert!((stepped(0.5, 1.0) - 0.55).abs() < 1e-6);
        assert!((stepped(0.5, -1.0) - 0.45).abs() < 1e-6);
        // A volume set on the bar between marks goes to the next mark.
        assert!((stepped(0.53, 1.0) - 0.6).abs() < 1e-6);
        assert_eq!(stepped(1.0, 1.0), 1.0);
        assert_eq!(stepped(0.02, -1.0), 0.0);
    }
}
