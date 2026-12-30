//! The PDF reader in the preview, drawn by PDFium through ferry-core (`preview::pdf::pdfium`,
//! `preview::pdf`): every page, drawn as many pixels across as it takes on the screen when it comes
//! into view (roughly at once, sharp once the reader stops, and for a page zoomed far in only the
//! piece in view); zoom (as wide as the preview, a whole page, actual size, in and out, panning
//! across when wider than the preview); the outline, which can be edited (`outline`);
//! the pages as thumbnails, to move, turn, delete and extract (`pages`);
//! finding text (match case, whole word, regex),
//! going from match to match, with the matches marked on the pages and listed in the Search panel;
//! links, to their page or (web and mail addresses only) the browser; going to a page; turning the
//! pages; night (light pages on dark, for every PDF); the Info panel; selecting the pages' text
//! with the pointer (a word, a line, everything), to copy (⌘C); and where each PDF was left, found
//! again when it's opened.

use crate::icons::Icon;
use crate::text_field::{FieldEvent, TextField};
use crate::theme::theme;
use crate::widgets::{icon_button, toggle_button};
use ferry_core::books::epub::{Query, Snippet};
use ferry_core::device::Device;
use ferry_core::preview::{
    password,
    pdf::{self, pdfium},
};
use gpui::{EventEmitter, FocusHandle, Focusable, MouseButton, Point, actions};

actions!(
    pdf,
    [
        CopyText,
        SelectAllText,
        FindInPdf,
        FindNext,
        FindPrevious,
        CloseFind,
        ZoomWidth,
        ZoomPage,
        ZoomActual,
        PageDown,
        PageUp,
        LineDown,
        LineUp,
        LineLeft,
        LineRight,
        ToStart,
        ToEnd,
        SaveContents,
        UndoHeading,
        DeletePages,
    ]
);

const CONTEXT: &str = "PdfView";
/// Where the PDF has the keys and no text field does (the find field takes its own).
const KEYS: &str = "PdfView && !TextField";

/// The PDF's keys. They are in a context inside the pane's, so they win over the pane's own
/// (⌘F is the pane's filter, Space its preview) while the PDF has the focus.
pub fn bind_keys(cx: &mut gpui::App) {
    cx.bind_keys([
        crate::keys::key("secondary-c", CopyText, Some(CONTEXT), cx),
        crate::keys::key("secondary-a", SelectAllText, Some(KEYS), cx),
        crate::keys::key("secondary-f", FindInPdf, Some(CONTEXT), cx),
        crate::keys::key("enter", FindNext, Some(KEYS), cx),
        crate::keys::key("shift-enter", FindPrevious, Some(CONTEXT), cx),
        crate::keys::key("escape", CloseFind, Some(KEYS), cx),
        crate::keys::key("secondary-0", ZoomActual, Some(CONTEXT), cx),
        // ⇧⌘+ and ⇧⌘-, also as a Mac reports them (⌘+ and ⌘_: `keys::mac_twin`).
        crate::keys::key("secondary-shift-=", ZoomWidth, Some(CONTEXT), cx),
        crate::keys::key("secondary-+", ZoomWidth, Some(CONTEXT), cx),
        crate::keys::key("secondary-shift--", ZoomPage, Some(CONTEXT), cx),
        crate::keys::key("secondary-_", ZoomPage, Some(CONTEXT), cx),
        crate::keys::key("pagedown", PageDown, Some(KEYS), cx),
        crate::keys::key("space", PageDown, Some(KEYS), cx),
        crate::keys::key("pageup", PageUp, Some(KEYS), cx),
        crate::keys::key("shift-space", PageUp, Some(KEYS), cx),
        crate::keys::key("down", LineDown, Some(KEYS), cx),
        crate::keys::key("up", LineUp, Some(KEYS), cx),
        crate::keys::key("left", LineLeft, Some(KEYS), cx),
        crate::keys::key("right", LineRight, Some(KEYS), cx),
        crate::keys::key("home", ToStart, Some(KEYS), cx),
        crate::keys::key("end", ToEnd, Some(KEYS), cx),
        // While the contents or the pages are edited.
        crate::keys::key("secondary-s", SaveContents, Some(CONTEXT), cx),
        crate::keys::key("secondary-z", UndoHeading, Some(KEYS), cx),
        crate::keys::key("delete", DeletePages, Some(KEYS), cx),
        crate::keys::key("backspace", DeletePages, Some(KEYS), cx),
    ]);
}

