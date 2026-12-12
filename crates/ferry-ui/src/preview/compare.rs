//! Two to four pictures side by side, zoomed and moved together: each fitted to its cell, then
//! all zoomed by the same share and moved by the same offset.

use super::pictures::{natural_size, whole_fit, Pic, MAX_ZOOM};
use super::*;

/// One picture compared: its name, and once read, its pixels and the size its header gives (or
/// what went wrong).
pub(super) struct Compared {
    pub name: String,
    pub pic: Option<Pic>,
    pub dims: Option<(u32, u32)>,
    pub failed: Option<String>,
}

/// The columns and rows `n` pictures are laid out in: side by side up to three, two by two for
/// four.
pub fn grid(n: usize) -> (usize, usize) {
    match n {
        0 | 1 => (1, 1),
        4 => (2, 2),
        n => (n, 1),
    }
}

/// The view's state: the zoom as a share of each picture's fit, the offset, and a drag.
#[derive(Default)]
pub(super) struct CompareView {
    pub zoom: f32,
    pub pan: (f32, f32),
    pub drag: Option<((f32, f32), (f32, f32))>,
    /// What's drawn, to free when the pictures go.
    pub drawn: Vec<Arc<gpui::RenderImage>>,
}

impl Preview {
    /// Whether the pictures picked can be compared.
    pub(super) fn can_compare(&self) -> bool {
        self.compare_set.as_ref().is_some_and(|c| {
            (2..=4).contains(&c.2.len()) && c.2.iter().all(|e| is_picture(&e.name))
        })
    }

    /// Shows the pictures picked side by side, reading them one after the other.
    pub(super) fn start_compare(&mut self, cx: &mut Context<Self>) {
        let Some((key, dev, entries)) = self.compare_set.clone() else {
            return;
        };
        self.asked += 1;
        self.free_picture(cx);
        self.cmp = CompareView {
            zoom: 1.0,
            ..Default::default()
        };
        self.shown = Shown::Compare(
            entries
                .iter()
                .map(|e| Compared {
                    name: e.name.clone(),
                    pic: None,
                    dims: None,
                    failed: None,
                })
                .collect(),
        );
        let asked = self.asked;
        cx.spawn(async move |this, cx| {
            for (k, e) in entries.into_iter().enumerate() {
                let (key, dev) = (key.clone(), dev.clone());
                let got = cx
                    .background_executor()
                    .spawn(async move {
                        if is_heif(&e.name) {
                            return loading::heif(&key, &dev, e);
                        }
                        let format = picture_format(&e.name).unwrap_or(ImageFormat::Jpeg);
                        loading::picture(&key, &dev, e, format)
                    })
                    .await;
                let go = this
                    .update(cx, |this, cx| {
                        if this.asked != asked {
                            return false;
                        }
                        let Shown::Compare(list) = &mut this.shown else {
                            return false;
                        };
                        if let Some(c) = list.get_mut(k) {
                            match got {
                                Shown::Picture(_, pic, dims) => {
                                    c.pic = Some(pic);
                                    c.dims = dims;
                                }
                                Shown::Failed(why) => c.failed = Some(why),
                                _ => c.failed = Some("Too big to show.".into()),
                            }
                        }
                        cx.notify();
                        true
                    })
                    .unwrap_or(false);
                if !go {
                    break;
                }
            }
        })
        .detach();
        cx.notify();
    }

    /// Back to the pictures picked.
    pub(super) fn stop_compare(&mut self, cx: &mut Context<Self>) {
        if let Some((_, _, entries)) = &self.compare_set {
            let n = entries.len();
            let bytes = entries.iter().map(|e| e.size).sum();
            self.free_picture(cx);
            self.shown = Shown::Several(n, bytes);
            cx.notify();
        }
    }

    /// Frees the pictures compared.
    pub(super) fn free_compared(&mut self, cx: &mut Context<Self>) {
        if let Shown::Compare(list) = &self.shown {
            for c in list {
                if let Some(p) = &c.pic {
                    p.forget(cx);
                }
            }
        }
        let drawn = std::mem::take(&mut self.cmp.drawn);
        self.doomed.extend(drawn);
    }

