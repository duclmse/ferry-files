//! The PDF reader in the preview, drawn by PDFium through ferry-core (`preview::pdfium`,
//! `preview::pdf`), as the Tauri app's (`src/app/preview/pdf_view.rs`) is: every page, drawn as
//! many pixels across as it takes on the screen when it comes into view; zoom (as wide as the
//! preview, a whole page, actual size, in and out); the outline; finding text, with the matches
//! marked on the pages; and links, to their page or (web and mail addresses only) the browser.
//!
//! Selecting a page's text isn't here yet.

use crate::icons::Icon;
use crate::text_field::{FieldEvent, TextField};
use crate::theme::theme;
use crate::widgets::{icon, icon_button};
use ferry_core::books::epub::Query;
use ferry_core::device::Device;
use ferry_core::preview::{pdf, pdfium};
use gpui::{
    canvas, div, img, list, prelude::*, px, Bounds, Context, Entity, ListAlignment, ListOffset,
    ListState, ObjectFit, Pixels, RenderImage, Subscription, Window,
};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

/// Space between pages, and around them.
const GAP: f32 = 8.0;
/// Pages drawn at once, and kept drawn (the rest are let go of).
const AT_ONCE: usize = 2;
const KEPT: usize = 12;
/// Actual size: a point is 1/72 inch, drawn at 96 pixels an inch.
const ACTUAL: f32 = 96.0 / 72.0;

#[derive(Clone, Copy, PartialEq)]
enum Zoom {
    Width,
    Page,
    /// Pixels a point.
    Scale(f32),
}

/// The PDF, as PDFium opens it: what `pdfium::doc` keeps open is found again by this.
#[derive(Clone)]
struct Source {
    key: pdfium::Key,
    dev: Arc<Device>,
}

impl Source {
    fn doc(&self) -> Result<Arc<pdfium::Doc>, String> {
        let (dev, path, size) = (self.dev.clone(), self.key.path.clone(), self.key.size);
        pdfium::doc(self.key.clone(), move || {
            dev.read_range(&path, 0, size).map_err(|e| e.to_string())
        })
    }
}

pub struct PdfView {
    src: Source,
    /// Each page's width and height in points.
    sizes: Vec<[f32; 2]>,
    zoom: Zoom,
    list: ListState,
    /// The reader's width and height, as last drawn.
    area: Rc<Cell<(f32, f32)>>,
    /// Pages drawn, with how many pixels across.
    pages: HashMap<usize, (u32, Arc<RenderImage>)>,
    drawing: HashSet<usize>,
    /// Pages to draw, nearest first.
    wanted: Vec<(usize, u32)>,
    outline: Vec<pdf::Heading>,
    outline_on: bool,
    find: Entity<TextField>,
    query: Option<Query>,
    /// Pages with matches, from 1, and how many.
    hits: Vec<(usize, usize)>,
    total: usize,
    /// The match gone to last: (index into `hits`).
    at_hit: usize,
    /// Each page's match boxes, as fractions of the page.
    marks: HashMap<usize, Vec<[f32; 4]>>,
    error: Option<String>,
    /// Where each page drawn last is on the screen.
    page_bounds: Rc<RefCell<HashMap<usize, Bounds<Pixels>>>>,
    _subs: Vec<Subscription>,
}

