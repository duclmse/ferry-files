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
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let vertical = edge.vertical();
        let playing = self.since.is_some();
        let dur = self.duration();
        let shown_at = self.drag.map_or(self.at(), |d| d.at).min(dur);
        let video = self.info.as_ref().is_some_and(|i| i.size.is_some());
        let on_controls = self.on_controls.clone();
        let mut items: Vec<gpui::AnyElement> = vec![];
        // In the preview: the folder's media before and after, left of Play.
        if self.inline {
            for (id, i, tip, by) in [
                (
                    "player-prev",
                    Icon::Back,
                    "Previous video or sound in the folder",
                    -1,
                ),
                (
                    "player-next",
                    Icon::Forward,
                    "Next video or sound in the folder",
                    1,
                ),
            ] {
                items.push(
                    icon_button(
                        id,
                        i,
                        tip,
                        true,
                        t,
                        cx.listener(move |_, _, _, cx| cx.emit(PlayerEvent::Step(by))),
                    )
                    .into_any_element(),
                );
            }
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
                .w(px(110.))
                .text_sm()
                .text_color(t.muted)
                .child(format!("{} / {}", clock(shown_at), clock(dur)))
                .into_any_element()
        });
        items.push(self.seek_bar(edge, shown_at, t, cx).into_any_element());
        items.push(
            icon_button(
                "player-quieter",
                Icon::Quieter,
                "Quieter",
                self.volume > 0.0,
                t,
                cx.listener(|this, _, _, cx| {
                    let v = this.volume - 0.1;
                    this.set_volume(v, cx)
                }),
            )
            .into_any_element(),
        );
        let pct = format!("{}%", (self.volume * 100.0).round());
        items.push(if vertical {
            div()
                .text_xs()
                .text_color(t.muted)
                .child(pct)
                .into_any_element()
        } else {
            div()
                .w(px(40.))
                .text_sm()
                .text_color(t.muted)
                .child(pct)
                .into_any_element()
        });
        items.push(
            icon_button(
                "player-louder",
                Icon::Louder,
                "Louder",
                self.volume < 1.0,
                t,
                cx.listener(|this, _, _, cx| {
                    let v = this.volume + 0.1;
                    this.set_volume(v, cx)
                }),
            )
            .into_any_element(),
        );
        if !self.tracks.is_empty() {
            items.push(
                div()
                    .rounded(crate::theme::size::r6())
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
                    ))
                    .into_any_element(),
            );
        }
        if video {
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
            .items_center()
            .gap_2()
            .when(vertical, |d| d.flex_col().w(px(48.)).h_full().py_2())
            .when(!vertical, |d| d.flex_row().h(px(40.)).px_3())
            .on_hover(move |on, _, _| on_controls.set(*on))
            .children(items)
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
            .children(tip)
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
