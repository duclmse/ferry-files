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
    canvas, div, img, list, prelude::*, px, uniform_list, Bounds, Context, Entity, ListAlignment,
    ListOffset, ListState, ObjectFit, Pixels, RenderImage, Subscription, Window,
};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

mod draw;
mod find;
mod select;
mod side;
mod view;

use self::view::{to_let_go, turn_box, unturn_point};

/// Space between pages, and around them.
const GAP: f32 = 8.0;
/// Pages drawn at once, and kept drawn (the rest are let go of).
const AT_ONCE: usize = 2;
/// What the drawn pages may take (4 bytes a pixel): the pages in view are always kept.
const KEPT_BYTES: u64 = 256 * 1024 * 1024;
/// Pages queued this far from the one in view or less are still wanted.
const WANT_NEAR: usize = 6;
/// Actual size: a point is 1/72 inch, drawn at 96 pixels an inch.
/// A heading's row, in the contents.
const HEADING_H: f32 = 24.0;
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
    /// The widest and tallest page as shown, for the turns they were found for: `scale` asks
    /// for them for every page drawn.
    extent: Cell<Option<(u8, f32, f32)>>,
    /// Drawn pages let go of, freed from the window's atlas at the next render (GPUI frees only
    /// the windows not being updated, so a handler's `drop_image` would free nothing).
    doomed: Vec<Arc<RenderImage>>,
    /// Pages drawn, with how many pixels across.
    pages: HashMap<usize, (u32, Arc<RenderImage>)>,
    drawing: HashSet<usize>,
    /// Pages that failed to draw, not asked for again until zoom or turn.
    failed: HashSet<usize>,
    /// Counts searches (and cancels): a slow older one's results are dropped.
    search_gen: u64,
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
                this.search_gen += 1;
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
            extent: Cell::new(None),
            doomed: Vec::new(),
            pages: HashMap::new(),
            drawing: HashSet::new(),
            failed: HashSet::new(),
            search_gen: 0,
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
}

/// What `PdfView::open` gives, to make the view with on the UI thread.
pub struct OpenedPdf(Source);

impl EventEmitter<PdfPrefs> for PdfView {}

impl Render for PdfView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let n = self.sizes.len();
        // Night turned on or off, here or in another PDF.
        let night = crate::settings::prefs(cx).pdf_night;
        if night != self.night {
            self.night = night;
            self.redraw();
        }
        for old in std::mem::take(&mut self.doomed) {
            cx.drop_image(old, Some(window));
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
                Icon::PrevMatch,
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
                Icon::NextMatch,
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
            .child(div().flex_1().min_w(px(80.)).child(self.find.clone()))
            .when(self.query.is_some(), |d| {
                d.child(div().text_xs().text_color(t.muted).child(match self.total {
                    0 => "None found".to_string(),
                    n => format!("{n} on {} pages", self.hits.len()),
                }))
                .child(icon_button(
                    "pdf-prev-hit",
                    Icon::PrevMatch,
                    "The previous page with a match",
                    !self.hits.is_empty(),
                    t,
                    cx.listener(|this, _, _, cx| this.step_hit(-1, cx)),
                ))
                .child(icon_button(
                    "pdf-next-hit",
                    Icon::NextMatch,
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
                .w_full()
                .flex_none()
                .h_full()
                .flex()
                .flex_col()
                .border_r_1()
                .border_color(t.line)
                .py_1()
                .child(tabs);
            if self.side == Side::Info {
                return col.child(
                    div()
                        .id("pdf-info")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .child(self.info_list(t)),
                );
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
            // Only the headings in view are made.
            col = col.child(
                uniform_list(
                    "pdf-headings",
                    self.outline.len(),
                    cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                        let t = theme(cx);
                        let width = crate::split::size(OUTLINE.key, 200., cx);
                        range
                            .filter_map(|k| {
                                let h = this.outline.get(k)?;
                                let page = h.page;
                                let indent = 8.0 + (h.level.saturating_sub(1)) as f32 * 12.0;
                                // A title that may not fit ends in an ellipsis and shows whole on
                                // hover (by a rough width: 6 px a character at this size).
                                let long =
                                    h.title.chars().count() as f32 * 6.0 > width - indent - 12.0;
                                let title = gpui::SharedString::from(h.title.clone());
                                Some(
                                    div()
                                        .id(("heading", k))
                                        .h(px(HEADING_H))
                                        .flex()
                                        .items_center()
                                        .pl(px(indent))
                                        .pr_2()
                                        .text_xs()
                                        .hover(|s| s.bg(t.hover))
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .truncate()
                                                .child(title.clone()),
                                        )
                                        .when(long, |d| {
                                            d.tooltip(move |_, cx| {
                                                crate::widgets::Tip::view(title.clone(), cx)
                                            })
                                        })
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.go_page(page, cx)
                                        })),
                                )
                            })
                            .collect()
                    }),
                )
                .flex_1()
                .min_h_0(),
            );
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
                    .on_drag_move(crate::split::follow(OUTLINE))
                    .on_drop(crate::split::done)
                    .children(outline.map(|o| crate::split::column(&OUTLINE, 200., o, cx)))
                    .child(pages),
            )
    }
}

/// The PDF's contents and info, down the left of its pages.
const OUTLINE: crate::split::Part = crate::split::Part {
    key: "pdf-contents",
    from: crate::split::From::Left,
    min: 140.,
    rest: 240.,
};
