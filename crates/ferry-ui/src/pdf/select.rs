//! Selecting the pages' text with the pointer, copying it, and clicking links.

use super::*;

impl PdfView {
    /// Reads page `i`'s text in the background, for selecting, unless it's here or being read.
    pub(super) fn want_text(&mut self, i: usize, cx: &mut Context<Self>) {
        if self.texts.contains_key(&i) || !self.reading.insert(i) {
            return;
        }
        let src = self.src.clone();
        let key = src.key.clone();
        cx.spawn(async move |this, cx| {
            let text = cx
                .background_executor()
                .spawn(async move { src.doc().and_then(|d| pdfium::text_of(&d, i)) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.reading.remove(&i);
                // Saved meanwhile: this can be another page's.
                if this.src.key != key {
                    return cx.notify();
                }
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

    /// The selection as (page, byte offset in its text) from and to, in reading order, grown by
    /// a double or triple click to the word or line, or everything; None while a page at either
    /// end has no text read yet.
    pub(super) fn sel_range(&self) -> Option<((usize, usize), (usize, usize))> {
        if self.all {
            let last = self.sizes.len().checked_sub(1)?;
            self.texts.get(&0)?;
            let end = self.texts.get(&last)?.text.len();
            return Some(((0, 0), (last, end)));
        }
        let (a, b) = self.sel?;
        let off = |s: Spot| self.texts.get(&s.page).map(|t| (s.page, t.at(s.x, s.y)));
        let (a, b) = (off(a)?, off(b)?);
        let (a, b) = if a <= b { (a, b) } else { (b, a) };
        let grow = |p: (usize, usize), end: bool| {
            let Some(t) = self.texts.get(&p.0) else {
                return p;
            };
            let (s, e) = match self.unit {
                Unit::Char => (p.1, p.1),
                Unit::Word => t.word_at(p.1),
                Unit::Line => t.line_at(p.1),
            };
            (p.0, if end { e } else { s })
        };
        Some((grow(a, false), grow(b, true)))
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
            cx.update(|cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string(text)));
        })
        .detach();
    }

    /// Selects all the text (the pages' ends are read first).
    pub(super) fn select_all(&mut self, _: &SelectAllText, _: &mut Window, cx: &mut Context<Self>) {
        if self.pages_keys() {
            return self.pick_all_pages(cx);
        }
        self.all = true;
        self.sel = None;
        self.want_text(0, cx);
        self.want_text(self.sizes.len().saturating_sub(1), cx);
        cx.notify();
    }

    /// Reads page `i`'s links once, for the pointer over them and clicks on them.
    pub(super) fn want_links(&mut self, i: usize, cx: &mut Context<Self>) {
        if !self.links_asked.insert(i) {
            return;
        }
        let src = self.src.clone();
        let key = src.key.clone();
        cx.spawn(async move |this, cx| {
            let links = cx
                .background_executor()
                .spawn(async move { src.doc().and_then(|d| pdf::links(&d, i + 1)) })
                .await
                .unwrap_or_default();
            let _ = this.update(cx, |this, cx| {
                if this.src.key != key {
                    this.links_asked.remove(&i);
                    return cx.notify();
                }
                this.links.insert(i, Arc::new(links));
                cx.notify();
            });
        })
        .detach();
    }

    /// The link under `at` on the screen, as where it goes: a page (from 1) or an address.
    fn link_at(&self, at: Point<Pixels>) -> Option<(Option<usize>, Option<String>)> {
        let bounds = self.page_bounds.borrow();
        let (&page, b) = bounds.iter().find(|(_, b)| b.contains(&at))?;
        let fx = ((at.x - b.origin.x) / b.size.width).clamp(0.0, 1.0);
        let fy = ((at.y - b.origin.y) / b.size.height).clamp(0.0, 1.0);
        let (fx, fy) = unturn_point(fx, fy, self.turns);
        let link = self.links.get(&page)?.iter().find(|l| {
            let [x, y, w, h] = l.b;
            fx >= x && fx <= x + w && fy >= y && fy <= y + h
        })?;
        Some((link.page, link.uri.clone()))
    }

    /// The pointer moved over the pages: a link under it shows where it goes.
    pub(super) fn point_at(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        let text = self.link_at(at).and_then(|(page, uri)| match (page, uri) {
            (Some(p), _) => Some(SharedString::from(format!("Page {p}"))),
            (None, Some(u)) => Some(SharedString::from(u)),
            _ => None,
        });
        if text.as_ref() != self.hover.as_ref().map(|h| &h.1) {
            self.hover = text.map(|t| (at, t));
            cx.notify();
        }
    }

    /// A click at `at` on the screen: a link there goes to its page, or opens its web or mail
    /// address. Whether there was one.
    pub(super) fn follow_link(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) -> bool {
        match self.link_at(at) {
            Some((Some(p), _)) => self.go_page(p, cx),
            Some((None, Some(uri))) if pdfium::openable(&uri) => {
                cx.open_url(&uri);
            }
            _ => return false,
        }
        true
    }
}