impl PdfView {
    /// A reader for the PDF `path` on `dev` (`key` names the device for PDFium's cache), whose
    /// page sizes and outline were read already (`open`).
    fn new(
        src: Source,
        sizes: Vec<[f32; 2]>,
        outline: Vec<pdf::Heading>,
        cx: &mut Context<Self>,
    ) -> Self {
        let n = sizes.len();
        let find = cx.new(|cx| {
            let mut f = TextField::new("", 0..0, cx);
            f.set_hint("Find in the PDF");
            f
        });
        let sub = cx.subscribe(&find, |this, _, ev: &FieldEvent, cx| match ev {
            FieldEvent::Submit(text) => {
                if this.query.as_ref().is_some_and(|q| q.find == *text) {
                    this.step_hit(1, cx);
                } else {
                    this.search(text.clone(), cx);
                }
            }
            FieldEvent::Cancel => {
                this.query = None;
                this.hits.clear();
                this.marks.clear();
                cx.notify();
            }
            FieldEvent::Changed(_) => {}
        });
        PdfView {
            src,
            sizes,
            zoom: Zoom::Width,
            list: ListState::new(n, ListAlignment::Top, px(600.)),
            area: Rc::new(Cell::new((0.0, 0.0))),
            pages: HashMap::new(),
            drawing: HashSet::new(),
            wanted: vec![],
            outline,
            outline_on: false,
            find,
            query: None,
            hits: vec![],
            total: 0,
            at_hit: 0,
            marks: HashMap::new(),
            error: None,
            page_bounds: Rc::new(RefCell::new(HashMap::new())),
            _subs: vec![sub],
        }
    }

    /// Opens the PDF (slow: on a background thread): its page sizes and outline. None when
    /// PDFium isn't there.
    #[allow(clippy::type_complexity)]
    pub fn open(
        key: &str,
        dev: Arc<Device>,
        path: &str,
        size: u64,
        mtime: i64,
    ) -> Option<Result<(OpenedPdf, Vec<[f32; 2]>, Vec<pdf::Heading>), String>> {
        pdfium::pdfium()?;
        let src = Source {
            key: pdfium::Key {
                src: key.to_string(),
                path: path.to_string(),
                size,
                mtime,
                inner: None,
            },
            dev,
        };
        Some(src.doc().and_then(|doc| {
            let sizes = pdfium::sizes(&doc);
            let outline = pdf::outline(&doc).map(|o| o.headings).unwrap_or_default();
            Ok((OpenedPdf(src), sizes, outline))
        }))
    }

    pub fn with(
        opened: OpenedPdf,
        sizes: Vec<[f32; 2]>,
        outline: Vec<pdf::Heading>,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::new(opened.0, sizes, outline, cx)
    }

    /// Pixels a point, for the zoom and the reader's size.
    fn scale(&self) -> f32 {
        let (w, h) = self.area.get();
        let widest = self.sizes.iter().map(|s| s[0]).fold(1.0, f32::max);
        let tallest = self.sizes.iter().map(|s| s[1]).fold(1.0, f32::max);
        match self.zoom {
            Zoom::Width => ((w - 2.0 * GAP) / widest).max(0.05),
            Zoom::Page => ((w - 2.0 * GAP) / widest)
                .min((h - 2.0 * GAP) / tallest)
                .max(0.05),
            Zoom::Scale(s) => s,
        }
    }

    fn set_zoom(&mut self, z: Zoom, cx: &mut Context<Self>) {
        // The reader stays on the page it was on.
        let top = self.list.logical_scroll_top();
        self.zoom = z;
        self.list.reset(self.sizes.len());
        self.list.scroll_to(top);
        cx.notify();
    }

    fn zoom_by(&mut self, by: f32, cx: &mut Context<Self>) {
        let s = (self.scale() * by).clamp(0.1, 8.0);
        self.set_zoom(Zoom::Scale(s), cx);
    }

    /// The page shown at the top, from 1.
    fn page_now(&self) -> usize {
        self.list.logical_scroll_top().item_ix + 1
    }

    fn go_page(&mut self, n: usize, cx: &mut Context<Self>) {
        self.list.scroll_to(ListOffset {
            item_ix: n.saturating_sub(1).min(self.sizes.len().saturating_sub(1)),
            offset_in_item: px(0.),
        });
        cx.notify();
    }

    /// Asks for page `i` drawn `w` pixels across, unless it is (or is being).
    fn want(&mut self, i: usize, w: u32, cx: &mut Context<Self>) {
        if let Some((have, _)) = self.pages.get(&i) {
            // Close enough: not drawn again for a few pixels.
            if (*have as f32 - w as f32).abs() < w as f32 * 0.1 {
                return;
            }
        }
        if !self.wanted.iter().any(|(p, _)| *p == i) {
            self.wanted.push((i, w));
        }
        self.draw_next(cx);
    }