/// A place on a page: the page (from 0) and where on it, as fractions of the unturned page.
#[derive(Clone, Copy, PartialEq)]
struct Spot {
    page: usize,
    x: f32,
    y: f32,
}
use gpui::{
    Bounds, Context, Entity, ListAlignment, ListOffset, ListState, ObjectFit, Pixels, RenderImage,
    SharedString, Subscription, Window, anchored, canvas, deferred, div, img, list, prelude::*, px,
    uniform_list,
};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

mod draw;
mod find;
#[cfg(test)]
mod find_tests;
mod geom;
#[cfg(test)]
pub(crate) mod link_tests;
mod outline;
#[cfg(test)]
pub(crate) mod outline_tests;
mod pages;
#[cfg(test)]
mod pages_tests;
mod places;
mod select;
mod side;
mod view;

use self::draw::{Drawn, Kind};
use self::geom::{Anchor, Layout};
use self::view::{to_let_go, turn_box, unturn_point};

/// Space between pages, and around them.
const GAP: f32 = 8.0;
/// Pages drawn at once.
const AT_ONCE: usize = 2;
/// What the sharp pages drawn may take (4 bytes a pixel), about a screen's worth and some over:
/// the pages in view are always kept.
const KEPT_BYTES: u64 = 96 * 1024 * 1024;
/// Pages queued this far from the one in view or less are still wanted.
const WANT_NEAR: usize = 6;
/// How many drawings wait at most.
const WAITING_MAX: usize = 10;
/// How many pixels across a page's rough drawing is: quick to draw, and small.
const ROUGH_PX: u32 = 360;
/// Rough drawings are kept for pages this near the one in view.
const ROUGH_NEAR: usize = 24;
/// How long the view must keep still before the pages in view are drawn sharp.
const SETTLE_MS: u64 = 120;
/// Matches listed in the Search panel at a time.
const MATCHES_AT_ONCE: usize = 100;
/// How long typing in the find field waits before it searches.
const TYPING_MS: u64 = 300;
/// A heading's row, in the contents.
const HEADING_H: f32 = 24.0;
/// Actual size: a point is 1/72 inch, drawn at 96 pixels an inch.
const ACTUAL: f32 = 96.0 / 72.0;
/// The smallest and biggest zoom, in pixels a point (a quarter of actual size, and 8).
const MIN_SCALE: f32 = 0.25 * ACTUAL;
const MAX_SCALE: f32 = 8.0;
/// How far an arrow key scrolls.
const LINE: f32 = 48.0;

/// What the pages were laid out for: the reader's width and height, the scale (bits), the turns.
type LaidKey = (i32, i32, u32, u8);

#[derive(Clone, Copy, PartialEq)]
enum Zoom {
    Width,
    Page,
    /// Pixels a point.
    Scale(f32),
}

/// What a double or triple click grows the selection by.
#[derive(Clone, Copy, PartialEq)]
enum Unit {
    Char,
    Word,
    Line,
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
        let inner = self.key.inner.clone();
        let password = password::of(&dev, &password::place(&path, inner.as_deref()));
        pdfium::doc(self.key.clone(), password.as_deref(), move || match inner {
            // A file packed in a ZIP: read in place when stored, else unpacked to a scratch copy.
            Some(name) => pdfium::zipped_reader(&dev, &path, size, &name),
            None => pdfium::reader_of(&dev, &path),
        })
    }
}

/// What the side panel shows.
#[derive(Clone, Copy, PartialEq)]
enum Side {
    Pages,
    Contents,
    Search,
    Info,
}

