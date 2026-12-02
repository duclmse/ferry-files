//! The PDF reader in the preview, drawn by PDFium through ferry-core (`preview::pdfium`,
//! `preview::pdf`), as the Tauri app's (`src/app/preview/pdf_view.rs`) is: every page, drawn as
//! many pixels across as it takes on the screen when it comes into view; zoom (as wide as the
//! preview, a whole page, actual size, in and out); the outline; finding text, with the matches
//! marked on the pages; links, to their page or (web and mail addresses only) the browser; going
//! to a page; turning the pages; night (light pages on dark, for every PDF); the Info tab; and
//! selecting the pages' text with the pointer, to copy (⌘C).

use crate::icons::Icon;
use crate::text_field::{FieldEvent, TextField};
use crate::theme::theme;
use crate::widgets::{icon, icon_button};
use ferry_core::books::epub::Query;
use ferry_core::device::Device;
use ferry_core::preview::{pdf, pdfium};
use gpui::{actions, EventEmitter, FocusHandle, KeyBinding, MouseButton, Point};

actions!(pdf, [CopyText]);

const CONTEXT: &str = "PdfView";

pub fn bind_keys(cx: &mut gpui::App) {
    cx.bind_keys([KeyBinding::new("secondary-c", CopyText, Some(CONTEXT))]);
}

/// A place on a page: the page (from 0) and where on it, as fractions of the unturned page.
#[derive(Clone, Copy, PartialEq)]
struct Spot {
    page: usize,
    x: f32,
    y: f32,
}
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

/// The side panel's tabs.
#[derive(Clone, Copy, PartialEq)]
enum Side {
    Contents,
    Info,
}

/// Night was turned on or off: the preferences changed, to be saved.
pub struct PdfPrefs;