    /// Draws the next pages wanted, `AT_ONCE` at a time, on background threads.
    fn draw_next(&mut self, cx: &mut Context<Self>) {
        while self.drawing.len() < AT_ONCE && !self.wanted.is_empty() {
            let (i, w) = self.wanted.remove(0);
            if !self.drawing.insert(i) {
                continue;
            }
            let src = self.src.clone();
            cx.spawn(async move |this, cx| {
                let drawn = cx
                    .background_executor()
                    .spawn(async move {
                        let doc = src.doc()?;
                        let px = pdfium::render(&doc, i, w, None)?;
                        to_image(&px)
                    })
                    .await;
                let _ = this.update(cx, |this, cx| {
                    this.drawing.remove(&i);
                    match drawn {
                        Ok(img) => {
                            this.pages.insert(i, (w, img));
                            this.let_go(i);
                        }
                        Err(e) => this.error = Some(e),
                    }
                    this.draw_next(cx);
                    cx.notify();
                });
            })
            .detach();
        }
    }

    /// Lets go of the pages furthest from `near` past `KEPT`: each is megabytes of pixels.
    fn let_go(&mut self, near: usize) {
        if self.pages.len() <= KEPT {
            return;
        }
        let mut far: Vec<usize> = self.pages.keys().copied().collect();
        far.sort_by_key(|p| std::cmp::Reverse(p.abs_diff(near)));
        for p in far.into_iter().take(self.pages.len() - KEPT) {
            self.pages.remove(&p);
        }
    }