    fn compare_keys(&mut self, ev: &gpui::KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let m = &ev.keystroke.modifiers;
        if m.control || m.alt || m.platform {
            return;
        }
        match ev.keystroke.key.as_str() {
            "escape" => self.stop_compare(cx),
            "0" => {
                self.cmp.zoom = 1.0;
                self.cmp.pan = (0., 0.);
            }
            "+" | "=" => self.cmp.zoom = (self.cmp.zoom * 1.25).min(MAX_ZOOM * 4.),
            "-" => self.cmp.zoom = (self.cmp.zoom / 1.25).max(1.0),
            _ => return,
        }
        cx.notify();
        cx.stop_propagation();
    }

    /// The pictures in their cells, each fitted, all zoomed and moved alike.
    pub(super) fn compare_view(
        &mut self,
        window: &mut Window,
        t: Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Shown::Compare(list) = &self.shown else {
            return div().into_any_element();
        };
        let (cols, rows) = grid(list.len());
        let (sw, sh) = self.stage.get();
        const GAP: f32 = 6.;
        let cell = (
            ((sw - GAP * (cols as f32 - 1.)) / cols as f32).max(1.),
            ((sh - GAP * (rows as f32 - 1.)) / rows as f32).max(1.),
        );
        let (zoom, pan) = (self.cmp.zoom, self.cmp.pan);
        let mut drawn = vec![];
        let mut cells = vec![];
        let mut most = (0f32, 0f32);
        for (k, c) in list.iter().enumerate() {
            let render = c.pic.as_ref().and_then(|p| p.render(window, cx));
            let inner = match (&c.pic, &render) {
                (Some(p), Some(r)) => {
                    drawn.push(r.clone());
                    let s = r.size(0);
                    let nat = natural_size(c.dims, Some((s.width.0 as f32, s.height.0 as f32)))
                        .unwrap_or((1., 1.));
                    let z = whole_fit(nat, cell) * zoom;
                    let (cw, ch) = (nat.0 * z, nat.1 * z);
                    // The offset is kept so no picture leaves a gap it needn't.
                    let reach = (((cw - cell.0) / 2.).max(0.), ((ch - cell.1) / 2.).max(0.));
                    most = (most.0.max(reach.0), most.1.max(reach.1));
                    let (px_, py_) = (
                        pan.0.clamp(-reach.0, reach.0),
                        pan.1.clamp(-reach.1, reach.1),
                    );
                    img(p.source())
                        .absolute()
                        .left(px((cell.0 - cw) / 2. + px_))
                        .top(px((cell.1 - ch) / 2. + py_))
                        .w(px(cw))
                        .h(px(ch))
                        .object_fit(ObjectFit::Fill)
                        .into_any_element()
                }
                _ => div()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_sm()
                    .text_color(if c.failed.is_some() {
                        t.danger
                    } else {
                        t.muted
                    })
                    .child(
                        c.failed
                            .clone()
                            .unwrap_or_else(|| format!("Reading {}…", c.name)),
                    )
                    .into_any_element(),
            };
            let label = div()
                .absolute()
                .bottom(px(6.))
                .left(px(6.))
                .max_w(px((cell.0 - 12.).max(0.)))
                .px_2()
                .py_0p5()
                .rounded(crate::theme::size::r6())
                .bg(t.overlay)
                .text_xs()
                .text_color(t.text)
                .truncate()
                .child(c.name.clone());
            cells.push(
                div()
                    .absolute()
                    .left(px((k % cols) as f32 * (cell.0 + GAP)))
                    .top(px((k / cols) as f32 * (cell.1 + GAP)))
                    .w(px(cell.0))
                    .h(px(cell.1))
                    .overflow_hidden()
                    .rounded(crate::theme::size::r8())
                    .bg(t.hover)
                    .child(inner)
                    .child(label),
            );
        }
        // Frees what was drawn before but isn't now.
        for old in std::mem::take(&mut self.cmp.drawn) {
            if !drawn.iter().any(|d| Arc::ptr_eq(d, &old)) {
                self.doomed.push(old);
            }
        }
        self.cmp.drawn = drawn;
        // Moved no further than the picture that reaches furthest.
        self.cmp.pan = (
            self.cmp.pan.0.clamp(-most.0, most.0),
            self.cmp.pan.1.clamp(-most.1, most.1),
        );
        let stage = self.stage.clone();
        let stage_at = self.stage_at.clone();
        let me = cx.entity_id();
        let bar = div()
            .flex_none()
            .h(px(40.))
            .px_2()
            .flex()
            .flex_row()
            .items_center()
            .justify_center()
            .gap_2()
            .child(crate::widgets::word_button(
                "cmp-back",
                Some(Icon::Left),
                "Back",
                false,
                t,
                cx.listener(|this, _, _, cx| this.stop_compare(cx)),
            ))
            .child(crate::widgets::zoom_control(
                "cmp-zoom",
                format!("{:.0}%", zoom * 100.),
                ("Zoom out (−)", "Zoom in (+)"),
                (zoom > 1.0, true),
                t,
                cx.listener(|this, _, _, cx| {
                    this.cmp.zoom = (this.cmp.zoom / 1.25).max(1.0);
                    cx.notify();
                }),
                cx.listener(|this, _, _, cx| {
                    this.cmp.zoom = (this.cmp.zoom * 1.25).min(MAX_ZOOM * 4.);
                    cx.notify();
                }),
                |d| {
                    d.tooltip(|_, cx| {
                        crate::widgets::Tip::view("Click to fit each again (0)".into(), cx)
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.cmp.zoom = 1.0;
                        this.cmp.pan = (0., 0.);
                        cx.notify();
                    }))
                },
            ));
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(
                div().flex_1().min_h_0().p_1().child(
                    div()
                        .id("cmp-stage")
                        .relative()
                        .size_full()
                        .track_focus(&self.focus)
                        .on_key_down(cx.listener(Self::compare_keys))
                        .on_mouse_down(
                            gpui::MouseButton::Left,
                            cx.listener(|this, ev: &gpui::MouseDownEvent, window, _| {
                                window.focus(&this.focus);
                                let p = (f32::from(ev.position.x), f32::from(ev.position.y));
                                this.cmp.drag = Some((p, this.cmp.pan));
                            }),
                        )
                        .on_mouse_move(cx.listener(|this, ev: &gpui::MouseMoveEvent, _, cx| {
                            let Some((from, pan)) = this.cmp.drag else {
                                return;
                            };
                            if ev.pressed_button != Some(gpui::MouseButton::Left) {
                                this.cmp.drag = None;
                                return;
                            }
                            this.cmp.pan = (
                                pan.0 + f32::from(ev.position.x) - from.0,
                                pan.1 + f32::from(ev.position.y) - from.1,
                            );
                            cx.notify();
                        }))
                        .on_mouse_up(
                            gpui::MouseButton::Left,
                            cx.listener(|this, _, _, _| this.cmp.drag = None),
                        )
                        .on_scroll_wheel(cx.listener(|this, ev: &gpui::ScrollWheelEvent, _, cx| {
                            let d = ev.delta.pixel_delta(px(20.));
                            let (dx, dy) = (f32::from(d.x), f32::from(d.y));
                            if ev.modifiers.secondary() || ev.modifiers.control {
                                this.cmp.zoom =
                                    (this.cmp.zoom * (dy * 0.01).exp()).clamp(1.0, MAX_ZOOM * 4.);
                            } else {
                                this.cmp.pan = (this.cmp.pan.0 + dx, this.cmp.pan.1 + dy);
                            }
                            cx.notify();
                            cx.stop_propagation();
                        }))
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
                        .children(cells),
                ),
            )
            .child(bar)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_are_laid_out_side_by_side_or_two_by_two() {
        assert_eq!(grid(2), (2, 1));
        assert_eq!(grid(3), (3, 1));
        assert_eq!(grid(4), (2, 2));
    }
}