/// A menu open at the pointer.
#[derive(Clone, Copy, PartialEq)]
enum Menu {
    /// On a page: Copy, Select all.
    Text,
    /// On the zoom: Fit width, Fit page, Actual size.
    Zoom,
}

/// The find options.
#[derive(Clone, Copy, Default, PartialEq)]
struct Opts {
    case: bool,
    word: bool,
    regex: bool,
}

/// A match to go to: which on its page (from 1).
#[derive(Clone, Copy)]
struct LookAt {
    page: usize,
    nth: usize,
    /// The matches are found, and only the pages aren't laid out yet.
    found: bool,
}

/// A page's matches.
struct PageHits {
    /// From 1.
    page: usize,
    count: usize,
    snippets: Vec<Snippet>,
}

pub enum PdfEvent {
    /// Night was turned on or off: the preferences changed, to be saved.
    Prefs,
    /// The contents or pages edited here were written into the PDF.
    Saved,
    /// Editing them ended, changes not saved dropped.
    Dropped,
    /// Some of its pages were saved as a PDF beside it.
    Made,
}

pub struct PdfView {
    src: Source,
    /// Quarter turns to the right (0 to 3).
    turns: u8,
    /// Whether the pages drawn were drawn for night.
    night: bool,
    /// Counts the redraws asked for (turned, night): pages drawn for an older one are dropped.
    redraws: u64,
    page_field: Entity<TextField>,
    /// Whether the page box had the keyboard last frame: it shows the page in view while it
    /// hasn't, and selects it all when it gets it.
    page_focused: bool,
    /// The outline's menu, open under the heading's name in the bar (`chapter_spot`).
    chapter_menu: Option<Point<Pixels>>,
    chapter_menu_scroll: gpui::ScrollHandle,
    chapter_spot: crate::widgets::Spot,
    side: Side,
    info: Option<Result<pdf::Info, String>>,
    /// The text selected: from where the pointer went down to where it is or went up, grown by
    /// `unit`; or all of it.
    sel: Option<(Spot, Spot)>,
    unit: Unit,
    all: bool,
    dragging: bool,
    /// The pages' text, read for selecting.
    texts: HashMap<usize, Arc<pdfium::PageText>>,
    reading: HashSet<usize>,
    /// The keys (⌘C), once a page is clicked.
    focus: FocusHandle,
    /// Gives the keys back to the pages (find closed with Escape), at the next render.
    focus_pages: bool,
    /// Each page's width and height in points.
    sizes: Vec<[f32; 2]>,
    zoom: Zoom,
    /// The page a whole-page fit is for (from 0).
    fit_ref: usize,
    list: ListState,
    /// The reader's width and height, as last drawn.
    area: Rc<Cell<(f32, f32)>>,
    /// The toolbar's width, as last drawn: a narrow one leaves out the page box, then the zoom,
    /// then Night and the turns (in the page's right-click menu too).
    bar_w: Rc<Cell<f32>>,
    /// The widest page as shown, for the turns it was found for: `scale` asks for it for every
    /// page drawn.
    widest: Cell<Option<(u8, f32)>>,
    /// The pages laid out as they are now, how far down the column the reader's top is, and how
    /// far the column is panned across.
    layout: Layout,
    view_y: f32,
    pan: f32,
    /// Where the middle of the reader is: kept through zoom, turning and resizing.
    anchor: Option<Anchor>,
    /// The sizes the pages were laid out for last, to see when they change.
    laid: Option<LaidKey>,
    /// How the view was last drawn: it's moving until it has kept still for `SETTLE_MS`.
    seen: Option<(i32, i32, LaidKey)>,
    /// The page at the top (from 0) when last laid out: what drawing goes by, as the list's own
    /// place can't be read while the list lays its pages out (GPUI holds it then).
    top: usize,
    moving: bool,
    settle: u64,
    /// The place last written, or the one the reader started at (not written).
    saved: Option<places::Place>,
    baseline: bool,
    /// Drawn pages let go of, freed from the window's atlas at the next render (GPUI frees only
    /// the windows not being updated, so a handler's `drop_image` would free nothing; and until
    /// that render GPUI may show the last frame again, which can still have them).
    doomed: Vec<Arc<RenderImage>>,
    /// Pages drawn sharp, and rough ones.
    pages: HashMap<usize, Drawn>,
    rough: HashMap<usize, Arc<RenderImage>>,
    /// What's being drawn: (page, sharp).
    drawing: HashMap<(usize, bool), Kind>,
    /// Pages that failed to draw, not asked for again until zoom or turn.
    failed: HashSet<usize>,
    /// Drawings to do, nearest first.
    wanted: Vec<(usize, Kind)>,
    /// Counts searches (and cancels): a slow older one's results are dropped.
    search_gen: u64,
    /// Counts keys typed in the find field.
    typing: u64,
    outline: Vec<pdf::Heading>,
    /// The file its contents can be edited in, if they can, and their editing.
    editable: Option<outline::Editable>,
    edit: outline::Edit,
    edit_scroll: gpui::UniformListScrollHandle,
    /// Where a heading dragged would go (before the one now there) and its level then, and how
    /// far across its row it was taken.
    heading_over: Option<(usize, usize)>,
    grabbed: Rc<Cell<f32>>,
    /// The Pages panel, and the changes made in it.
    thumbs: pages::Pages,
    outline_on: bool,
    find_on: bool,
    find: Entity<TextField>,
    opts: Opts,
    query: Option<Query>,
    /// The pages with matches, in order.
    hits: Vec<PageHits>,
    total: usize,
    /// The match gone to last, counting from the first.
    cur: Option<usize>,
    /// Where the search under way goes, in place of the first match from the page in view.
    look: Option<LookAt>,
    /// The page's marks come in before the view goes to the match.
    pending: bool,
    /// How many matches the Search panel lists.
    listed: usize,
    /// Each page's matches, each as a box a line (fractions of the page).
    marks: HashMap<usize, Vec<Vec<[f32; 4]>>>,
    marks_asked: HashSet<usize>,
    /// Each page's links, read once.
    links: HashMap<usize, Arc<Vec<pdfium::Link>>>,
    links_asked: HashSet<usize>,
    /// Where the pointer is over a link, and where it goes.
    hover: Option<(Point<Pixels>, SharedString)>,
    menu: Option<(Point<Pixels>, Menu)>,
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
            f.set_bare();
            f
        });
        let sub = cx.subscribe(&find, |this, _, ev: &FieldEvent, cx| match ev {
            // Typed in the Search panel's box after find was ended: it's on again.
            FieldEvent::Submit(text) => {
                this.find_on = true;
                let same = this.query.as_ref().is_some_and(|q| q.find == *text);
                if same {
                    this.step_hit(1, cx);
                } else {
                    this.search(text.clone(), cx);
                }
            }
            FieldEvent::Cancel => this.close_find(cx),
            FieldEvent::Changed(text) => {
                this.find_on = true;
                this.typed(text.clone(), cx)
            }
        });
        let page_field = cx.new(|cx| {
            let mut f = TextField::new("", 0..0, cx);
            f.set_hint("Page");
            f.set_bare();
            f
        });
        let page_sub = cx.subscribe(&page_field, |this, _, ev: &FieldEvent, cx| {
            if let FieldEvent::Submit(text) = ev {
                match text.trim().parse::<usize>() {
                    Ok(p) if (1..=this.sizes.len()).contains(&p) => {
                        this.error = None;
                        // Back to the pages, so the box shows the page in view again.
                        this.focus_pages = true;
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
        // A reader going away without the preview taking its pages first (its tab closed) frees
        // them from the atlas itself (deferred: the window may be in the middle of an update,
        // which `drop_image` can't reach). Those the preview took are freed at its render.
        cx.on_release(|v: &mut PdfView, cx| {
            let pages = v.take_images();
            if !pages.is_empty() {
                cx.defer(move |cx| {
                    for p in pages {
                        cx.drop_image(p, None);
                    }
                });
            }
        })
        .detach();
        let night = crate::settings::prefs(cx).pdf_night;
        let key = places::key(&src.key.src, &src.key.path, src.key.size, src.key.mtime);
        let place = places::find(&key).filter(|p| p.page < n);
        let mut v = PdfView {
            src,
            turns: 0,
            night,
            redraws: 0,
            page_field,
            page_focused: false,
            chapter_menu: None,
            chapter_menu_scroll: gpui::ScrollHandle::new(),
            chapter_spot: Default::default(),
            side: Side::Contents,
            info: None,
            sel: None,
            unit: Unit::Char,
            all: false,
            dragging: false,
            texts: HashMap::new(),
            reading: HashSet::new(),
            focus: cx.focus_handle(),
            focus_pages: false,
            sizes,
            zoom: Zoom::Width,
            fit_ref: 0,
            list: ListState::new(n, ListAlignment::Top, px(600.)),
            area: Rc::new(Cell::new((0.0, 0.0))),
            bar_w: Rc::new(Cell::new(f32::MAX)),
            widest: Cell::new(None),
            layout: Layout::default(),
            view_y: 0.0,
            pan: 0.0,
            anchor: None,
            laid: None,
            seen: None,
            top: 0,
            moving: true,
            settle: 0,
            saved: None,
            baseline: true,
            doomed: Vec::new(),
            pages: HashMap::new(),
            rough: HashMap::new(),
            drawing: HashMap::new(),
            failed: HashSet::new(),
            wanted: vec![],
            search_gen: 0,
            typing: 0,
            outline,
            editable: None,
            edit: Default::default(),
            edit_scroll: Default::default(),
            heading_over: None,
            grabbed: Default::default(),
            thumbs: Default::default(),
            outline_on: false,
            find_on: false,
            find,
            opts: Opts::default(),
            query: None,
            hits: vec![],
            total: 0,
            cur: None,
            look: None,
            pending: false,
            listed: MATCHES_AT_ONCE,
            marks: HashMap::new(),
            marks_asked: HashSet::new(),
            links: HashMap::new(),
            links_asked: HashSet::new(),
            hover: None,
            menu: None,
            error: None,
            page_bounds: Rc::new(RefCell::new(HashMap::new())),
            _subs: vec![sub, page_sub],
        };
        if let Some(p) = place {
            v.restore(&p);
            v.saved = Some(p);
        }
        v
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
        Self::open_in(key, dev, path, size, mtime, None)
    }

    /// As `open`, for the file named `inner` packed in the ZIP at `path` (`size` bytes).
    #[allow(clippy::type_complexity)]
    pub fn open_in(
        key: &str,
        dev: Arc<Device>,
        path: &str,
        size: u64,
        mtime: i64,
        inner: Option<&str>,
    ) -> Option<Result<(OpenedPdf, Vec<[f32; 2]>, Vec<pdf::Heading>), String>> {
        pdfium::pdfium()?;
        let src = Source {
            key: pdfium::Key {
                src: key.to_string(),
                path: path.to_string(),
                size,
                mtime,
                inner: inner.map(String::from),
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

impl EventEmitter<PdfEvent> for PdfView {}

impl gpui::Focusable for PdfView {
    fn focus_handle(&self, _: &gpui::App) -> gpui::FocusHandle {
        self.focus.clone()
    }
}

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
        if std::mem::take(&mut self.focus_pages) {
            window.focus(&self.focus, cx);
        }
        self.lay_out(cx);
        let now = self.page_now().min(n);
        self.show_page(now, window, cx);
        // Where the pages are is found again as they're drawn.
        self.page_bounds.borrow_mut().clear();
        let area = self.area.clone();
        let mac = |m: &'static str, o: &'static str| crate::pane::keys(m, o);
        let menu = cx.listener(|this, ev: &gpui::MouseDownEvent, _, cx| {
            this.menu = Some((ev.position, Menu::Zoom));
            cx.notify();
        });
        // Narrow, the page box and its arrows go first, then the zoom, then Night and the turns:
        // the bar stays one line, rather than wrapping onto a second.
        let bar_w = self.bar_w.clone();
        let (pages_shown, zoom_shown, tools_shown) = (
            bar_w.get() >= PAGES_FROM,
            bar_w.get() >= ZOOM_FROM,
            bar_w.get() >= TOOLS_FROM,
        );
        let bar = div()
            .relative()
            .flex()
            .flex_row()
            .overflow_hidden()
            .items_center()
            .gap_1()
            .px_1()
            .py_1()
            .border_b_1()
            .border_color(t.line)
            .child(
                canvas(
                    move |b, window, _| {
                        let now: f32 = b.size.width.into();
                        if (now - bar_w.get()).abs() > 1.0 {
                            bar_w.set(now);
                            // Drawn again next frame: `refresh` while drawing does nothing.
                            window.request_animation_frame();
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .child({
                // The side panel showing, by what it shows: its button is marked.
                let showing = self.outline_on.then_some(self.side);
                crate::widgets::button_group(
                    "pdf-panels",
                    vec![
                        crate::widgets::group_button(
                            Icon::Grid,
                            "Pages",
                            true,
                            cx.listener(|this, _, window, cx| {
                                this.show_side(Side::Pages, window, cx)
                            }),
                        )
                        .on(showing == Some(Side::Pages)),
                        crate::widgets::group_button(
                            Icon::Contents,
                            "Contents",
                            true,
                            cx.listener(|this, _, window, cx| {
                                this.show_side(Side::Contents, window, cx)
                            }),
                        )
                        .on(showing == Some(Side::Contents)),
                        crate::widgets::group_button(
                            Icon::Search,
                            mac("Find in the PDF (⌘F)", "Find in the PDF (Ctrl+F)"),
                            true,
                            cx.listener(|this, _, window, cx| {
                                this.show_side(Side::Search, window, cx)
                            }),
                        )
                        .on(showing == Some(Side::Search)),
                        crate::widgets::group_button(
                            Icon::Info,
                            "Info",
                            true,
                            cx.listener(|this, _, window, cx| {
                                this.show_side(Side::Info, window, cx)
                            }),
                        )
                        .on(showing == Some(Side::Info)),
                    ],
                    t,
                )
            })
            .child(
                div()
                    .flex_1()
                    .min_w(px(80.))
                    .flex()
                    .children(self.chapter_place(now, t, cx)),
            )
            // The page in view, typed over to go to another, and how many there are.
            .when(pages_shown, |d| {
                d.child(
                    div()
                        .h(px(24.))
                        .flex()
                        .flex_row()
                        .items_center()
                        .pr_2()
                        .rounded(crate::theme::size::r6())
                        .border_1()
                        .border_color(t.line)
                        .text_xs()
                        .child(
                            div()
                                .w(px(7. * n.max(1).to_string().len() as f32 + 18.))
                                .child(self.page_field.clone()),
                        )
                        .child(
                            div()
                                .text_color(t.muted)
                                .whitespace_nowrap()
                                .child(format!("/ {n}")),
                        ),
                )
                .child(crate::widgets::prev_next_stacked(
                    "pdf-pages",
                    (Icon::Up, Icon::Down),
                    ("Previous page", "Next page"),
                    (now > 1, now < n),
                    t,
                    cx.listener(|this, _, _, cx| {
                        let p = this.page_now();
                        this.go_page(p.saturating_sub(1).max(1), cx)
                    }),
                    cx.listener(|this, _, _, cx| {
                        let p = this.page_now();
                        this.go_page(p + 1, cx)
                    }),
                ))
                .child(div().w(px(8.)))
            })
            .when(zoom_shown, |d| {
                d.child(crate::widgets::zoom_control(
                    "pdf-zoom",
                    format!("{:.0}%", self.scale() / ACTUAL * 100.0),
                    ("Smaller", "Bigger"),
                    (true, true),
                    t,
                    cx.listener(|this, _, _, cx| this.zoom_by(1.0 / 1.25, cx)),
                    cx.listener(|this, _, _, cx| this.zoom_by(1.25, cx)),
                    |d| {
                        d.tooltip(|_, cx| {
                            crate::widgets::Tip::view("Right-click for the fits".into(), cx)
                        })
                        .on_mouse_down(MouseButton::Right, menu)
                    },
                ))
                .child(div().w(px(8.)))
            })
            .when(tools_shown, |d| {
                d.child(
                    div()
                        .rounded(crate::theme::size::r6())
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
                ))
            });
        // Find, at the top of the side panel's Search panel, over the matches it lists.
        let find_head = (self.outline_on && self.side == Side::Search).then(|| {
            let o = self.opts;
            let opt = |id: &'static str,
                       glyph: &'static str,
                       label: &'static str,
                       on: bool,
                       flip: fn(&mut Opts),
                       cx: &mut Context<Self>|
             -> gpui::AnyElement {
                toggle_button(
                    id,
                    glyph,
                    label,
                    on,
                    t,
                    cx.listener(move |this, _, _, cx| this.set_opt(flip, cx)),
                )
                .into_any_element()
            };
            let count = self.query.is_some().then(|| {
                div()
                    .px_1()
                    .text_xs()
                    .text_color(t.muted)
                    .truncate()
                    .child(self.count_text())
            });
            div()
                .flex()
                .flex_col()
                .gap_1()
                .px_1()
                .pb_1()
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_1()
                        .child(
                            crate::widgets::search_box(&self.find, false, window, cx)
                                .flex_1()
                                .min_w_0()
                                .child(opt(
                                    "pdf-case",
                                    "Aa",
                                    "Match case",
                                    o.case,
                                    |o| o.case = !o.case,
                                    cx,
                                ))
                                .child(opt(
                                    "pdf-word",
                                    "ab",
                                    "Match whole word",
                                    o.word,
                                    |o| o.word = !o.word,
                                    cx,
                                ))
                                .child(opt(
                                    "pdf-regex",
                                    ".*",
                                    "Use regular expression",
                                    o.regex,
                                    |o| o.regex = !o.regex,
                                    cx,
                                )),
                        )
                        .child(crate::widgets::prev_next_stacked(
                            "pdf-hits",
                            (Icon::Up, Icon::Down),
                            (
                                mac("Previous match (⇧Enter)", "Previous match (Shift+Enter)"),
                                "Next match (Enter)",
                            ),
                            (self.total > 0, self.total > 0),
                            t,
                            cx.listener(|this, _, _, cx| this.step_hit(-1, cx)),
                            cx.listener(|this, _, _, cx| this.step_hit(1, cx)),
                        ))
                        .child(icon_button(
                            "pdf-find-close",
                            Icon::Clear,
                            "Clear the matches (Esc)",
                            true,
                            t,
                            cx.listener(|this, _, _, cx| this.close_find(cx)),
                        )),
                )
                .children(count)
                .into_any_element()
        });
        let pages = div()
            .flex_1()
            .min_h_0()
            .relative()
            .bg(t.side)
            .on_mouse_move(cx.listener(|this, ev: &gpui::MouseMoveEvent, _, cx| {
                if !this.dragging {
                    this.point_at(ev.position, cx);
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
            .on_scroll(cx.listener(|this, ev: &gpui::ScrollEvent, _, cx| {
                // Up and down is the list's; across pans a page wider than the reader.
                let dx: f32 = ev.delta.pixel_delta(px(20.)).x.into();
                if dx != 0.0 {
                    this.pan_by(-dx, cx);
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
                            // Drawn again next frame: `refresh` while drawing does nothing.
                            window.request_animation_frame();
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .child(crate::scrollbar::list(
                "pdf-pages",
                list(
                    self.list.clone(),
                    cx.processor(|this, i: usize, window, cx| this.page(i, window, cx)),
                )
                .size_full(),
                &self.list,
            ))
            .children(self.hover.clone().map(|(at, text)| {
                deferred(
                    anchored()
                        .position(at + gpui::point(px(12.), px(18.)))
                        .snap_to_window()
                        .child(crate::widgets::Tip::view(text, cx)),
                )
                .with_priority(2)
            }));
        let outline = self.outline_on.then(|| self.side_panel(t, find_head, cx));
        div()
            .size_full()
            .flex()
            .flex_col()
            .track_focus(&self.focus)
            .key_context(CONTEXT)
            .on_action(cx.listener(Self::copy_text))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(|this, _: &FindInPdf, window, cx| this.open_find(window, cx)))
            .on_action(cx.listener(|this, _: &FindNext, _, cx| this.step_hit(1, cx)))
            .on_action(cx.listener(|this, _: &FindPrevious, _, cx| this.step_hit(-1, cx)))
            .on_action(cx.listener(|this, _: &CloseFind, _, cx| {
                if this.find_on {
                    this.close_find(cx);
                } else {
                    cx.propagate();
                }
            }))
            .on_action(cx.listener(|this, _: &SaveContents, _, cx| {
                if matches!(this.edit, outline::Edit::On(_)) {
                    this.save_contents(cx);
                } else if this.pages_unsaved() {
                    this.save_pages(cx);
                } else {
                    cx.propagate();
                }
            }))
            .on_action(cx.listener(|this, _: &UndoHeading, _, cx| {
                if matches!(this.edit, outline::Edit::On(_)) {
                    this.undo_heading(cx);
                } else if !this.undo_pages(cx) {
                    cx.propagate();
                }
            }))
            .on_action(cx.listener(|this, _: &DeletePages, _, cx| {
                if this.pages_keys() {
                    this.delete_pages(cx);
                } else {
                    cx.propagate();
                }
            }))
            .on_action(cx.listener(|this, _: &ZoomWidth, _, cx| this.set_zoom(Zoom::Width, cx)))
            .on_action(cx.listener(|this, _: &ZoomPage, _, cx| this.set_zoom(Zoom::Page, cx)))
            .on_action(
                cx.listener(|this, _: &ZoomActual, _, cx| this.set_zoom(Zoom::Scale(ACTUAL), cx)),
            )
            .on_action(cx.listener(|this, _: &PageDown, _, cx| this.scroll_page(1.0, cx)))
            .on_action(cx.listener(|this, _: &PageUp, _, cx| this.scroll_page(-1.0, cx)))
            .on_action(cx.listener(|this, _: &LineDown, _, cx| this.scroll_line(0.0, LINE, cx)))
            .on_action(cx.listener(|this, _: &LineUp, _, cx| this.scroll_line(0.0, -LINE, cx)))
            .on_action(cx.listener(|this, _: &LineLeft, _, cx| this.scroll_line(-LINE, 0.0, cx)))
            .on_action(cx.listener(|this, _: &LineRight, _, cx| this.scroll_line(LINE, 0.0, cx)))
            .on_action(cx.listener(|this, _: &ToStart, _, cx| this.scroll_to_end(false, cx)))
            .on_action(cx.listener(|this, _: &ToEnd, _, cx| this.scroll_to_end(true, cx)))
            .child(bar)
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
            .children(self.menu_view(t, cx))
            .children(self.chapter_menu_view(now, t, cx))
    }
}

/// The toolbar's widths from which the page box (with its arrows) and the zoom are shown: below
/// them the chapter's name would be squeezed to nothing.
const PAGES_FROM: f32 = 480.;
const ZOOM_FROM: f32 = 360.;
const TOOLS_FROM: f32 = 300.;

/// The PDF's contents and info, down the left of its pages.
const OUTLINE: crate::split::Part = crate::split::Part {
    key: "pdf-contents",
    from: crate::split::From::Left,
    min: 140.,
    rest: 240.,
};