    /// Finds `text` in the PDF's text (slow: on a background thread), then goes to the first.
    fn search(&mut self, text: String, cx: &mut Context<Self>) {
        let q = Query {
            find: text,
            replace: String::new(),
            match_case: false,
            whole_word: false,
            regex: false,
            preserve_case: false,
        };
        self.query = Some(q.clone());
        self.marks.clear();
        let src = self.src.clone();
        cx.spawn(async move |this, cx| {
            let found = cx
                .background_executor()
                .spawn(async move { src.doc().and_then(|d| pdf::find(&d, &q)) })
                .await;
            let _ = this.update(cx, |this, cx| {
                match found {
                    Ok(f) => {
                        this.total = f.total;
                        this.hits = f
                            .hits
                            .iter()
                            .filter_map(|h| h.path.parse().ok().map(|n| (n, h.count)))
                            .collect();
                        this.at_hit = 0;
                        if let Some(&(n, _)) = this.hits.first() {
                            this.go_page(n, cx);
                        }
                    }
                    Err(e) => this.error = Some(e),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn step_hit(&mut self, by: isize, cx: &mut Context<Self>) {
        if self.hits.is_empty() {
            return;
        }
        let n = self.hits.len() as isize;
        self.at_hit = (self.at_hit as isize + by).rem_euclid(n) as usize;
        let page = self.hits[self.at_hit].0;
        self.go_page(page, cx);
    }

    /// The match boxes on page `i` (from 0), asked for once a page comes into view.
    fn want_marks(&mut self, i: usize, cx: &mut Context<Self>) {
        let Some(q) = self.query.clone() else {
            return;
        };
        if self.marks.contains_key(&i) || !self.hits.iter().any(|(n, _)| *n == i + 1) {
            return;
        }
        self.marks.insert(i, vec![]);
        let src = self.src.clone();
        cx.spawn(async move |this, cx| {
            let boxes = cx
                .background_executor()
                .spawn(async move { src.doc().and_then(|d| pdf::marks(&d, i + 1, &q)) })
                .await
                .unwrap_or_default();
            let _ = this.update(cx, |this, cx| {
                this.marks.insert(i, boxes.into_iter().flatten().collect());
                cx.notify();
            });
        })
        .detach();
    }

    /// A click on page `i` at (`fx`, `fy`), fractions of the page: a link there goes to its page,
    /// or opens its web or mail address.
    fn click_page(&mut self, i: usize, fx: f32, fy: f32, cx: &mut Context<Self>) {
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

    fn page(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) -> gpui::AnyElement {
        let [pw, ph] = self.sizes[i];
        let s = self.scale();
        let (w, h) = (pw * s, ph * s);
        let device = (w * window.scale_factor()).round().max(16.0) as u32;
        self.want(i, device, cx);
        self.want_marks(i, cx);
        let marks: Vec<[f32; 4]> = self.marks.get(&i).cloned().unwrap_or_default();
        let picture = self.pages.get(&i).map(|(_, img)| img.clone());
        div()
            .w_full()
            .flex()
            .justify_center()
            .py(px(GAP / 2.0))
            .child(
                div()
                    .id(("page", i))
                    .relative()
                    .w(px(w))
                    .h(px(h))
                    .bg(gpui::white())
                    .shadow_sm()
                    .when_some(picture, |d, p| {
                        d.child(img(p).absolute().size_full().object_fit(ObjectFit::Fill))
                    })
                    .children(marks.into_iter().map(|[x, y, mw, mh]| {
                        div()
                            .absolute()
                            .left(px(x * w))
                            .top(px(y * h))
                            .w(px(mw * w))
                            .h(px(mh * h))
                            .bg(gpui::rgba(0xffd40066))
                    }))
                    .child({
                        // Where the page is on the screen, for where a click on it is.
                        let bounds = self.page_bounds.clone();
                        canvas(
                            move |b, _, _| {
                                bounds.borrow_mut().insert(i, b);
                            },
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .size_full()
                    })
                    .on_click(cx.listener(move |this, ev: &gpui::ClickEvent, _, cx| {
                        if let gpui::ClickEvent::Mouse(m) = ev {
                            let at = m.up.position;
                            let b = this.page_bounds.borrow().get(&i).copied();
                            if let Some(b) = b {
                                let fx = ((at.x - b.origin.x) / b.size.width).clamp(0.0, 1.0);
                                let fy = ((at.y - b.origin.y) / b.size.height).clamp(0.0, 1.0);
                                this.click_page(i, fx, fy, cx);
                            }
                        }
                    })),
            )
            .into_any_element()
    }
}

/// What `PdfView::open` gives, to make the view with on the UI thread.
pub struct OpenedPdf(Source);

/// PDFium's drawing (`pdfium::render`: width and height, then RGBA) as GPUI's picture, BGRA.
fn to_image(px: &[u8]) -> Result<Arc<RenderImage>, String> {
    let n = |at: usize| {
        px.get(at..at + 4)
            .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
            .unwrap_or(0)
    };
    let (w, h) = (n(0), n(4));
    let mut rgba = px.get(8..).unwrap_or_default().to_vec();
    for p in rgba.as_chunks_mut::<4>().0 {
        p.swap(0, 2);
    }
    let frame = image::RgbaImage::from_raw(w, h, rgba)
        .ok_or_else(|| "PDFium gave a page of the wrong size.".to_string())?;
    Ok(Arc::new(RenderImage::new(vec![image::Frame::new(frame)])))
}

impl Render for PdfView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let n = self.sizes.len();
        let area = self.area.clone();
        let bar = div()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap_1()
            .px_1()
            .py_1()
            .border_b_1()
            .border_color(t.line)
            .child(icon_button(
                "pdf-outline",
                Icon::Contents,
                if self.outline.is_empty() {
                    "This PDF has no contents"
                } else {
                    "Contents"
                },
                !self.outline.is_empty(),
                t,
                cx.listener(|this, _, _, cx| {
                    this.outline_on = !this.outline_on;
                    cx.notify();
                }),
            ))
            .child(
                div()
                    .text_xs()
                    .text_color(t.muted)
                    .child(format!("{} / {n}", self.page_now().min(n))),
            )
            .child(div().flex_1())
            .child(icon_button(
                "pdf-out",
                Icon::ZoomOut,
                "Smaller",
                true,
                t,
                cx.listener(|this, _, _, cx| this.zoom_by(1.0 / 1.25, cx)),
            ))
            .child(
                div()
                    .text_xs()
                    .text_color(t.muted)
                    .w(px(40.))
                    .text_center()
                    .child(format!("{:.0}%", self.scale() / ACTUAL * 100.0)),
            )
            .child(icon_button(
                "pdf-in",
                Icon::ZoomIn,
                "Bigger",
                true,
                t,
                cx.listener(|this, _, _, cx| this.zoom_by(1.25, cx)),
            ))
            .child(icon_button(
                "pdf-width",
                Icon::FitWidth,
                "As wide as the preview",
                self.zoom != Zoom::Width,
                t,
                cx.listener(|this, _, _, cx| this.set_zoom(Zoom::Width, cx)),
            ))
            .child(icon_button(
                "pdf-page",
                Icon::FitPage,
                "A whole page at a time",
                self.zoom != Zoom::Page,
                t,
                cx.listener(|this, _, _, cx| this.set_zoom(Zoom::Page, cx)),
            ))
            .child(icon_button(
                "pdf-actual",
                Icon::ActualSize,
                "Actual size",
                self.zoom != Zoom::Scale(ACTUAL),
                t,
                cx.listener(|this, _, _, cx| this.set_zoom(Zoom::Scale(ACTUAL), cx)),
            ));
        let find_bar = div()
            .flex()
            .flex_row()
            .items_center()
            .gap_1()
            .px_1()
            .py_1()
            .border_b_1()
            .border_color(t.line)
            .child(icon(Icon::Search, t.muted))
            .child(div().flex_1().child(self.find.clone()))
            .when(self.query.is_some(), |d| {
                d.child(div().text_xs().text_color(t.muted).child(match self.total {
                    0 => "None found".to_string(),
                    n => format!("{n} on {} pages", self.hits.len()),
                }))
                .child(icon_button(
                    "pdf-prev-hit",
                    Icon::Up,
                    "The previous page with a match",
                    !self.hits.is_empty(),
                    t,
                    cx.listener(|this, _, _, cx| this.step_hit(-1, cx)),
                ))
                .child(icon_button(
                    "pdf-next-hit",
                    Icon::Down,
                    "The next page with a match (Enter)",
                    !self.hits.is_empty(),
                    t,
                    cx.listener(|this, _, _, cx| this.step_hit(1, cx)),
                ))
            });
        let pages = div()
            .flex_1()
            .min_h_0()
            .relative()
            .bg(t.side)
            .child(
                canvas(
                    move |bounds, window, _| {
                        let now: (f32, f32) = (bounds.size.width.into(), bounds.size.height.into());
                        let was: (f32, f32) = area.get();
                        if (now.0 - was.0).abs() > 1.0 || (now.1 - was.1).abs() > 1.0 {
                            area.set(now);
                            window.refresh();
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .child(
                list(
                    self.list.clone(),
                    cx.processor(|this, i: usize, window, cx| this.page(i, window, cx)),
                )
                .size_full(),
            );
        let outline = self.outline_on.then(|| {
            let mut col = div()
                .id("pdf-contents")
                .w(px(200.))
                .flex_none()
                .h_full()
                .overflow_y_scroll()
                .border_r_1()
                .border_color(t.line)
                .py_1();
            for (k, h) in self.outline.iter().enumerate() {
                let page = h.page;
                col = col.child(
                    div()
                        .id(("heading", k))
                        .pl(px(8.0 + (h.level.saturating_sub(1)) as f32 * 12.0))
                        .pr_2()
                        .py_1()
                        .text_xs()
                        .hover(|s| s.bg(t.hover))
                        .child(h.title.clone())
                        .on_click(cx.listener(move |this, _, _, cx| this.go_page(page, cx))),
                );
            }
            col
        });
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(bar)
            .child(find_bar)
            .when_some(self.error.clone(), |d, e| {
                d.child(div().px_2().text_xs().text_color(t.danger).child(e))
            })
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_row()
                    .children(outline)
                    .child(pages),
            )
    }
}
