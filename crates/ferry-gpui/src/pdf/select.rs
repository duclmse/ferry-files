//! Selecting the pages' text with the pointer, copying it, and clicking links.

use super::*;

impl PdfView {
    /// Reads page `i`'s text in the background, for selecting, unless it's here or being read.
    pub(super) fn want_text(&mut self, i: usize, cx: &mut Context<Self>) {
        if self.texts.contains_key(&i) || !self.reading.insert(i) {
            return;
        }
        let src = self.src.clone();
        cx.spawn(async move |this, cx| {
            let text = cx
                .background_executor()
                .spawn(async move { src.doc().and_then(|d| pdfium::text_of(&d, i)) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.reading.remove(&i);
                // A page without text selects nothing.
                let text = text.unwrap_or_else(|_| pdfium::PageText::default());
                this.texts.insert(i, Arc::new(text));
                cx.notify();
            });
        })
        .detach();
    }

    /// The spot under `at` on the screen: on the page there, or the page nearest above or
    /// below, as fractions of the unturned page.
    pub(super) fn spot_at(&self, at: Point<Pixels>) -> Option<Spot> {
        let bounds = self.page_bounds.borrow();
        let (&page, b) = bounds.iter().min_by(|(_, a), (_, b)| {
            let away = |b: &Bounds<Pixels>| -> f32 {
                let (top, bottom): (f32, f32) = (b.top().into(), b.bottom().into());
                let y: f32 = at.y.into();
                (top - y).max(y - bottom).max(0.0)
            };
            away(a).total_cmp(&away(b))
        })?;
        let fx = ((at.x - b.origin.x) / b.size.width).clamp(0.0, 1.0);
        let fy = ((at.y - b.origin.y) / b.size.height).clamp(0.0, 1.0);
        let (x, y) = unturn_point(fx, fy, self.turns);
        Some(Spot { page, x, y })
    }

    /// The selection as (page, byte offset in its text) from and to, in reading order; None
    /// while a page at either end has no text read yet.
    pub(super) fn sel_range(&self) -> Option<((usize, usize), (usize, usize))> {
        let (a, b) = self.sel?;
        let off = |s: Spot| self.texts.get(&s.page).map(|t| (s.page, t.at(s.x, s.y)));
        let (a, b) = (off(a)?, off(b)?);
        Some(if a <= b { (a, b) } else { (b, a) })
    }

    /// The part of page `i`'s text selected, as byte offsets.
    pub(super) fn sel_on(&self, i: usize) -> Option<(usize, usize)> {
        let ((p0, o0), (p1, o1)) = self.sel_range()?;
        if i < p0 || i > p1 {
            return None;
        }
        let len = self.texts.get(&i)?.text.len();
        let s = if i == p0 { o0 } else { 0 };
        let e = if i == p1 { o1 } else { len };
        (s < e).then_some((s, e))
    }

    /// Copies the text selected, reading the pages between its ends first if need be.
    pub(super) fn copy_text(&mut self, _: &CopyText, _: &mut Window, cx: &mut Context<Self>) {
        let Some(((p0, o0), (p1, o1))) = self.sel_range() else {
            return;
        };
        let have: HashMap<usize, Arc<pdfium::PageText>> = (p0..=p1)
            .filter_map(|i| self.texts.get(&i).map(|t| (i, t.clone())))
            .collect();
        let src = self.src.clone();
        cx.spawn(async move |_, cx| {
            let text = cx
                .background_executor()
                .spawn(async move {
                    let doc = src.doc().ok();
                    let mut out = String::new();
                    for i in p0..=p1 {
                        let read;
                        let t = match have.get(&i) {
                            Some(t) => t.as_ref(),
                            None => {
                                read = doc
                                    .as_ref()
                                    .and_then(|d| pdfium::text_of(d, i).ok())
                                    .unwrap_or_default();
                                &read
                            }
                        };
                        let s = if i == p0 { o0 } else { 0 }.min(t.text.len());
                        let e = if i == p1 { o1 } else { t.text.len() }.min(t.text.len());
                        if i > p0 {
                            out.push('\n');
                        }
                        out.push_str(t.text.get(s..e).unwrap_or_default());
                    }
                    out.replace("\r\n", "\n")
                })
                .await;
            let _ = cx.update(|cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string(text)));
        })
        .detach();
    }

    /// A click on page `i` at (`fx`, `fy`), fractions of the page: a link there goes to its page,
    /// or opens its web or mail address.
    pub(super) fn click_page(&mut self, i: usize, fx: f32, fy: f32, cx: &mut Context<Self>) {
        let (fx, fy) = unturn_point(fx, fy, self.turns);
        let src = self.src.clone();
        cx.spawn(async move |this, cx| {
            let layer = cx
                .background_executor()
                .spawn(async move { src.doc().and_then(|d| pdf::layer(&d, i + 1)) })
                .await;
            let Ok(layer) = layer else {
                return;
            };
            let hit = layer.links.into_iter().find(|l| {
                let [x, y, w, h] = l.b;
                fx >= x && fx <= x + w && fy >= y && fy <= y + h
            });
            let Some(link) = hit else {
                return;
            };
            if let Some(p) = link.page {
                let _ = this.update(cx, |this, cx| this.go_page(p + 1, cx));
            } else if let Some(uri) = link.uri.filter(|u| pdfium::openable(u)) {
                let _ = ferry_core::platform::open_url(&uri);
            }
        })
        .detach();
    }
}