pub struct PdfView {
    src: Source,
    /// Quarter turns to the right (0 to 3).
    turns: u8,
    /// Whether the pages drawn were drawn for night.
    night: bool,
    /// Counts the redraws asked for (turned, night): pages drawn for an older one are dropped.
    redraws: u64,
    page_field: Entity<TextField>,
    side: Side,
    info: Option<Result<pdf::Info, String>>,
    /// The text selected: from where the pointer went down to where it is or went up.
    sel: Option<(Spot, Spot)>,
    dragging: bool,
    /// The pages' text, read for selecting.
    texts: HashMap<usize, Arc<pdfium::PageText>>,
    reading: HashSet<usize>,
    /// The keys (⌘C), once a page is clicked.
    focus: FocusHandle,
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
        let page_field = cx.new(|cx| {
            let mut f = TextField::new("", 0..0, cx);
            f.set_hint("Page");
            f
        });
        let page_sub = cx.subscribe(&page_field, |this, _, ev: &FieldEvent, cx| {
            if let FieldEvent::Submit(text) = ev {
                match text.trim().parse::<usize>() {
                    Ok(p) if (1..=this.sizes.len()).contains(&p) => {
                        this.error = None;
                        this.go_page(p, cx);
                    }
                    _ => {
                        this.error = Some(format!(
                            "Type a page number from 1 to {}.",
                            this.sizes.len()
                        ));
                        cx.notify();
                    }
                }
            }
        });
        let night = crate::settings::prefs(cx).pdf_night;
        PdfView {
            src,
            turns: 0,
            night,
            redraws: 0,
            page_field,
            side: Side::Contents,
            info: None,
            sel: None,
            dragging: false,
            texts: HashMap::new(),
            reading: HashSet::new(),
            focus: cx.focus_handle(),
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
            _subs: vec![sub, page_sub],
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
        Some(src.doc().map(|doc| {
            let sizes = pdfium::sizes(&doc);
            let outline = pdf::outline(&doc).map(|o| o.headings).unwrap_or_default();
            (OpenedPdf(src), sizes, outline)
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

    /// Page `i`'s width and height in points as shown: swapped when turned on its side.
    fn shown(&self, i: usize) -> [f32; 2] {
        let [w, h] = self.sizes[i];
        if self.turns % 2 == 1 {
            [h, w]
        } else {
            [w, h]
        }
    }

    /// Pixels a point, for the zoom and the reader's size.
    fn scale(&self) -> f32 {
        let (w, h) = self.area.get();
        let shown: Vec<[f32; 2]> = (0..self.sizes.len()).map(|i| self.shown(i)).collect();
        let widest = shown.iter().map(|s| s[0]).fold(1.0, f32::max);
        let tallest = shown.iter().map(|s| s[1]).fold(1.0, f32::max);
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

    /// Lets go of every page drawn, to be drawn again (turned, or night turned on or off), on
    /// the page the reader was on.
    fn redraw(&mut self) {
        let top = self.list.logical_scroll_top();
        self.redraws += 1;
        self.pages.clear();
        self.wanted.clear();
        self.list.reset(self.sizes.len());
        self.list.scroll_to(top);
    }

    fn turn(&mut self, by: u8, cx: &mut Context<Self>) {
        self.turns = (self.turns + by) % 4;
        self.redraw();
        cx.notify();
    }

    fn flip_night(&mut self, cx: &mut Context<Self>) {
        let mut p = crate::settings::prefs(cx);
        p.pdf_night = !p.pdf_night;
        cx.set_global(p);
        cx.emit(PdfPrefs);
        cx.notify();
    }

    /// Reads page `i`'s text in the background, for selecting, unless it's here or being read.
    fn want_text(&mut self, i: usize, cx: &mut Context<Self>) {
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
    fn spot_at(&self, at: Point<Pixels>) -> Option<Spot> {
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
    fn sel_range(&self) -> Option<((usize, usize), (usize, usize))> {
        let (a, b) = self.sel?;
        let off = |s: Spot| self.texts.get(&s.page).map(|t| (s.page, t.at(s.x, s.y)));
        let (a, b) = (off(a)?, off(b)?);
        Some(if a <= b { (a, b) } else { (b, a) })
    }

    /// The part of page `i`'s text selected, as byte offsets.
    fn sel_on(&self, i: usize) -> Option<(usize, usize)> {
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
    fn copy_text(&mut self, _: &CopyText, _: &mut Window, cx: &mut Context<Self>) {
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

    /// The Info tab's rows, read when it's first shown.
    fn want_info(&mut self, cx: &mut Context<Self>) {
        if self.info.is_some() {
            return;
        }
        self.info = Some(Err(String::new()));
        let src = self.src.clone();
        cx.spawn(async move |this, cx| {
            let info = cx
                .background_executor()
                .spawn(async move { src.doc().map(|d| pdf::info(&d)) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.info = Some(info);
                cx.notify();
            });
        })
        .detach();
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
            let (turns, night, redraws) = (self.turns, self.night, self.redraws);
            cx.spawn(async move |this, cx| {
                let drawn = cx
                    .background_executor()
                    .spawn(async move {
                        let doc = src.doc()?;
                        let px = pdfium::render(&doc, i, w, None)?;
                        to_image(&px, turns, night)
                    })
                    .await;
                let _ = this.update(cx, |this, cx| {
                    this.drawing.remove(&i);
                    if this.redraws != redraws {
                        // Drawn turned or coloured as it no longer is.
                        this.draw_next(cx);
                        return;
                    }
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

    fn page(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) -> gpui::AnyElement {
        let [pw, ph] = self.shown(i);
        let s = self.scale();
        let (w, h) = (pw * s, ph * s);
        // Pixels across the unturned page.
        let across = if self.turns % 2 == 1 { h } else { w };
        let device = (across * window.scale_factor()).round().max(16.0) as u32;
        self.want(i, device, cx);
        self.want_marks(i, cx);
        let turns = self.turns;
        let marks: Vec<[f32; 4]> = self
            .marks
            .get(&i)
            .map(|m| m.iter().map(|b| turn_box(*b, turns)).collect())
            .unwrap_or_default();
        let chosen: Vec<[f32; 4]> = match (self.sel_on(i), self.texts.get(&i)) {
            (Some(r), Some(t)) => t.boxes(r).into_iter().map(|b| turn_box(b, turns)).collect(),
            _ => vec![],
        };
        let chosen_bg = gpui::Rgba {
            a: 0.35,
            ..theme(cx).accent
        };
        let paper = if self.night {
            gpui::black()
        } else {
            gpui::white()
        };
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
                    .bg(paper)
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
                    .children(chosen.into_iter().map(|[x, y, mw, mh]| {
                        div()
                            .absolute()
                            .left(px(x * w))
                            .top(px(y * h))
                            .w(px(mw * w))
                            .h(px(mh * h))
                            .bg(chosen_bg)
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
                    .cursor_text()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, ev: &gpui::MouseDownEvent, window, cx| {
                            window.focus(&this.focus);
                            this.want_text(i, cx);
                            this.dragging = true;
                            this.sel = this.spot_at(ev.position).map(|s| (s, s));
                            cx.notify();
                        }),
                    )
                    .on_click(cx.listener(move |this, ev: &gpui::ClickEvent, _, cx| {
                        // A drag selects; only a click follows a link.
                        if this.sel_range().is_some_and(|(a, b)| a != b) {
                            return;
                        }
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

impl PdfView {
    /// The Info tab: what the PDF says about itself.
    fn info_list(&self, t: crate::theme::Theme) -> gpui::AnyElement {
        let note = |s: String| {
            div()
                .px_2()
                .text_xs()
                .text_color(t.subtle)
                .child(s)
                .into_any_element()
        };
        match &self.info {
            None => note(String::new()),
            Some(Err(e)) if e.is_empty() => note("Reading…".into()),
            Some(Err(e)) => note(format!("Couldn't read its info: {e}")),
            Some(Ok(i)) => {
                let mut col = div().px_2().flex().flex_col().gap_1().text_xs();
                for (k, v) in i.rows() {
                    col = col.child(
                        div()
                            .flex()
                            .flex_col()
                            .child(div().text_color(t.muted).child(k))
                            .child(div().text_color(t.text).child(v)),
                    );
                }
                if !i.attachments.is_empty() {
                    col = col.child(div().pt_2().text_color(t.muted).child("Attached files"));
                    for (name, size) in &i.attachments {
                        col = col.child(
                            div()
                                .flex()
                                .flex_row()
                                .gap_2()
                                .child(div().flex_1().child(name.clone()))
                                .child(
                                    div()
                                        .text_color(t.subtle)
                                        .child(crate::folder::human_size(*size)),
                                ),
                        );
                    }
                }
                col.into_any_element()
            }
        }
    }
}

/// What `PdfView::open` gives, to make the view with on the UI thread.
pub struct OpenedPdf(Source);

/// A box on an unturned page (left, top, width, height, as fractions of it) where it is on the
/// page turned `turns` quarter turns to the right.
pub(crate) fn turn_box([x, y, w, h]: [f32; 4], turns: u8) -> [f32; 4] {
    match turns % 4 {
        1 => [1.0 - y - h, x, h, w],
        2 => [1.0 - x - w, 1.0 - y - h, w, h],
        3 => [y, 1.0 - x - w, h, w],
        _ => [x, y, w, h],
    }
}

/// A point on the turned page (fractions of it) where it is on the unturned page.
pub(crate) fn unturn_point(fx: f32, fy: f32, turns: u8) -> (f32, f32) {
    match turns % 4 {
        1 => (fy, 1.0 - fx),
        2 => (1.0 - fx, 1.0 - fy),
        3 => (1.0 - fy, fx),
        _ => (fx, fy),
    }
}

/// A pixel's colours turned round and its hue turned back, as the Tauri app's CSS
/// `invert(1) hue-rotate(180deg)`: white paper goes black, and pictures keep their colours
/// roughly.
pub(crate) fn night_pixel([r, g, b]: [u8; 3]) -> [u8; 3] {
    let (r, g, b) = (255.0 - r as f32, 255.0 - g as f32, 255.0 - b as f32);
    let c = |v: f32| v.round().clamp(0.0, 255.0) as u8;
    [
        c(-0.574 * r + 1.430 * g + 0.144 * b),
        c(0.426 * r + 0.430 * g + 0.144 * b),
        c(0.426 * r + 1.430 * g - 0.856 * b),
    ]
}

/// PDFium's drawing (`pdfium::render`: width and height, then RGBA) as GPUI's picture, BGRA,
/// turned `turns` quarter turns to the right, and in night's colours when `night`.
fn to_image(px: &[u8], turns: u8, night: bool) -> Result<Arc<RenderImage>, String> {
    let n = |at: usize| {
        px.get(at..at + 4)
            .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
            .unwrap_or(0)
    };
    let (w, h) = (n(0), n(4));
    let mut rgba = px.get(8..).unwrap_or_default().to_vec();
    for p in rgba.as_chunks_mut::<4>().0 {
        if night {
            let [r, g, b] = night_pixel([p[0], p[1], p[2]]);
            (p[0], p[1], p[2]) = (r, g, b);
        }
        p.swap(0, 2);
    }
    let frame = image::RgbaImage::from_raw(w, h, rgba)
        .ok_or_else(|| "PDFium gave a page of the wrong size.".to_string())?;
    let frame = match turns % 4 {
        1 => image::imageops::rotate90(&frame),
        2 => image::imageops::rotate180(&frame),
        3 => image::imageops::rotate270(&frame),
        _ => frame,
    };
    Ok(Arc::new(RenderImage::new(vec![image::Frame::new(frame)])))
}

impl EventEmitter<PdfPrefs> for PdfView {}

impl Render for PdfView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let n = self.sizes.len();
        // Night turned on or off, here or in another PDF.
        let night = crate::settings::prefs(cx).pdf_night;
        if night != self.night {
            self.night = night;
            self.redraw();
        }
        let now = self.page_now().min(n);
        // Where the pages are is found again as they're drawn.
        self.page_bounds.borrow_mut().clear();
        let selected = self.sel_range().is_some_and(|(a, b)| a != b);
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
                "Contents and info",
                true,
                t,
                cx.listener(|this, _, _, cx| {
                    this.outline_on = !this.outline_on;
                    if this.outline_on && this.side == Side::Info {
                        this.want_info(cx);
                    }
                    cx.notify();
                }),
            ))
            .child(div().flex_1())
            .when(selected, |d| {
                d.child(icon_button(
                    "pdf-copy",
                    Icon::Copy,
                    "Copy the text selected (⌘C)",
                    true,
                    t,
                    cx.listener(|this, _, window, cx| this.copy_text(&CopyText, window, cx)),
                ))
            })
            .child(div().w(px(48.)).child(self.page_field.clone()))
            .child(
                div()
                    .text_xs()
                    .text_color(t.muted)
                    .child(format!("{now} of {n}")),
            )
            .child(icon_button(
                "pdf-prev",
                Icon::Prev,
                "Previous page",
                now > 1,
                t,
                cx.listener(|this, _, _, cx| {
                    let p = this.page_now();
                    this.go_page(p.saturating_sub(1).max(1), cx)
                }),
            ))
            .child(icon_button(
                "pdf-next",
                Icon::Next,
                "Next page",
                now < n,
                t,
                cx.listener(|this, _, _, cx| {
                    let p = this.page_now();
                    this.go_page(p + 1, cx)
                }),
            ))
            .child(div().w(px(8.)))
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
            ))
            .child(div().w(px(8.)))
            .child(
                div()
                    .rounded_md()
                    .when(night, |d| d.bg(t.selected))
                    .child(icon_button(
                        "pdf-night",
                        Icon::Night,
                        if night {
                            "Night: light pages on dark (on)"
                        } else {
                            "Night: light pages on dark"
                        },
                        true,
                        t,
                        cx.listener(|this, _, _, cx| this.flip_night(cx)),
                    )),
            )
            .child(icon_button(
                "pdf-turn-left",
                Icon::TurnLeft,
                "Turn left",
                true,
                t,
                cx.listener(|this, _, _, cx| this.turn(3, cx)),
            ))
            .child(icon_button(
                "pdf-turn-right",
                Icon::TurnRight,
                "Turn right",
                true,
                t,
                cx.listener(|this, _, _, cx| this.turn(1, cx)),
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
            .on_mouse_move(cx.listener(|this, ev: &gpui::MouseMoveEvent, _, cx| {
                if !this.dragging {
                    return;
                }
                if ev.pressed_button != Some(MouseButton::Left) {
                    this.dragging = false;
                    return;
                }
                if let (Some(to), Some((from, _))) = (this.spot_at(ev.position), this.sel) {
                    this.want_text(to.page, cx);
                    this.sel = Some((from, to));
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, _| this.dragging = false),
            )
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
            let tab =
                |id: &'static str, label: &'static str, side: Side, cx: &mut Context<Self>| {
                    let on = self.side == side;
                    div()
                        .id(id)
                        .px_2()
                        .py_0p5()
                        .rounded_md()
                        .text_xs()
                        .text_color(if on { t.text } else { t.muted })
                        .when(on, |d| d.bg(t.selected))
                        .hover(|s| s.bg(t.hover))
                        .child(label)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.side = side;
                            if side == Side::Info {
                                this.want_info(cx);
                            }
                            cx.notify();
                        }))
                };
            let tabs = div()
                .flex()
                .flex_row()
                .gap_1()
                .px_1()
                .pb_1()
                .child(tab("pdf-tab-contents", "Contents", Side::Contents, cx))
                .child(tab("pdf-tab-info", "Info", Side::Info, cx));
            let mut col = div()
                .id("pdf-contents")
                .w(px(200.))
                .flex_none()
                .h_full()
                .overflow_y_scroll()
                .border_r_1()
                .border_color(t.line)
                .py_1()
                .child(tabs);
            if self.side == Side::Info {
                return col.child(self.info_list(t));
            }
            if self.outline.is_empty() {
                col = col.child(
                    div()
                        .px_2()
                        .text_xs()
                        .text_color(t.subtle)
                        .child("This PDF has no contents."),
                );
            }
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
            .track_focus(&self.focus)
            .key_context(CONTEXT)
            .on_action(cx.listener(Self::copy_text))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn boxes_and_clicks_turn_with_the_page() {
        let b = [0.1, 0.2, 0.3, 0.4];
        for t in 0..4u8 {
            let [x, y, w, h] = turn_box(b, t);
            // The box's middle, turned, comes back to the unturned middle.
            let (mx, my) = unturn_point(x + w / 2.0, y + h / 2.0, t);
            assert!(
                (mx - 0.25).abs() < 1e-5 && (my - 0.4).abs() < 1e-5,
                "turn {t}"
            );
        }
        assert_eq!(turn_box(b, 1), [1.0 - 0.2 - 0.4, 0.1, 0.4, 0.3]);
    }

    #[test]
    fn night_makes_paper_dark_and_keeps_hues() {
        assert_eq!(night_pixel([255, 255, 255]), [0, 0, 0]);
        assert_eq!(night_pixel([0, 0, 0]), [255, 255, 255]);
        let [r, g, b] = night_pixel([200, 0, 0]);
        assert!(r > g && r > b, "red stays reddish: {r} {g} {b}");
    }
}
