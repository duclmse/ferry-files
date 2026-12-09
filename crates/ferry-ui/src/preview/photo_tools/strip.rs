//! The slideshow, the strip of pictures under one shown full screen, and a GIF's frames.

use super::*;

impl Preview {
    /// Starts the slideshow (full screen), or stops it.
    pub(in crate::preview) fn toggle_slideshow(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.tools.slide.take().is_some() {
            cx.notify();
            return;
        }
        if !self.full {
            self.set_full(true, window, cx);
        }
        self.tools.slide_run += 1;
        let run = self.tools.slide_run;
        self.tools.slide = Some(run);
        cx.spawn(async move |this, cx| loop {
            let secs = this
                .update(cx, |_, cx| slide_secs(crate::settings::prefs_ref(cx)))
                .unwrap_or(4);
            cx.background_executor()
                .timer(Duration::from_secs(secs as u64))
                .await;
            let go = this
                .update(cx, |this, cx| {
                    if this.tools.slide != Some(run) {
                        return false;
                    }
                    if !this.full {
                        this.tools.slide = None;
                        cx.notify();
                        return false;
                    }
                    let shuffle = crate::settings::prefs_ref(cx).slide_shuffle;
                    match this.place {
                        Some((i, n)) if this.context.is_none() => {
                            let to = slide_next(i, n, shuffle, roll());
                            if to == i + 1 {
                                cx.emit(PreviewEvent::Step(1));
                            } else {
                                cx.emit(PreviewEvent::GoTo(to));
                            }
                        }
                        _ => cx.emit(PreviewEvent::Step(1)),
                    }
                    true
                })
                .unwrap_or(false);
            if !go {
                break;
            }
        })
        .detach();
        cx.notify();
    }

    /// The pictures around this one, for the full screen strip; their thumbnails no longer in it
    /// are freed.
    pub(in crate::preview) fn set_strip(&mut self, strip: (usize, Vec<Entry>)) {
        let keep: std::collections::HashSet<&str> =
            strip.1.iter().map(|e| e.path.as_str()).collect();
        let gone: Vec<String> = self
            .tools
            .strip_thumbs
            .keys()
            .filter(|p| !keep.contains(p.as_str()))
            .cloned()
            .collect();
        for p in gone {
            if let Some(Some(r)) = self.tools.strip_thumbs.remove(&p) {
                self.doomed.push(r);
            }
        }
        self.tools.strip = strip;
    }

    /// Full screen, the strip's thumbnails are read, one after the other.
    pub(in crate::preview) fn want_strip(&mut self, cx: &mut Context<Self>) {
        if !self.full || self.tools.strip_reading {
            return;
        }
        let Some((key, dev, _)) = self.last.clone() else {
            return;
        };
        let allowed = key == "mac" || crate::settings::prefs_ref(cx).phone_thumbs;
        let wanted: Vec<Entry> = self
            .tools
            .strip
            .1
            .iter()
            .filter(|e| !self.tools.strip_thumbs.contains_key(&e.path))
            .cloned()
            .collect();
        if wanted.is_empty() {
            return;
        }
        if !allowed {
            for e in wanted {
                self.tools.strip_thumbs.insert(e.path, None);
            }
            return;
        }
        self.tools.strip_reading = true;
        let svg = cx.svg_renderer();
        cx.spawn(async move |this, cx| {
            for e in wanted {
                let (k, d, s, e2) = (key.clone(), dev.clone(), svg.clone(), e.clone());
                let made = cx
                    .background_executor()
                    .spawn(async move {
                        loading::thumb_image(&k, &d, &e2).and_then(|i| i.to_image_data(s).ok())
                    })
                    .await;
                let go = this
                    .update(cx, |this, cx| {
                        let wanted = this.tools.strip.1.iter().any(|x| x.path == e.path);
                        if wanted {
                            this.tools.strip_thumbs.insert(e.path.clone(), made);
                            cx.notify();
                        } else if let Some(r) = made {
                            this.doomed.push(r);
                        }
                        this.full
                    })
                    .unwrap_or(false);
                if !go {
                    break;
                }
            }
            let _ = this.update(cx, |this, cx| {
                this.tools.strip_reading = false;
                this.want_strip(cx);
            });
        })
        .detach();
    }

