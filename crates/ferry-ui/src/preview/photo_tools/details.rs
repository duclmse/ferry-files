//! The picture's details panel, its histogram, the loupe and the note.

use super::*;
use crate::scrollbar::WheelOnAxis;

impl Preview {
    pub(in crate::preview) fn toggle_details(&mut self, cx: &mut Context<Self>) {
        self.tools.details = !self.tools.details;
        cx.notify();
    }

    /// While the details show: the file's details and the histogram, read when they aren't yet.
    pub(in crate::preview) fn want_details(&mut self, cx: &mut Context<Self>) {
        if !self.tools.details || !matches!(self.shown, Shown::Picture(..)) {
            return;
        }
        if let Some(r) = self.drawn() {
            let key = Arc::as_ptr(&r) as usize;
            if self.tools.hist.as_ref().map(|h| h.0) != Some(key)
                && self.tools.hist_for != Some(key)
            {
                self.tools.hist_for = Some(key);
                cx.spawn(async move |this, cx| {
                    let h = cx
                        .background_executor()
                        .spawn(async move { r.as_bytes(0).map(photo::histogram) })
                        .await;
                    let _ = this.update(cx, |this, cx| {
                        if this.tools.hist_for == Some(key) {
                            this.tools.hist_for = None;
                        }
                        if let Some(h) = h {
                            this.tools.hist = Some((key, Arc::new(h)));
                            cx.notify();
                        }
                    });
                })
                .detach();
            }
        }
        let Some((_, dev, e)) = self.last.clone() else {
            return;
        };
        let read = self.tools.facts.as_ref().is_some_and(|f| f.0 == e.path)
            || self.tools.facts_for.as_ref() == Some(&e.path);
        if read || self.context.is_some() || self.zip_showing.is_some() {
            return;
        }
        self.tools.facts_for = Some(e.path.clone());
        cx.spawn(async move |this, cx| {
            let path = e.path.clone();
            let facts = cx
                .background_executor()
                .spawn(async move {
                    dev.read_range(&e.path, 0, e.size.min(photo::DETAILS_HEAD))
                        .map(|head| photo::details(&head))
                        .unwrap_or_default()
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.tools.facts_for = None;
                this.tools.facts = Some((path, facts));
                cx.notify();
            });
        })
        .detach();
    }

