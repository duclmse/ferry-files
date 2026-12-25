//! The picture on its stage: drawn at its zoom and pan, stepped at its edges, full screen on
//! its backdrop with the bar floating over it.

use super::*;
use crate::widgets::Named as _;

impl Preview {
    /// The picture, in the preview or full screen.
    pub(super) fn picture_view(
        &self,
        image: &Pic,
        window: &mut Window,
        t: Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let full = self.full;
        let natural = self.nat;
        let source: gpui::ImageSource = match (&self.tools.frame, &self.turned) {
            (Some((_, _, f)), _) => f.clone().into(),
            (None, Some((_, r))) => r.clone().into(),
            (None, None) => image.source(),
        };
        let drawn_turns = self.turned.as_ref().map_or(0, |x| x.0);
        let backdrop = self.backdrop(cx);
        let (can_back, can_on) = self.can_step();
        let stage = self.stage.clone();
        let stage_at = self.stage_at.clone();
        let me = cx.entity_id();
        let (sw, sh) = stage.get();
        let z = self.current_zoom(cx);
        let pad = if full { 0. } else { PAD };
        let picture = match natural {
            Some((w, h)) if sw > 0. && sh > 0. => {
                let (cw, ch) = (w * z, h * z);
                let left = pad + (self.room.0 - cw) / 2. + self.pan.0;
                let top = pad + (self.room.1 - ch) / 2. + self.pan.1;
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .child(
                        img(source.clone())
                            .absolute()
                            .left(px(left))
                            .top(px(top))
                            .w(px(cw))
                            .h(px(ch))
                            .object_fit(ObjectFit::Fill),
                    )
                    // Past what one texture holds, the file's own pixels over it.
                    .children(self.tile_views((left, top, cw, ch), drawn_turns))
                    .into_any_element()
            }
            // The stage isn't measured yet (the card's first frame): nothing, rather than the
            // whole picture for a frame and then the picture as it's fitted.
            Some(_) => div().into_any_element(),
            // Its size isn't known yet (a file GPUI is still decoding).
            None => img(source.clone())
                .size_full()
                .object_fit(ObjectFit::Contain)
                .into_any_element(),
        };
        // The picture on a card, so its edges show on any background; full screen, on
        // black. It is dragged, and the wheel moves or zooms it.
        let cropping = self.tools.crop.is_some();
        // Full screen, both sides stay at the first and last picture, dimmed and doing nothing,
        // so the buttons don't come and go (and nothing past the ends is reached).
        let edge = |id: &'static str, left: bool, enabled: bool| {
            div()
                .id(id)
                .button_named(if left {
                    "Previous picture"
                } else {
                    "Next picture"
                })
                .group(id)
                .absolute()
                .top_0()
                .bottom_0()
                .w(px(step_zone(sw)))
                .when(left, |d| d.left_0().justify_start())
                .when(!left, |d| d.right_0().justify_end())
                .flex()
                .items_center()
                .px_3()
                .when(enabled, |d| d.cursor_pointer())
                .child(
                    div()
                        .opacity(0.)
                        .group_hover(id, move |s| s.opacity(if enabled { 1. } else { 0.3 }))
                        .child(crate::widgets::icon(
                            if left { Icon::Left } else { Icon::Right },
                            if full { gpui::white().into() } else { t.muted },
                        )),
                )
                .on_click(cx.listener(move |this, _: &gpui::ClickEvent, _, cx| {
                    // Every click steps, quick ones too: a double click here is two
                    // steps, not a zoom (`press`).
                    if enabled && !this.was_dragged() {
                        cx.emit(PreviewEvent::Step(if left { -1 } else { 1 }));
                    }
                }))
        };
        let card = div()
            .id("picture-stage")
            .relative()
            .size_full()
            .overflow_hidden()
            .when(!full, |d| d.rounded(crate::theme::size::r8()).bg(t.hover))
            .track_focus(&self.focus)
            .when(!full, |d| d.on_key_down(cx.listener(Self::picture_keys)))
            .on_mouse_down(gpui::MouseButton::Left, cx.listener(Self::press))
            .on_mouse_down(
                gpui::MouseButton::Right,
                cx.listener(|this, ev: &gpui::MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.tools.menu = Some(ev.position);
                    this.tools.menu_on_picture = true;
                    cx.notify();
                }),
            )
            .on_mouse_move(cx.listener(|this, ev, _, cx| this.drag_to(ev, cx)))
            .on_mouse_up(
                gpui::MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.drag = None;
                    this.crop_up(cx);
                }),
            )
            .on_mouse_up_out(
                gpui::MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.drag = None;
                    this.crop_up(cx);
                }),
            )
            .on_hover(cx.listener(|this, over: &bool, _, cx| {
                if !*over && this.tools.pointer.take().is_some() {
                    cx.notify();
                }
            }))
            .on_scroll(cx.listener(|this, ev, _, cx| this.wheel(ev, cx)))
            .child(
                gpui::canvas(
                    move |b, window, _| {
                        let now = (f32::from(b.size.width), f32::from(b.size.height));
                        stage_at.set((f32::from(b.origin.x), f32::from(b.origin.y)));
                        if stage.get() != now {
                            stage.set(now);
                            // Drawn again next frame: a notify while drawing is dropped.
                            window.on_next_frame(move |_, cx| cx.notify(me));
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
            )
            .when(full && backdrop == Backdrop::Checker, |d| {
                d.child(checkerboard())
            })
            .child(picture)
            .children(self.crop_overlay(t, cx))
            .when((can_back || full) && !cropping, |d| {
                d.child(edge("pic-edge-left", true, can_back))
            })
            .when((can_on || full) && !cropping, |d| {
                d.child(edge("pic-edge-right", false, can_on))
            })
            .children(self.loupe_view(source, t, cx))
            .children(self.details_panel(t, cx));
        let crop_bar = self.crop_bar(t, window, cx);
        let sizes_menu = self.crop_sizes_menu(t, cx);
        let more = self.more_menu(t, cx);
        let bar = self.picture_bar(t, cx);
        let fit_menu = self.fit_menu_view(t, cx);
        if full {
            let vp = window.viewport_size();
            // The bar floats over the picture, shown only while the pointer is near the
            // bottom (or on the bar, or its menu is open). It takes the clicks on it, so
            // they don't step or drag the picture under it.
            let shown_bar = self.bar_near
                || self.fit_menu.is_some()
                || self.tools.menu.is_some()
                || crop_bar.is_some();
            let strip = self.strip_view(t, cx).map(|s| {
                s.opacity(if shown_bar { 1. } else { 0. })
                    .hover(|s| s.opacity(1.))
            });
            let bar = div()
                .id("picture-full-bar")
                .absolute()
                .bottom(px(BAR_GAP))
                .left_0()
                .right_0()
                .px(px(BAR_GAP))
                .flex()
                .flex_col()
                .items_center()
                .gap_2()
                .children(crop_bar)
                .children(strip)
                .child(
                    bar.id("picture-full-bar-box")
                        .occlude()
                        .p_1p5()
                        .rounded(crate::theme::size::r12())
                        .bg(t.overlay)
                        .shadow(t.floating())
                        .opacity(if shown_bar { 1. } else { 0. })
                        .hover(|s| s.opacity(1.)),
                );
            // The picture's details float at the top, shown with the bar.
            let info = self.picture_info(t, cx).map(|info| {
                div()
                    .absolute()
                    .top(px(BAR_GAP))
                    .left_0()
                    .right_0()
                    .px(px(BAR_GAP))
                    .flex()
                    .justify_center()
                    .child(
                        info.id("picture-full-info")
                            .occlude()
                            .opacity(if shown_bar { 1. } else { 0. })
                            .hover(|s| s.opacity(1.)),
                    )
            });
            let (near, top) = (vp.height - px(BAR_ZONE), px(BAR_ZONE));
            let shown = div()
                .id("picture-full")
                .relative()
                .track_focus(&self.focus)
                .on_key_down(cx.listener(Self::picture_keys))
                .on_mouse_move(cx.listener(move |this, ev: &gpui::MouseMoveEvent, _, cx| {
                    let now = ev.position.y >= near || ev.position.y <= top;
                    if now != this.bar_near {
                        this.bar_near = now;
                        cx.notify();
                    }
                }))
                .w(vp.width)
                .h(vp.height)
                .bg(match backdrop {
                    Backdrop::Grey => gpui::rgb(0x808080).into(),
                    Backdrop::White => gpui::white(),
                    Backdrop::Black | Backdrop::Checker => gpui::black(),
                })
                .child(card)
                .child(bar)
                .children(info);
            // The menu goes beside the full screen view, not in it: it is drawn deferred
            // already, and GPUI can't defer drawing inside what's deferred.
            div()
                .flex_1()
                .child(note(
                    "Shown full screen (F or Esc to leave).".into(),
                    t.muted,
                ))
                .child(
                    gpui::deferred(
                        gpui::anchored()
                            .position(gpui::point(px(0.), px(0.)))
                            .child(shown),
                    )
                    .with_priority(2),
                )
                .children(fit_menu)
                .children(more)
                .children(sizes_menu)
                .into_any_element()
        } else {
            div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .child(div().flex_1().min_h_0().p_1().child(card))
                .children(crop_bar.map(|b| div().flex_none().px_1().child(b)))
                .child(bar.flex_none().h(px(40.)).px_2())
                .children(fit_menu)
                .children(more)
                .children(sizes_menu)
                .into_any_element()
        }
    }
}