    /// Full screen, the pictures around this one, the one shown marked; a click shows one.
    pub(in crate::preview) fn strip_view(
        &self,
        t: Theme,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Stateful<gpui::Div>> {
        let (first, entries) = &self.tools.strip;
        let current = self.place?.0;
        if entries.len() < 2 || self.context.is_some() {
            return None;
        }
        let cells = entries.iter().enumerate().map(|(k, e)| {
            let place = first + k;
            let thumb = self.tools.strip_thumbs.get(&e.path).cloned().flatten();
            let tip = SharedString::from(e.name.clone());
            div()
                .id(("pic-strip", k))
                .flex_none()
                .w(px(64.))
                .h(px(48.))
                .rounded(crate::theme::size::r6())
                .overflow_hidden()
                .border_2()
                .border_color(if place == current {
                    t.accent
                } else {
                    gpui::transparent_black().into()
                })
                .bg(t.hover)
                .cursor_pointer()
                .child(match thumb {
                    Some(r) => img(r)
                        .size_full()
                        .object_fit(ObjectFit::Cover)
                        .into_any_element(),
                    None => div().into_any_element(),
                })
                .tooltip(move |_, cx| crate::widgets::Tip::view(tip.clone(), cx))
                .on_click(cx.listener(move |_, _, _, cx| cx.emit(PreviewEvent::GoTo(place))))
        });
        Some(
            div()
                .id("pic-strip")
                .occlude()
                .max_w_full()
                .overflow_hidden()
                .flex()
                .flex_row()
                .justify_center()
                .gap_1()
                .p_1()
                .rounded(crate::theme::size::r12())
                .bg(t.overlay)
                .shadow(t.floating())
                .children(cells),
        )
    }

    /// An animated picture's frame count (GIF), when it has more than one.
    pub(in crate::preview) fn animated(&self) -> Option<usize> {
        let r = self.pic_render.as_ref()?;
        (r.frame_count() > 1).then(|| r.frame_count())
    }

    /// Pauses an animated GIF on its first frame, or plays it again.
    pub(in crate::preview) fn toggle_gif(&mut self, cx: &mut Context<Self>) {
        if let Some((_, _, f)) = self.tools.frame.take() {
            self.doomed.push(f);
            cx.notify();
        } else {
            self.show_frame(0, cx);
        }
    }

    /// Shows the frame `by` frames on from the paused one.
    pub(in crate::preview) fn step_frame(&mut self, by: isize, cx: &mut Context<Self>) {
        let (Some(n), Some((i, _, _))) = (self.animated(), &self.tools.frame) else {
            return;
        };
        let to = (*i as isize + by).rem_euclid(n as isize) as usize;
        self.show_frame(to, cx);
    }

    /// Shows frame `i` of the animated picture, still, turned as the picture is.
    pub(in crate::preview) fn show_frame(&mut self, i: usize, cx: &mut Context<Self>) {
        let Some(r) = self.pic_render.clone() else {
            return;
        };
        let n = r.frame_count();
        if n < 2 {
            return;
        }
        let i = i % n;
        let s = r.size(i);
        let one = r.as_bytes(i).and_then(|b| {
            image::RgbaImage::from_raw(
                u32::try_from(s.width.0).ok()?,
                u32::try_from(s.height.0).ok()?,
                b.to_vec(),
            )
        });
        let Some(one) = one else {
            return;
        };
        // The bytes are in GPUI's order already: kept as they are.
        let still = gpui::RenderImage::new(vec![image::Frame::new(one)]);
        let still = if self.turns.is_multiple_of(4) {
            Some(still)
        } else {
            turn(&still, self.turns)
        };
        if let Some(still) = still {
            if let Some((_, _, old)) = self.tools.frame.replace((i, self.turns, Arc::new(still))) {
                self.doomed.push(old);
            }
        }
        cx.notify();
    }
}