    /// The details panel, over the picture's right side: the camera's details, the histogram
    /// and the colour under the pointer.
    pub(in crate::preview) fn details_panel(
        &self,
        t: Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.tools.details {
            return None;
        }
        let path = self.last.as_ref().map(|l| l.2.path.clone());
        let facts = self
            .tools
            .facts
            .as_ref()
            .filter(|f| Some(&f.0) == path.as_ref())
            .map(|f| f.1.clone());
        let hist = self
            .drawn()
            .map(|r| Arc::as_ptr(&r) as usize)
            .and_then(|k| self.tools.hist.as_ref().filter(|h| h.0 == k))
            .map(|h| h.1.clone());
        let row = |label: SharedString, value: SharedString| {
            div()
                .flex()
                .flex_row()
                .gap_2()
                .child(
                    div()
                        .w(px(92.))
                        .flex_none()
                        .text_color(t.subtle)
                        .child(label),
                )
                .child(div().flex_1().min_w_0().text_color(t.text).child(value))
        };
        let mut rows: Vec<AnyElement> = vec![];
        match facts {
            Some(f) if !f.is_empty() => {
                rows.extend(
                    f.into_iter()
                        .map(|(k, v)| row(k.into(), v.into()).into_any_element()),
                );
            }
            Some(_) => rows.push(
                div()
                    .text_color(t.subtle)
                    .child("No camera details in this file.")
                    .into_any_element(),
            ),
            None if self.context.is_some() || self.zip_showing.is_some() => {}
            None => rows.push(
                div()
                    .text_color(t.subtle)
                    .child("Reading…")
                    .into_any_element(),
            ),
        }
        let colour = self.colour_under(cx).map(|([r, g, b], (x, y))| {
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .size(px(14.))
                        .flex_none()
                        .rounded(crate::theme::size::r4())
                        .border_1()
                        .border_color(t.line_strong)
                        .bg(gpui::rgb((r as u32) << 16 | (g as u32) << 8 | b as u32)),
                )
                .child(
                    div()
                        .text_color(t.text)
                        .child(format!("#{r:02X}{g:02X}{b:02X}  ·  {r}, {g}, {b}")),
                )
                .child(div().text_color(t.subtle).child(format!("at {x}, {y}")))
        });
        Some(
            div()
                .id("pic-details")
                .group("pic-details")
                .occlude()
                .absolute()
                .top(px(if self.full { 64. } else { 8. }))
                .right(px(8.))
                .w(px(PANEL_W))
                .max_h(px((self.stage.get().1 - 16.).max(120.)))
                .overflow_y_scroll()
                .wheel_on_axis()
                .p_3()
                .flex()
                .flex_col()
                .gap_1p5()
                .rounded(crate::theme::size::r12())
                .bg(t.overlay)
                .shadow(t.floating())
                .text_xs()
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        // The button's own room shouldn't push the rows down.
                        .h(px(18.))
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(t.text)
                                .child("Details"),
                        )
                        // Shown while the pointer is over the panel.
                        .child(
                            div()
                                .invisible()
                                .group_hover("pic-details", |s| s.visible())
                                .child(crate::widgets::icon_button(
                                    "pic-details-close",
                                    crate::icons::Icon::Close,
                                    "Close (I)",
                                    true,
                                    t,
                                    cx.listener(|this, _, _, cx| this.toggle_details(cx)),
                                )),
                        ),
                )
                .children(rows)
                .child(div().pt_1().child(histogram_view(hist, t)))
                .child(match colour {
                    Some(c) => c.into_any_element(),
                    None => div()
                        .text_color(t.subtle)
                        .child("Point at the picture to see a colour.")
                        .into_any_element(),
                })
                .into_any_element(),
        )
    }

    /// The magnifier: the part of the picture under the pointer, larger, in a box beside it.
    pub(in crate::preview) fn loupe_view(
        &self,
        source: gpui::ImageSource,
        t: Theme,
        cx: &gpui::App,
    ) -> Option<AnyElement> {
        if !self.tools.loupe {
            return None;
        }
        let p = self.tools.pointer?;
        let (fx, fy) = self.share_at(p, cx)?;
        if !(0.0..=1.0).contains(&fx) || !(0.0..=1.0).contains(&fy) {
            return None;
        }
        let (_, _, cw, ch) = self.pic_rect(cx)?;
        let (ox, oy) = self.stage_at.get();
        let (sx, sy) = (p.0 - ox, p.1 - oy);
        let (lw, lh) = (cw * LOUPE_ZOOM, ch * LOUPE_ZOOM);
        let half = LOUPE / 2.;
        Some(
            div()
                .absolute()
                .left(px(sx - half))
                .top(px(sy - half))
                .size(px(LOUPE))
                .overflow_hidden()
                .rounded(crate::theme::size::r12())
                .border_2()
                .border_color(gpui::white())
                .shadow(t.floating())
                .bg(gpui::black())
                .child(
                    img(source)
                        .absolute()
                        .left(px(half - fx * lw))
                        .top(px(half - fy * lh))
                        .w(px(lw))
                        .h(px(lh))
                        .object_fit(ObjectFit::Fill),
                )
                .into_any_element(),
        )
    }
}

/// A histogram: brightness in grey, and red, green and blue over it, in 64 bars each.
fn histogram_view(h: Option<Arc<photo::Histogram>>, t: Theme) -> AnyElement {
    const BINS: usize = 64;
    let Some(h) = h else {
        return div()
            .h(px(72.))
            .rounded(crate::theme::size::r6())
            .bg(t.hover)
            .into_any_element();
    };
    let sum = |a: &[u32; 256]| -> Vec<f32> {
        a.chunks(256 / BINS)
            .map(|c| c.iter().sum::<u32>() as f32)
            .collect()
    };
    let channels = [
        (sum(&h.l), gpui::hsla(0., 0., 0.6, 0.6)),
        (sum(&h.r), gpui::hsla(0., 0.85, 0.55, 0.45)),
        (sum(&h.g), gpui::hsla(0.33, 0.75, 0.45, 0.45)),
        (sum(&h.b), gpui::hsla(0.61, 0.85, 0.55, 0.45)),
    ];
    let top = channels
        .iter()
        .flat_map(|c| c.0.iter().copied())
        .fold(1f32, f32::max);
    gpui::canvas(
        |_, _, _| {},
        move |b, _, window, _| {
            let (w, hgt) = (f32::from(b.size.width), f32::from(b.size.height));
            let bar = w / BINS as f32;
            for (vals, color) in &channels {
                for (k, v) in vals.iter().enumerate() {
                    // A square root, so the small counts still show beside a tall peak.
                    let tall = (v / top).sqrt() * hgt;
                    if tall < 0.5 {
                        continue;
                    }
                    let at =
                        gpui::point(b.origin.x + px(k as f32 * bar), b.origin.y + px(hgt - tall));
                    window.paint_quad(gpui::fill(
                        gpui::Bounds::new(at, gpui::size(px(bar.max(1.)), px(tall))),
                        *color,
                    ));
                }
            }
        },
    )
    .w_full()
    .h(px(72.))
    .into_any_element()
}
