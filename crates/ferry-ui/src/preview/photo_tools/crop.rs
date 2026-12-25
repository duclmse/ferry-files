//! Cropping and resizing a copy of the picture, and saving it.

use super::*;
use crate::widgets::Named as _;

impl Preview {
    /// Whether the picture can be cropped or resized into a copy.
    pub(in crate::preview) fn can_edit_copy(&self) -> bool {
        !self.tools.busy
            && self.own_file().is_some_and(|l| {
                !is_heif(&l.2.name)
                    && !matches!(picture_format(&l.2.name), Some(ImageFormat::Svg) | None)
            })
    }

    /// Starts cropping: a drag on the picture marks what's kept.
    pub(in crate::preview) fn start_crop(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_edit_copy() || self.tools.crop.is_some() {
            return;
        }
        let (w, h) = self.nat.map_or((String::new(), String::new()), |n| {
            let (w, h) = copy_size(n, None, 1.0);
            (w.to_string(), h.to_string())
        });
        let field = |text: String, hint: &'static str, cx: &mut Context<Self>| {
            cx.new(|cx| {
                let mut f = TextField::new(&text, 0..0, cx);
                f.set_hint(hint);
                f.set_bare();
                f
            })
        };
        let (wf, hf) = (field(w, "Width", cx), field(h, "Height", cx));
        let sub =
            |f: &Entity<TextField>, across: bool, window: &mut Window, cx: &mut Context<Self>| {
                cx.subscribe_in(
                    f,
                    window,
                    move |this, _, ev: &FieldEvent, window, cx| match ev {
                        FieldEvent::Changed(text) => this.typed_size(across, text, cx),
                        FieldEvent::Submit(_) => this.save_copy(cx),
                        FieldEvent::Cancel => window.focus(&this.focus, cx),
                    },
                )
            };
        let subs = [sub(&wf, true, window, cx), sub(&hf, false, window, cx)];
        self.tools.crop = Some(Crop {
            rect: None,
            grab: None,
            size: Resize::Share(1.0),
            keep: true,
            bad: (false, false),
            sizes_menu: None,
            w: wf,
            h: hf,
            _subs: subs,
        });
        cx.notify();
    }

    /// Whether a size field of the crop has the keyboard: keys typed there are its own.
    pub(in crate::preview) fn typing_size(&self, window: &Window, cx: &gpui::App) -> bool {
        self.tools
            .crop
            .as_ref()
            .is_some_and(|c| c.w.read(cx).focused(window) || c.h.read(cx).focused(window))
    }

    /// The crop as drawn on the stage: left, top, right, bottom.
    pub(in crate::preview) fn crop_drawn(&self, cx: &gpui::App) -> Option<[f32; 4]> {
        let [x, y, w, h] = self.tools.crop.as_ref()?.rect?;
        let (left, top, cw, ch) = self.pic_rect(cx)?;
        let (x0, y0) = (left + x * cw, top + y * ch);
        Some([x0, y0, x0 + w * cw, y0 + h * ch])
    }

    /// A press while cropping: on a knob or side it reshapes the crop, inside it moves it, and
    /// elsewhere a new crop starts.
    pub(in crate::preview) fn crop_press(
        &mut self,
        at: gpui::Point<gpui::Pixels>,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.tools.crop.is_none() {
            return false;
        }
        let p = (f32::from(at.x), f32::from(at.y));
        let (ox, oy) = self.stage_at.get();
        let hold = self
            .crop_drawn(cx)
            .map_or(Hold::Outside, |r| hold_at(r, (p.0 - ox, p.1 - oy)));
        let share = self.share_at(p, cx);
        if let (Some(c), Some((x, y))) = (self.tools.crop.as_mut(), share) {
            c.sizes_menu = None;
            c.grab = Some(match (c.rect, hold) {
                (Some(r), Hold::Sides(s)) => Grab::Sides(s, r),
                (Some(r), Hold::Inside) => Grab::Move((x, y), r),
                _ => {
                    let p = (x.clamp(0., 1.), y.clamp(0., 1.));
                    c.rect = Some([p.0, p.1, 0., 0.]);
                    Grab::New(p)
                }
            });
            cx.notify();
        }
        true
    }

    /// The pointer moved with the button down while cropping.
    pub(in crate::preview) fn crop_drag(
        &mut self,
        at: gpui::Point<gpui::Pixels>,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(grab) = self.tools.crop.as_ref().and_then(|c| c.grab) else {
            return self.tools.crop.is_some();
        };
        let share = self.share_at((f32::from(at.x), f32::from(at.y)), cx);
        if let (Some(c), Some((x, y))) = (self.tools.crop.as_mut(), share) {
            c.rect = Some(match grab {
                Grab::New(from) => crop_between(from, (x.clamp(0., 1.), y.clamp(0., 1.))),
                Grab::Sides(sides, r) => reshaped(r, sides, (x, y)),
                Grab::Move(from, r) => moved(r, (x - from.0, y - from.1)),
            });
            self.crop_changed(cx);
        }
        true
    }

    /// The button let go while cropping: a crop too small to see is none.
    pub(in crate::preview) fn crop_up(&mut self, cx: &mut Context<Self>) {
        let Some(c) = self.tools.crop.as_mut() else {
            return;
        };
        if c.grab.take().is_some() && c.rect.is_some_and(|r| r[2] < 0.005 || r[3] < 0.005) {
            c.rect = None;
            self.crop_changed(cx);
        }
    }

    /// The crop changed: a typed size keeping the ratio follows the crop's, and the fields
    /// show the size.
    pub(in crate::preview) fn crop_changed(&mut self, cx: &mut Context<Self>) {
        let (Some(nat), Some(c)) = (self.nat, self.tools.crop.as_mut()) else {
            return;
        };
        if let (true, Resize::To(w, _)) = (c.keep, c.size) {
            let (cw, ch) = copy_size(nat, c.rect, 1.0);
            c.size = Resize::To(w, side_for(w, cw, ch));
        }
        let (w, h) = out_size(nat, c.rect, c.size);
        c.bad = (false, false);
        for (f, v) in [(c.w.clone(), w), (c.h.clone(), h)] {
            let v = v.to_string();
            f.update(cx, |f, cx| {
                if f.text() != v {
                    f.set_text(&v, cx)
                }
            });
        }
        cx.notify();
    }

    /// A width (`across`) or height typed: the copy is made that size, the other side following
    /// the crop's ratio when it's kept.
    pub(in crate::preview) fn typed_size(
        &mut self,
        across: bool,
        text: &str,
        cx: &mut Context<Self>,
    ) {
        let (Some(nat), Some(c)) = (self.nat, self.tools.crop.as_mut()) else {
            return;
        };
        let n = typed_side(text);
        if across {
            c.bad.0 = n.is_none();
        } else {
            c.bad.1 = n.is_none();
        }
        let Some(n) = n else {
            cx.notify();
            return;
        };
        let (cw, ch) = copy_size(nat, c.rect, 1.0);
        let (w, h) = out_size(nat, c.rect, c.size);
        c.size = match (across, c.keep) {
            (true, true) => Resize::To(n, side_for(n, cw, ch)),
            (true, false) => Resize::To(n, h),
            (false, true) => Resize::To(side_for(n, ch, cw), n),
            (false, false) => Resize::To(w, n),
        };
        if c.keep {
            let (other, v) = match c.size {
                Resize::To(_, h) if across => (c.h.clone(), h),
                Resize::To(w, _) => (c.w.clone(), w),
                Resize::Share(_) => return,
            };
            c.bad = (false, false);
            other.update(cx, |f, cx| f.set_text(&v.to_string(), cx));
        }
        cx.notify();
    }

    /// The copy made at a share of the crop's size, from the sizes' menu.
    pub(in crate::preview) fn pick_share(&mut self, s: f32, cx: &mut Context<Self>) {
        if let Some(c) = self.tools.crop.as_mut() {
            c.size = Resize::Share(s);
            self.crop_changed(cx);
        }
    }

    /// Keeps the crop's ratio for typed sizes, or stops.
    pub(in crate::preview) fn toggle_keep(&mut self, cx: &mut Context<Self>) {
        if let Some(c) = self.tools.crop.as_mut() {
            c.keep = !c.keep;
            self.crop_changed(cx);
        }
    }

    /// While cropping, the parts left out are darkened and the crop outlined, with knobs on its
    /// corners and sides; the pointer shows what a press there does.
    pub(in crate::preview) fn crop_overlay(&self, t: Theme, cx: &gpui::App) -> Vec<AnyElement> {
        let (Some(_), Some((left, top, cw, ch))) = (&self.tools.crop, self.pic_rect(cx)) else {
            return vec![];
        };
        let Some([x0, y0, x1, y1]) = self.crop_drawn(cx) else {
            return vec![];
        };
        let shade = |l: f32, t_: f32, w: f32, h: f32| {
            div()
                .absolute()
                .left(px(l))
                .top(px(t_))
                .w(px(w.max(0.)))
                .h(px(h.max(0.)))
                .bg(gpui::hsla(0., 0., 0., 0.5))
                .into_any_element()
        };
        let zone = |l: f32, t_: f32, w: f32, h: f32, cursor: gpui::CursorStyle| {
            div()
                .absolute()
                .left(px(l))
                .top(px(t_))
                .w(px(w.max(0.)))
                .h(px(h.max(0.)))
                .cursor(cursor)
                .into_any_element()
        };
        let (mx, my, w, h) = ((x0 + x1) / 2., (y0 + y1) / 2., x1 - x0, y1 - y0);
        let r2 = REACH * 2.;
        use gpui::CursorStyle as C;
        let mut v = vec![
            shade(left, top, cw, y0 - top),
            shade(left, y1, cw, top + ch - y1),
            shade(left, y0, x0 - left, h),
            shade(x1, y0, left + cw - x1, h),
            div()
                .absolute()
                .left(px(x0))
                .top(px(y0))
                .w(px(w))
                .h(px(h))
                .border_2()
                .border_color(t.accent)
                .into_any_element(),
            // Where a press holds the crop, its sides, then its corners over them.
            zone(x0, y0, w, h, C::OpenHand),
            zone(x0 - REACH, y0, r2, h, C::ResizeLeftRight),
            zone(x1 - REACH, y0, r2, h, C::ResizeLeftRight),
            zone(x0, y0 - REACH, w, r2, C::ResizeUpDown),
            zone(x0, y1 - REACH, w, r2, C::ResizeUpDown),
            zone(x0 - REACH, y0 - REACH, r2, r2, C::ResizeUpLeftDownRight),
            zone(x1 - REACH, y1 - REACH, r2, r2, C::ResizeUpLeftDownRight),
            zone(x1 - REACH, y0 - REACH, r2, r2, C::ResizeUpRightDownLeft),
            zone(x0 - REACH, y1 - REACH, r2, r2, C::ResizeUpRightDownLeft),
        ];
        // The knobs, white edged in the accent, so they show on any picture.
        for (kx, ky) in [
            (x0, y0),
            (mx, y0),
            (x1, y0),
            (x1, my),
            (x1, y1),
            (mx, y1),
            (x0, y1),
            (x0, my),
        ] {
            v.push(
                div()
                    .absolute()
                    .left(px(kx - KNOB / 2.))
                    .top(px(ky - KNOB / 2.))
                    .size(px(KNOB))
                    .rounded(px(2.))
                    .bg(gpui::white())
                    .border_1()
                    .border_color(t.accent)
                    .into_any_element(),
            );
        }
        v
    }

    /// While cropping: what to do, the copy's width and height (typed, or from the sizes'
    /// menu), whether typing one keeps the ratio, and Save a copy or Cancel.
    pub(in crate::preview) fn crop_bar(
        &self,
        t: Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Stateful<gpui::Div>> {
        let c = self.tools.crop.as_ref()?;
        let share = match c.size {
            Resize::Share(s) => Some(s),
            Resize::To(..) => None,
        };
        let sized = |f: &Entity<TextField>, bad: bool| {
            crate::widgets::field_box(f, window, cx)
                .w(px(76.))
                .when(bad, |d| d.border_color(t.danger))
        };
        let keep = c.keep;
        let can_save = c.bad == (false, false);
        Some(crate::text_field::tab_between(
            div()
                .id("pic-crop-bar")
                .occlude()
                .flex()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap_2()
                .px_2()
                .py_1p5()
                .rounded(crate::theme::size::r12())
                .bg(t.overlay)
                .shadow(t.floating())
                .text_sm()
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_1()
                        .child(sized(&c.w, c.bad.0))
                        .child(div().text_color(t.subtle).child("×"))
                        .child(sized(&c.h, c.bad.1))
                        .child(div().text_color(t.subtle).child("px")),
                )
                .child(
                    div()
                        .id("pic-crop-keep")
                        .check_named("Keep ratio", keep)
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_1p5()
                        .px_1()
                        .rounded(crate::theme::size::r6())
                        .cursor_pointer()
                        .hover(|s| s.bg(t.hover))
                        .child(crate::widgets::check_box(keep, t))
                        .child(div().text_color(t.text).child("Keep ratio"))
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_keep(cx))),
                )
                .child(
                    div()
                        .id("pic-crop-sizes")
                        .button_named("Size as a share of the picture")
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_1()
                        .h(px(crate::theme::size::CTL_SM))
                        .px_2()
                        .rounded(crate::theme::size::r8())
                        .border_1()
                        .border_color(t.line_strong)
                        .cursor_pointer()
                        .hover(|s| s.bg(t.hover))
                        .text_color(t.text)
                        .child(match share {
                            Some(s) => format!("{:.0}%", s * 100.),
                            None => "Custom".into(),
                        })
                        .child(crate::widgets::icon(Icon::Down, t.muted))
                        .tooltip(|_, cx| {
                            crate::widgets::Tip::view("A share of the crop's size".into(), cx)
                        })
                        .on_click(cx.listener(|this, ev: &gpui::ClickEvent, _, cx| {
                            if let Some(c) = this.tools.crop.as_mut() {
                                c.sizes_menu = Some(ev.position());
                                cx.notify();
                            }
                        })),
                )
                .child(crate::widgets::word_button(
                    "pic-crop-save",
                    Some(Icon::Save),
                    "Save a copy",
                    can_save,
                    t,
                    cx.listener(|this, _, _, cx| this.save_copy(cx)),
                ))
                .child(crate::widgets::word_button(
                    "pic-crop-cancel",
                    None,
                    "Cancel",
                    false,
                    t,
                    cx.listener(|this, _, _, cx| {
                        this.tools.crop = None;
                        cx.notify();
                    }),
                )),
            vec![c.w.clone(), c.h.clone()],
        ))
    }

    /// The crop's sizes menu, under the button that asked for it.
    pub(in crate::preview) fn crop_sizes_menu(
        &self,
        t: Theme,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let c = self.tools.crop.as_ref()?;
        let at = c.sizes_menu?;
        let current = match c.size {
            Resize::Share(s) => SCALES.iter().position(|x| (x - s).abs() < 0.001),
            Resize::To(..) => None,
        };
        let (me, me2) = (cx.entity().downgrade(), cx.entity().downgrade());
        Some(crate::widgets::dropdown(
            "pic-crop-sizes-menu",
            at,
            SCALES
                .iter()
                .map(|s| SharedString::from(format!("{:.0}%", s * 100.)))
                .collect(),
            current.unwrap_or(SCALES.len()),
            t,
            3,
            move |i, _, cx| {
                let _ = me.update(cx, |this, cx| this.pick_share(SCALES[i], cx));
            },
            move |_, cx| {
                let _ = me2.update(cx, |this, cx| {
                    if let Some(c) = this.tools.crop.as_mut() {
                        c.sizes_menu = None;
                    }
                    cx.notify();
                });
            },
        ))
    }

    /// Saves the picture, turned, cropped and resized as set, as a new file beside it: never
    /// over one.
    pub(in crate::preview) fn save_copy(&mut self, cx: &mut Context<Self>) {
        let Some(c) = self.tools.crop.as_ref() else {
            return;
        };
        if !self.can_edit_copy() || c.bad != (false, false) {
            return;
        }
        let Some((_, dev, e)) = self.own_file() else {
            return;
        };
        let edit = photo::Edit {
            turns: self.turns,
            crop: c.rect,
            size: c.size,
        };
        self.tools.busy = true;
        cx.spawn(async move |this, cx| {
            let done = cx
                .background_executor()
                .spawn(async move {
                    let (data, _) = dev.read(&e.path).map_err(|e| e.to_string())?;
                    let (out, ext) = photo::edited(&data, edit)?;
                    for n in 1..1000 {
                        let name = photo::edited_name(&e.name, ext, n);
                        let path = beside(&e.path, &name);
                        if dev.stat(&path).map_err(|e| e.to_string())?.is_none() {
                            dev.write(&path, &out, None, true)
                                .map_err(|e| e.to_string())?;
                            return Ok(name);
                        }
                    }
                    Err("every name for the copy is taken".to_string())
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.tools.busy = false;
                match done {
                    Ok(name) => {
                        this.tools.crop = None;
                        this.set_note(format!("Saved a copy as {name}."), false, cx);
                        cx.emit(PreviewEvent::Changed);
                    }
                    Err(why) => this.set_note(format!("Couldn't save the copy: {why}"), true, cx),
                }
            });
        })
        .detach();
        cx.notify();
    }
}
