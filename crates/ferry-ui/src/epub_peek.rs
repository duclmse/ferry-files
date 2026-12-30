//! An EPUB in the preview: its cover and contents, or its chapters one at a time, as text. Only the
//! book's contents list, its cover and the chapter shown are read (`ferry_core::preview::peek`),
//! not the whole book; opening it in a pane (`books.rs`) is for editing. Find searches every
//! chapter's text, read by range from the book, and lists the matches beside the page; the chapter
//! shown marks them.

use crate::books::Picture;
use crate::books::place;
use crate::icons::Icon;
use crate::scrollbar::Scrollbars;
use crate::scrollbar::WheelOnAxis;
use crate::text_field::{FieldEvent, TextField};
use crate::theme::{Theme, theme};
use crate::widgets::{icon_button, toggle_button};
use ferry_core::books::epub::{Book, ChapterRef, Found, Meta, Query, match_ranges};
use ferry_core::books::rich::{self, Block, Link, Para};
use ferry_core::device::Device;
use ferry_core::preview::peek;
use gpui::{
    Bounds, ClipboardItem, Context, Entity, EventEmitter, Focusable, FontStyle, HighlightStyle,
    ImageFormat, ListAlignment, ListOffset, ListState, ObjectFit, Pixels, Point, ScrollHandle,
    SharedString, Subscription, UnderlineStyle, Window, canvas, combine_highlights, div, img, list,
    prelude::*, px,
};
use std::cell::RefCell;
use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;
mod draw;
use draw::*;
mod find;
#[cfg(test)]
pub(crate) mod find_tests;
mod panels;
mod select;
#[cfg(test)]
mod select_tests;
use find::*;

gpui::actions!(
    epub_peek,
    [Find, CopyText, SelectAllText, Bigger, Smaller, NormalSize]
);

const CONTEXT: &str = "EpubPeek";

pub fn bind_keys(cx: &mut gpui::App) {
    cx.bind_keys([
        crate::keys::key("secondary-f", Find, Some(CONTEXT), cx),
        crate::keys::key("secondary-c", CopyText, Some(CONTEXT), cx),
        crate::keys::key("secondary-a", SelectAllText, Some(CONTEXT), cx),
        crate::keys::key("secondary-=", Bigger, Some(CONTEXT), cx),
        crate::keys::key("secondary-+", Bigger, Some(CONTEXT), cx),
        crate::keys::key("secondary--", Smaller, Some(CONTEXT), cx),
        crate::keys::key("secondary-0", NormalSize, Some(CONTEXT), cx),
    ]);
}

/// The text size, in percent of 15 px, and its bounds.
const ZOOM_KEY: &str = "epub-zoom";

/// How far (px) the wheel has to push on past an edge to turn the chapter (two notches of a
/// mouse's wheel); the pause (ms) in the wheel's movement after reaching the edge before
/// pushing counts, so a fling that reaches it stops there; and the pause that starts the
/// count again.
const TURN: f32 = 120.;
const SETTLE: u64 = 150;
const PAUSE: u64 = 1500;

/// Counts the wheel's push on past the start or end of a chapter.
#[derive(Default)]
struct Turner {
    pushed: f32,
    last: u64,
    dir: i8,
    /// The wheel paused at the edge, so pushes count.
    ready: bool,
}

impl Turner {
    /// Starting at `now` ms: the wheel's movement going on from before doesn't count.
    fn at(now: u64) -> Turner {
        Turner {
            last: now,
            ..Default::default()
        }
    }

    /// A wheel movement of `dy` px (positive: toward the end) at `now` ms, `edge` saying
    /// whether the chapter is at its edge that way. Some(1) or Some(-1) when the push is
    /// enough to turn.
    fn push(&mut self, dy: f32, edge: bool, now: u64) -> Option<isize> {
        let dir = if dy > 0. { 1 } else { -1 };
        let gap = now.saturating_sub(self.last);
        self.last = now;
        if dy == 0. || !edge || dir != self.dir {
            self.pushed = 0.;
            self.ready = false;
            // Reaching the edge (or turning back at it) doesn't count; what follows a pause
            // does.
            self.dir = if edge && dy != 0. { dir } else { 0 };
            return None;
        }
        if !self.ready {
            if gap < SETTLE {
                return None;
            }
            self.ready = true;
        }
        if gap > PAUSE {
            self.pushed = 0.;
        }
        self.pushed += dy.abs();
        if self.pushed >= TURN {
            *self = Turner::at(now);
            return Some(dir as isize);
        }
        None
    }
}

const ZOOMS: (u32, u32) = (60, 250);
/// The bar's width from which the text size control shows: narrower, the chapter's name keeps
/// the room (⌘+ and ⌘− still size the text).
const ZOOM_FROM: f32 = 330.;

pub struct EpubPeek {
    dev: Arc<Device>,
    path: String,
    size: u64,
    title: String,
    /// The package document's details, for the Info panel.
    meta: Meta,
    chapters: Vec<ChapterRef>,
    cover: Option<Picture>,
    /// Reading the contents, or why they couldn't be.
    opening: bool,
    error: Option<String>,
    /// The chapter shown; None: the cover and contents.
    at: Option<usize>,
    /// The chapter's text, block by block (`books::blocks`), or why it couldn't be read; and its
    /// pictures, by path. Shared with the list that draws them, so no block is copied to draw it.
    text: Option<Result<Rc<Doc>, String>>,
    pictures: Rc<HashMap<String, Picture>>,
    /// Pictures replaced, freed at the next render.
    retired: Vec<Picture>,
    asked: u64,
    zoom: u32,
    /// The next chapter shown opens at its end (coming back from the one after it).
    land_end: bool,
    turner: Turner,
    clock: std::time::Instant,
    /// The cover and contents page's scrolling, and the chapter's list of blocks.
    scroll: ScrollHandle,
    list: ListState,
    /// The marks of the chapter shown, kept while it, the search and the Find panel stay.
    marks: RefCell<Option<(MarksKey, Rc<Marks>)>>,
    /// The Find panel is showing.
    finding: bool,
    find: Entity<TextField>,
    /// The search whose results show, and them (or why it failed).
    query: Option<Query>,
    found: Option<Result<Found, String>>,
    searching: bool,
    asked_find: u64,
    /// Match case, whole word, regular expression.
    opts: (bool, bool, bool),
    /// More matches asked for ("Show more") by chapter path, in hundreds.
    extra: HashMap<String, usize>,
    /// The chapters' side list is showing (the Find panel takes its place while it's open). Hidden
    /// until asked for, as the PDF's outline is.
    chapters_open: bool,
    chapters_scroll: ScrollHandle,
    /// The Info panel (the book's details) is showing, in the chapters' place.
    info_open: bool,
    /// The chapters' menu, open under the chapter's name (`chapter_spot`).
    chapter_menu: Option<Point<Pixels>>,
    chapter_menu_scroll: ScrollHandle,
    chapter_spot: crate::widgets::Spot,
    /// The bar's width, as last drawn.
    bar_w: std::rc::Rc<std::cell::Cell<f32>>,
    /// Scroll to this id once the chapter has been read (a link's fragment).
    to_anchor: Option<String>,
    /// Or to this place, where the book was read in its pane (`books::place`); and the number
    /// of the latest place gone to or handed on from here.
    to_place: Option<place::Place>,
    place_seen: u64,
    /// The text selected, whether the mouse is down, and the link it went down on.
    sel: Option<Sel>,
    dragging: Option<Option<String>>,
    /// What a double or triple click selected (its ends, and 2 or 3), for dragging on by words
    /// or lines.
    select_unit: Option<(At, At, usize)>,
    /// Where the mouse went down, so a click that slips a pixel or two still follows a link.
    pressed: Option<Point<Pixels>>,
    /// A web address a link goes to, asked about before the browser opens it.
    web_ask: Option<String>,
    over_link: bool,
    /// Where each unit of the chapter shown is on screen (those drawn last frame), for the mouse.
    spots: Spots,
    /// The match picked in the results: its chapter's path and which match in that chapter.
    hit: Option<(String, usize)>,
    /// The match to pick once the chapters are read and the search under way ends.
    look: Option<(String, usize)>,
    /// Scroll to the picked match once its chapter has been read.
    to_hit: bool,
    /// ⌘F, while the book has the focus (it takes it when clicked).
    focus: gpui::FocusHandle,
    _sub: Subscription,
}

/// What the preview of a book asks of the pane.
pub enum EpubPeekEvent {
    /// Open the book at this path to edit it.
    Edit(String),
    /// The remembered text size changed: the choices are to be saved.
    Prefs,
}

impl EventEmitter<EpubPeekEvent> for EpubPeek {}

/// The search for `find` with the options (match case, whole word, regular expression).
fn query_of(find: String, (match_case, whole_word, regex): (bool, bool, bool)) -> Query {
    Query {
        find,
        replace: String::new(),
        match_case,
        whole_word,
        regex,
        preserve_case: false,
    }
}

/// A chapter read, and where its text is: every paragraph (and table cell) is a unit, numbered
/// in reading order, which is what find, the selection and the layouts are counted in.
struct Doc {
    ch: rich::Chapter,
    /// The first unit of each block.
    first: Vec<usize>,
    /// Each unit's block, and its cell in it (0 but in a table row).
    units: Vec<(usize, usize)>,
}

impl Doc {
    fn new(ch: rich::Chapter) -> Doc {
        let (mut first, mut units) = (vec![], vec![]);
        for (b, block) in ch.blocks.iter().enumerate() {
            first.push(units.len());
            match block {
                Block::Text(_) => units.push((b, 0)),
                Block::Row(cells) => units.extend((0..cells.len()).map(|c| (b, c))),
                _ => {}
            }
        }
        Doc { ch, first, units }
    }

    fn para(&self, u: usize) -> Option<&Para> {
        let (b, c) = *self.units.get(u)?;
        match self.ch.blocks.get(b)? {
            Block::Text(p) => Some(p),
            Block::Row(cells) => cells.get(c),
            _ => None,
        }
    }

    fn text(&self, u: usize) -> &str {
        self.para(u).map_or("", |p| p.text.as_str())
    }

    /// The text between two places (either order), the paragraphs on lines and a table row's
    /// cells apart with tabs.
    fn selected(&self, sel: Sel) -> String {
        let (a, b) = sel.ordered();
        let mut out = String::new();
        for u in a.0..=b.0.min(self.units.len().saturating_sub(1)) {
            let text = self.text(u);
            let from = if u == a.0 { a.1.min(text.len()) } else { 0 };
            let to = if u == b.0 {
                b.1.min(text.len())
            } else {
                text.len()
            };
            if u > a.0 {
                let same_row = self.units[u].0 == self.units[u - 1].0
                    && matches!(self.ch.blocks[self.units[u].0], Block::Row(_));
                out.push(if same_row { '\t' } else { '\n' });
            }
            out.push_str(text.get(from..to).unwrap_or(""));
        }
        out
    }

    fn end(&self) -> Option<(usize, usize)> {
        let u = self.units.len().checked_sub(1)?;
        Some((u, self.text(u).len()))
    }
}

/// Where each unit drawn is on screen, and its text layout.
type Spots = Rc<RefCell<HashMap<usize, (Bounds<Pixels>, crate::books::ProseLayout)>>>;

/// A place in the text: a unit and a byte in it.
type At = (usize, usize);

/// The text selected: where the mouse went down, and where it is.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Sel {
    anchor: At,
    focus: At,
}

impl Sel {
    fn ordered(&self) -> (At, At) {
        if self.anchor <= self.focus {
            (self.anchor, self.focus)
        } else {
            (self.focus, self.anchor)
        }
    }

    fn is_empty(&self) -> bool {
        self.anchor == self.focus
    }

    /// The part of unit `u` (`len` bytes) that's selected.
    fn range(&self, u: usize, len: usize) -> Option<Range<usize>> {
        let (a, b) = self.ordered();
        if u < a.0 || u > b.0 {
            return None;
        }
        let from = if u == a.0 { a.1.min(len) } else { 0 };
        let to = if u == b.0 { b.1.min(len) } else { len };
        (from < to).then_some(from..to)
    }
}

/// The link at byte `i` of a paragraph.
fn link_at(p: &Para, i: usize) -> Option<&str> {
    p.spans
        .iter()
        .find(|s| s.range.contains(&i))
        .and_then(|s| s.link.as_deref())
}

pub fn picture_format(mime: &str) -> Option<ImageFormat> {
    Some(match mime {
        "image/png" => ImageFormat::Png,
        "image/jpeg" | "image/jpg" => ImageFormat::Jpeg,
        "image/gif" => ImageFormat::Gif,
        "image/webp" => ImageFormat::Webp,
        "image/svg+xml" => ImageFormat::Svg,
        _ => return None,
    })
}

impl EpubPeek {
    pub fn new(dev: Arc<Device>, path: String, size: u64, cx: &mut Context<Self>) -> Self {
        let (d, p) = (dev.clone(), path.clone());
        cx.spawn(async move |this, cx| {
            let got = cx
                .background_executor()
                .spawn(async move {
                    // The cover is decoded and scaled down here, not on the UI thread.
                    peek::contents(&d, &p, size, true).map(|mut c| {
                        let cover = c.cover.take().and_then(|(bytes, mime)| {
                            crate::books::picture_of_type(&mime, bytes, crate::books::COVER_PX)
                        });
                        (c, cover)
                    })
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.opening = false;
                match got {
                    Ok((c, cover)) => {
                        this.title = c.title;
                        this.meta = c.meta;
                        this.chapters = c.chapters;
                        this.check_place(cx);
                        this.land(cx);
                        this.retired
                            .extend(std::mem::replace(&mut this.cover, cover));
                    }
                    Err(e) => this.error = Some(format!("Couldn't read the book: {e}")),
                }
                cx.notify();
            });
        })
        .detach();
        let find = cx.new(|cx| {
            let mut f = TextField::new("", 0..0, cx);
            f.set_hint("Find in the book");
            f.set_bare();
            f
        });
        let sub = cx.subscribe(&find, |this, _, ev: &FieldEvent, cx| match ev {
            // Enter on the same words goes on to the next match.
            FieldEvent::Submit(text) => match &this.query {
                Some(q) if q.find == *text && matches!(this.found, Some(Ok(_))) => this.step(1, cx),
                _ => this.search(text.clone(), cx),
            },
            // Searched once typing has stopped for a moment.
            FieldEvent::Changed(text) => {
                this.asked_find += 1;
                let (n, text) = (this.asked_find, text.clone());
                cx.spawn(async move |this, cx| {
                    cx.background_executor()
                        .timer(Duration::from_millis(300))
                        .await;
                    let _ = this.update(cx, |this, cx| {
                        if this.asked_find == n {
                            this.search(text, cx)
                        }
                    });
                })
                .detach();
            }
            FieldEvent::Cancel => this.close_find(cx),
        });
        EpubPeek {
            dev,
            path,
            size,
            title: String::new(),
            meta: Meta::default(),
            chapters: vec![],
            cover: None,
            opening: true,
            error: None,
            at: None,
            text: None,
            pictures: Rc::new(HashMap::new()),
            retired: vec![],
            asked: 0,
            zoom: crate::settings::prefs_ref(cx)
                .sizes
                .get(ZOOM_KEY)
                .map_or(100, |z| (*z as u32).clamp(ZOOMS.0, ZOOMS.1)),
            land_end: false,
            opts: (false, false, false),
            extra: HashMap::new(),
            chapters_open: false,
            chapters_scroll: ScrollHandle::new(),
            info_open: false,
            chapter_menu: None,
            chapter_menu_scroll: ScrollHandle::new(),
            chapter_spot: Default::default(),
            bar_w: std::rc::Rc::new(std::cell::Cell::new(f32::MAX)),
            to_anchor: None,
            to_place: None,
            place_seen: 0,
            sel: None,
            dragging: None,
            select_unit: None,
            pressed: None,
            web_ask: None,
            over_link: false,
            spots: Rc::new(RefCell::new(HashMap::new())),
            turner: Turner::default(),
            clock: std::time::Instant::now(),
            scroll: ScrollHandle::new(),
            list: ListState::new(0, ListAlignment::Top, px(600.)),
            marks: RefCell::new(None),
            finding: false,
            find,
            query: None,
            found: None,
            searching: false,
            asked_find: 0,
            hit: None,
            look: None,
            to_hit: false,
            focus: cx.focus_handle(),
            _sub: sub,
        }
    }

    /// The chapter's words, each tagged with its block.
    fn chapter_words(&self) -> Vec<(usize, String)> {
        let Some(Ok(d)) = &self.text else {
            return vec![];
        };
        let texts: Vec<Option<String>> =
            d.ch.blocks
                .iter()
                .map(|b| match b {
                    Block::Text(p) => Some(p.text.clone()),
                    Block::Row(cells) => Some(
                        cells
                            .iter()
                            .map(|c| c.text.as_str())
                            .collect::<Vec<_>>()
                            .join(" "),
                    ),
                    _ => None,
                })
                .collect();
        place::block_words(texts.iter().map(|t| t.as_deref()))
    }

    /// Where the book is read here: the top of the chapter shown (None on the cover).
    fn place(&self) -> Option<place::Place> {
        let ch = &self.chapters.get(self.at?)?.path;
        let top = self.list.logical_scroll_top().item_ix;
        let words = self.chapter_words();
        let from = words
            .iter()
            .position(|(b, _)| *b >= top)
            .unwrap_or(words.len());
        Some(place::place_in(ch, &words, from))
    }

    /// Goes to the latest place the book was read at elsewhere, if it's newer than the one
    /// seen here.
    fn check_place(&mut self, cx: &mut Context<Self>) {
        let Some((n, p)) = place::latest(&self.path) else {
            return;
        };
        if n <= self.place_seen || self.chapters.is_empty() {
            return;
        }
        self.place_seen = n;
        let Some(i) = self.chapters.iter().position(|c| c.path == p.chapter) else {
            return;
        };
        self.land_end = false;
        self.show(Some(i), cx);
        self.to_place = Some(p);
    }

    /// Scrolls the chapter shown to `p`'s words.
    fn land_place(&mut self, p: &place::Place) {
        if self.at.and_then(|i| self.chapters.get(i)).map(|c| &c.path) != Some(&p.chapter) {
            return;
        }
        let words = self.chapter_words();
        if let Some(i) = place::word_of(&words, p) {
            self.scroll_to_block(words[i].0);
        }
    }

    /// The side panel showing: Find, else Info, else the chapters (when there are any).
    fn side_part(&self) -> Option<crate::split::Part> {
        if self.finding {
            Some(FIND)
        } else if self.info_open && !self.opening && self.error.is_none() {
            Some(INFO)
        } else if self.chapters_open && !self.chapters.is_empty() {
            Some(CHAPTERS)
        } else {
            None
        }
    }

    fn scroll_to_block(&self, b: usize) {
        self.list.scroll_to(ListOffset {
            item_ix: b.min(self.rows().saturating_sub(1)),
            offset_in_item: px(0.),
        });
    }

    /// The rows of a chapter's list: its blocks (or a line saying there are none), and the link
    /// to the next chapter.
    fn rows(&self) -> usize {
        let blocks = match &self.text {
            Some(Ok(d)) => d.ch.blocks.len().max(1),
            _ => 0,
        };
        blocks + usize::from(self.at.is_some_and(|i| i + 1 < self.chapters.len()))
    }

    /// Shows chapter `i` (None: the cover and contents), read in the background.
    fn show(&mut self, i: Option<usize>, cx: &mut Context<Self>) {
        self.at = i;
        if i.is_none() {
            self.land_end = false;
        }
        self.turner = Turner::at(self.clock.elapsed().as_millis() as u64);
        self.text = None;
        self.to_hit = false;
        self.to_anchor = None;
        self.to_place = None;
        self.sel = None;
        self.dragging = None;
        if let Some(i) = i {
            self.chapters_scroll.scroll_to_item(i);
        }
        self.retired.extend(self.pictures.values().cloned());
        self.pictures = Rc::new(HashMap::new());
        self.asked += 1;
        self.list.reset(self.rows());
        self.scroll.set_offset(gpui::point(px(0.), px(0.)));
        cx.notify();
        let Some(ch) = i.and_then(|i| self.chapters.get(i)) else {
            return;
        };
        let (dev, path, size, chapter) = (
            self.dev.clone(),
            self.path.clone(),
            self.size,
            ch.path.clone(),
        );
        let asked = self.asked;
        cx.spawn(async move |this, cx| {
            let got = cx
                .background_executor()
                .spawn(async move {
                    let mut doc = None;
                    let (_, files) = peek::chapter_with(&dev, &path, size, &chapter, |b| {
                        let mut ch = rich::parse(&String::from_utf8_lossy(b));
                        let paths = ch.resolve(&chapter);
                        doc = Some(Doc::new(ch));
                        paths
                    })?;
                    let pictures = files
                        .into_iter()
                        .filter_map(|(p, d)| {
                            let pic = crate::books::picture_of(&p, d, crate::books::PICTURE_PX)?;
                            Some((p, pic))
                        })
                        .collect::<HashMap<_, _>>();
                    Ok::<_, String>((
                        doc.unwrap_or_else(|| Doc::new(Default::default())),
                        pictures,
                    ))
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.asked == asked {
                    let got = got.map(|(doc, pictures)| {
                        this.pictures = Rc::new(pictures);
                        Rc::new(doc)
                    });
                    this.text = Some(got);
                    this.list.reset(this.rows());
                    if std::mem::take(&mut this.land_end) {
                        this.list.scroll_to(ListOffset {
                            item_ix: this.rows().saturating_sub(1),
                            offset_in_item: px(0.),
                        });
                    }
                    if std::mem::take(&mut this.to_hit) {
                        this.scroll_to_hit();
                    }
                    if let Some(id) = this.to_anchor.take() {
                        this.jump(&id);
                    }
                    if let Some(p) = this.to_place.take() {
                        this.land_place(&p);
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// The chapter `by` away from the one shown (from the contents, the first).
    fn go(&mut self, by: isize, cx: &mut Context<Self>) {
        self.land_end = by < 0 && self.at.is_some_and(|i| i > 0);
        let n = self.chapters.len() as isize;
        let to = match self.at {
            Some(i) => i as isize + by,
            None if by > 0 => 0,
            None => return,
        };
        if to < 0 {
            self.show(None, cx);
        } else if to < n {
            self.show(Some(to as usize), cx);
        }
    }

    /// Whether the chapter's list is scrolled to its top, and to its end (both, when it all
    /// fits).
    fn edges(&self) -> (bool, bool) {
        if self.at.is_none() || !matches!(self.text, Some(Ok(_))) {
            return (false, false);
        }
        let max = f32::from(self.list.max_offset_for_scrollbar().y);
        let at = -f32::from(self.list.scroll_px_offset_for_scrollbar().y);
        (at <= 0.5, at >= max - 1.)
    }

    /// Scrolling on past the end (or the start) turns the chapter.
    fn wheel(&mut self, ev: &gpui::ScrollEvent, window: &Window, cx: &mut Context<Self>) {
        let dy = -f32::from(ev.delta.pixel_delta(window.line_height()).y);
        let now = self.clock.elapsed().as_millis() as u64;
        let (top, end) = self.edges();
        let edge = if dy > 0. { end } else { top };
        if let Some(by) = self.turner.push(dy, edge, now) {
            self.go(by, cx);
        }
    }

    /// ←/→, PageDown/Space at the end and PageUp at the start turn the chapter.
    fn key(&mut self, ev: &gpui::KeyDownEvent, cx: &mut Context<Self>) {
        let k = &ev.keystroke;
        if k.modifiers.secondary(cx) || k.modifiers.alt {
            return;
        }
        let (top, end) = self.edges();
        match (k.key.as_str(), k.modifiers.shift) {
            ("escape", _) if self.web_ask.is_some() => {
                self.web_ask = None;
                cx.notify();
            }
            ("escape", _) if self.finding => self.close_find(cx),
            ("enter", shift) if self.finding => self.step(if shift { -1 } else { 1 }, cx),
            ("right", false) if self.at.is_some() => self.go(1, cx),
            ("left", false) if self.at.is_some() => self.go(-1, cx),
            ("pagedown" | "space", false) if end => self.go(1, cx),
            ("pageup" | "space", true) if top => self.go(-1, cx),
            _ => {}
        }
    }

    /// Scrolls the chapter shown to the id `id` (the top when it isn't there).
    fn jump(&mut self, id: &str) {
        let Some(Ok(doc)) = &self.text else {
            return;
        };
        self.scroll_to_block(doc.ch.anchor(id).unwrap_or(0));
    }

    /// Goes where the link `href` (written in the chapter shown) goes.
    fn follow(&mut self, href: &str, cx: &mut Context<Self>) {
        let Some(here) = self.at.and_then(|i| self.chapters.get(i)) else {
            return;
        };
        match rich::link_target(&here.path, href) {
            Link::Fragment(id) => self.jump(&id),
            Link::File { path, fragment } => {
                let Some(i) = rich::chapter_at(&self.chapters, &path) else {
                    return;
                };
                if self.at == Some(i) {
                    self.jump(fragment.as_deref().unwrap_or(""));
                } else {
                    self.land_end = false;
                    self.show(Some(i), cx);
                    self.to_anchor = fragment;
                }
            }
            // Leaving the book for the browser is asked about first.
            Link::Web(url) => self.web_ask = Some(url),
            Link::Nowhere => {}
        }
        cx.notify();
    }

    /// Goes to the match `by` on from the one picked.
    fn step(&mut self, by: isize, cx: &mut Context<Self>) {
        let Some(Ok(f)) = &self.found else {
            return;
        };
        let from = self.hit.as_ref().map(|(p, k)| (p.as_str(), *k));
        if let Some((path, k)) = next_hit(f, from, by) {
            self.pick(path, k, cx);
        }
    }

    /// Search again with the option at `which` (0 case, 1 whole word, 2 regular expression) flipped.
    fn toggle(&mut self, which: usize, cx: &mut Context<Self>) {
        match which {
            0 => self.opts.0 = !self.opts.0,
            1 => self.opts.1 = !self.opts.1,
            _ => self.opts.2 = !self.opts.2,
        }
        let text = self.find.read(cx).text().to_string();
        self.search(text, cx);
    }

    fn set_zoom(&mut self, z: u32, cx: &mut Context<Self>) {
        self.zoom = z.clamp(ZOOMS.0, ZOOMS.1);
        let mut p = crate::settings::prefs(cx);
        p.sizes.insert(ZOOM_KEY.to_string(), self.zoom as f32);
        cx.set_global(p);
        cx.emit(EpubPeekEvent::Prefs);
        // The blocks are measured again at the new size, the page staying where it is.
        let n = self.list.item_count();
        crate::books::resplice(&self.list, n);
        cx.notify();
    }
}

impl gpui::Focusable for EpubPeek {
    fn focus_handle(&self, _: &gpui::App) -> gpui::FocusHandle {
        self.focus.clone()
    }
}

impl Render for EpubPeek {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::books::free_all(&mut self.retired, window, cx);
        // The book was read elsewhere since (opened from here): go on from there.
        if place::latest(&self.path).is_some_and(|(n, _)| n > self.place_seen) && !self.opening {
            let me = cx.entity();
            cx.defer(move |cx| me.update(cx, |this, cx| this.check_place(cx)));
        }
        let t = theme(cx);
        let n = self.chapters.len();
        let base = 15.0 * self.zoom as f32 / 100.0;
        let place = match self.at {
            Some(i) => format!(
                "{}/{n}: {}",
                i + 1,
                self.chapters.get(i).map_or("", |c| c.label.as_str())
            ),
            None if self.opening => "Reading the contents…".to_string(),
            None => format!("{n} chapters"),
        };
        let reset = cx.listener(|this, _, _, cx| this.set_zoom(100, cx));
        // The side panel showing, by its key: its button is marked.
        let showing = self.side_part().map(|p| p.key);
        let ready = !self.opening && self.error.is_none();
        use crate::widgets::group_button;
        // Narrow, the text size goes, so the chapter's name keeps room for its chevron.
        let bar_w = self.bar_w.clone();
        let zoom_shown = bar_w.get() >= ZOOM_FROM;
        let bar = div()
            .relative()
            .flex_none()
            .flex()
            .flex_row()
            .overflow_hidden()
            .items_center()
            .gap_1()
            .px_3()
            .pb_2()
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
            .child(crate::widgets::button_group(
                "epub-panels",
                vec![
                    group_button(
                        Icon::Contents,
                        "Contents",
                        n > 0,
                        cx.listener(|this, _, _, cx| {
                            if this.finding || this.info_open {
                                this.finding = false;
                                this.hit = None;
                                this.info_open = false;
                                this.chapters_open = true;
                            } else {
                                this.chapters_open = !this.chapters_open;
                            }
                            cx.notify();
                        }),
                    )
                    .on(showing == Some(CHAPTERS.key)),
                    group_button(
                        Icon::Search,
                        "Find",
                        ready,
                        cx.listener(|this, _, window, cx| {
                            if this.finding {
                                this.close_find(cx)
                            } else {
                                this.open_find(window, cx)
                            }
                        }),
                    )
                    .on(showing == Some(FIND.key)),
                    group_button(
                        Icon::Info,
                        "Info",
                        ready,
                        cx.listener(|this, _, _, cx| {
                            if this.info_open && !this.finding {
                                this.info_open = false;
                            } else {
                                this.finding = false;
                                this.hit = None;
                                this.info_open = true;
                            }
                            cx.notify();
                        }),
                    )
                    .on(showing == Some(INFO.key)),
                    group_button(
                        Icon::Edit,
                        "Edit the book",
                        true,
                        cx.listener(|this, _, _, cx| {
                            // The book opens where it's read here.
                            if let Some(p) = this.place() {
                                this.place_seen = place::keep(&this.path, p);
                            }
                            cx.emit(EpubPeekEvent::Edit(this.path.clone()))
                        }),
                    ),
                ],
                t,
            ))
            .child(
                div().flex_1().min_w_0().flex().child(
                    // The chapter's name opens the chapters' menu, to go to another.
                    div()
                        .id("epub-place")
                        .relative()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_1()
                        .px_1p5()
                        .py_0p5()
                        .border_b_1()
                        .rounded(crate::theme::size::r6())
                        .text_xs()
                        .text_color(t.muted)
                        .when(n > 0, |d| {
                            d.cursor_pointer()
                                .hover(|s| s.bg(t.hover).text_color(t.text))
                                .tooltip(|_, cx| {
                                    crate::widgets::Tip::view("Go to a chapter".into(), cx)
                                })
                                .on_click(cx.listener(|this, ev: &gpui::ClickEvent, _, cx| {
                                    this.chapter_menu = match this.chapter_menu {
                                        Some(_) => None,
                                        None => {
                                            let item = this.at.map_or(0, |i| i + 1);
                                            this.chapter_menu_scroll.scroll_to_item(item);
                                            Some(crate::widgets::under(
                                                &this.chapter_spot,
                                                ev.position(),
                                            ))
                                        }
                                    };
                                    cx.notify();
                                }))
                        })
                        .child(crate::widgets::track(&self.chapter_spot))
                        .when(n > 0, |d| {
                            d.child(
                                crate::widgets::sized_icon(Icon::Down, 10., t.muted).flex_none(),
                            )
                        })
                        .child(div().min_w_0().truncate().child(place)),
                ),
            )
            .child(crate::widgets::prev_next_stacked(
                "epub-chapters",
                (Icon::Up, Icon::Down),
                ("Previous chapter", "Next chapter"),
                (self.at.is_some(), self.at.map_or(n > 0, |i| i + 1 < n)),
                t,
                cx.listener(|this, _, _, cx| this.go(-1, cx)),
                cx.listener(|this, _, _, cx| this.go(1, cx)),
            ))
            .when(zoom_shown, |d| {
                d.child(crate::widgets::zoom_control(
                    "epub-zoom",
                    format!("{}%", self.zoom),
                    ("Smaller text", "Bigger text"),
                    (self.zoom > ZOOMS.0, self.zoom < ZOOMS.1),
                    t,
                    cx.listener(|this, _, _, cx| {
                        let z = this.zoom.saturating_sub(10);
                        this.set_zoom(z, cx)
                    }),
                    cx.listener(|this, _, _, cx| {
                        let z = this.zoom + 10;
                        this.set_zoom(z, cx)
                    }),
                    |d| {
                        d.tooltip(|_, cx| {
                            crate::widgets::Tip::view(
                                format!("Back to 100% ({})", crate::pane::keys("⌘0", "Ctrl+0"))
                                    .into(),
                                cx,
                            )
                        })
                        .on_click(reset)
                    },
                ))
            });
        let body = div()
            .id("epub-peek")
            .flex_1()
            .min_h_0()
            .px_3()
            .py_2()
            .text_size(px(base))
            .line_height(gpui::relative(1.55));
        // The cover, contents and messages scroll as a page; a chapter is a list of its blocks.
        let page = |d: gpui::Stateful<gpui::Div>| {
            d.overflow_y_scroll()
                .wheel_on_axis()
                .track_scroll(&self.scroll)
                .flex()
                .flex_col()
                .gap_3()
        };
        let body = match (&self.error, self.at, &self.text) {
            (Some(e), _, _) => page(body).child(div().text_color(t.danger).child(e.clone())),
            (None, None, _) => page(body)
                .when_some(self.cover.clone(), |d, c| {
                    d.child(
                        img(c.source())
                            .max_h(px(360.))
                            .w_full()
                            .object_fit(ObjectFit::Contain),
                    )
                })
                .when(!self.title.is_empty(), |d| {
                    d.child(
                        div()
                            .text_size(px(base * 1.3))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(self.title.clone()),
                    )
                })
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .children(self.chapters.iter().enumerate().map(|(i, ch)| {
                            div()
                                .id(("epub-ch", i))
                                .pl(px(12. * ch.depth.saturating_sub(1) as f32 + 8.))
                                .pr_2()
                                .py_0p5()
                                .rounded(crate::theme::size::r6())
                                .truncate()
                                .hover(|s| s.bg(t.hover))
                                .child(if ch.label.is_empty() {
                                    ch.path.clone()
                                } else {
                                    ch.label.clone()
                                })
                                .on_click(cx.listener(move |this, _, _, cx| this.show(Some(i), cx)))
                        })),
                ),
            (None, Some(_), None) => page(body).child(div().text_color(t.muted).child("Reading…")),
            (None, Some(_), Some(Err(e))) => page(body).child(
                div()
                    .text_color(t.danger)
                    .child(format!("Couldn't read the chapter: {e}")),
            ),
            (None, Some(i), Some(Ok(doc))) => {
                let marks = self.marks(doc);
                let next: Option<SharedString> = self
                    .chapters
                    .get(i + 1)
                    .map(|c| format!("Next: {}", c.label).into());
                let view = cx.entity();
                // The picked match, counted through the chapter's matches.
                let current = self
                    .hit
                    .as_ref()
                    .filter(|(p, _)| self.chapters.get(i).is_some_and(|c| c.path == *p))
                    .map(|(_, k)| *k);
                self.spots.borrow_mut().clear();
                let draw = Draw {
                    doc: doc.clone(),
                    pictures: self.pictures.clone(),
                    marks,
                    current,
                    sel: self.sel,
                    spots: self.spots.clone(),
                    base,
                    t,
                };
                // Only the blocks in view (and some around them) are built and laid out.
                body.child(crate::scrollbar::list(
                    "epub-blocks",
                    list(self.list.clone(), move |ix, _, _| {
                        let row = div().pb_3();
                        if ix >= draw.doc.ch.blocks.len() {
                            if draw.doc.ch.blocks.is_empty() && ix == 0 {
                                return row
                                    .child(
                                        div()
                                            .text_color(draw.t.muted)
                                            .child("No text in this chapter."),
                                    )
                                    .into_any_element();
                            }
                            let view = view.clone();
                            return row
                                .child(
                                    div()
                                        .id("epub-on")
                                        .mt_4()
                                        .py_2()
                                        .text_color(draw.t.accent)
                                        .cursor_pointer()
                                        .child(next.clone().unwrap_or_default())
                                        .on_click(move |_, _, cx| {
                                            view.update(cx, |this, cx| this.go(1, cx))
                                        }),
                                )
                                .into_any_element();
                        }
                        row.child(draw.block(ix)).into_any_element()
                    })
                    .size_full(),
                    &self.list,
                ))
            }
        };
        // The page's bar; a chapter's list has its own, and this one never shows beside it.
        let body = crate::scrollbar::div_with(body, &self.scroll);
        let side = self.side_part().map(|part| {
            let el = if part.key == FIND.key {
                self.find_panel(t, window, cx).into_any_element()
            } else if part.key == INFO.key {
                self.info_panel(t).into_any_element()
            } else {
                self.chapters_panel(t, cx).into_any_element()
            };
            (part, el)
        });
        let part = side.as_ref().map_or(FIND, |s| s.0);
        let side = side.map(|(part, el)| {
            crate::split::column(&part, if self.finding { 260. } else { 220. }, el, cx)
        });
        div()
            .track_focus(&self.focus)
            .key_context(CONTEXT)
            .on_action(cx.listener(|this, _: &Find, window, cx| this.open_find(window, cx)))
            .on_action(cx.listener(|this, _: &CopyText, _, cx| this.copy(cx)))
            .on_action(cx.listener(|this, _: &SelectAllText, _, cx| this.select_all(cx)))
            .on_action(cx.listener(|this, _: &Bigger, _, cx| {
                let z = this.zoom + 10;
                this.set_zoom(z, cx)
            }))
            .on_action(cx.listener(|this, _: &Smaller, _, cx| {
                let z = this.zoom.saturating_sub(10);
                this.set_zoom(z, cx)
            }))
            .on_action(cx.listener(|this, _: &NormalSize, _, cx| this.set_zoom(100, cx)))
            .on_key_down(cx.listener(|this, ev: &gpui::KeyDownEvent, window, cx| {
                if this.focus.is_focused(window) {
                    this.key(ev, cx);
                }
            }))
            .on_scroll(
                cx.listener(|this, ev: &gpui::ScrollEvent, window, cx| this.wheel(ev, window, cx)),
            )
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(bar)
            .children(self.web_ask.clone().map(|url| {
                // Asked under the bar, before the browser opens.
                div()
                    .flex_none()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .py_1p5()
                    .border_b_1()
                    .border_color(t.line)
                    .bg(t.hover)
                    .text_sm()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(format!("Open {url} in the browser?")),
                    )
                    .child(crate::widgets::word_button(
                        "epub-web-cancel",
                        None,
                        "Cancel",
                        false,
                        t,
                        cx.listener(|this, _, _, cx| {
                            this.web_ask = None;
                            cx.notify();
                        }),
                    ))
                    .child(crate::widgets::word_button(
                        "epub-web-open",
                        Some(Icon::OpenOut),
                        "Open",
                        true,
                        t,
                        cx.listener(|this, _, _, cx| {
                            if let Some(url) = this.web_ask.take() {
                                cx.open_url(&url);
                            }
                            cx.notify();
                        }),
                    ))
            }))
            .children(self.chapter_menu_view(t, cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_row()
                    .on_drag_move(crate::split::follow(part))
                    .on_drop(crate::split::done)
                    .children(side)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .when(self.over_link, |d| d.cursor_pointer())
                            // The page takes the focus, for ⌘F and ⌘C; the Find box keeps its own.
                            .on_mouse_down(
                                gpui::MouseButton::Left,
                                cx.listener(|this, ev: &gpui::MouseDownEvent, window, cx| {
                                    window.focus(&this.focus, cx);
                                    this.press(ev.position, ev.click_count, cx)
                                }),
                            )
                            .on_mouse_move(cx.listener(|this, ev: &gpui::MouseMoveEvent, _, cx| {
                                this.moved(ev.position, cx)
                            }))
                            .on_mouse_up(
                                gpui::MouseButton::Left,
                                cx.listener(|this, ev: &gpui::MouseUpEvent, _, cx| {
                                    this.release(ev.position, cx)
                                }),
                            )
                            .on_mouse_up_out(
                                gpui::MouseButton::Left,
                                cx.listener(|this, ev: &gpui::MouseUpEvent, _, cx| {
                                    this.release(ev.position, cx)
                                }),
                            )
                            .child(body),
                    ),
            )
    }
}

/// How far (px) the mouse may move between going down and up for a click on a link.
const CLICK_SLOP: f64 = 4.0;

/// Whether the mouse, down at `down` and up at `up`, clicked rather than dragged.
fn still_click(down: Point<Pixels>, up: Point<Pixels>) -> bool {
    (up - down).magnitude() <= CLICK_SLOP
}

/// The chapters' list, down the left.
const CHAPTERS: crate::split::Part = crate::split::Part {
    key: "epub-chapters",
    from: crate::split::From::Left,
    min: 140.,
    rest: 280.,
};

/// Find in the book, down the left of its page.
/// The Info panel's width, as its right edge was dragged.
const INFO: crate::split::Part = crate::split::Part {
    key: "epub-info",
    from: crate::split::From::Left,
    min: 160.,
    rest: 280.,
};

const FIND: crate::split::Part = crate::split::Part {
    key: "epub-find",
    from: crate::split::From::Left,
    min: 180.,
    rest: 280.,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_wheel_turns_the_chapter_after_a_pause_and_a_push_at_its_edge() {
        let mut t = Turner::at(0);
        assert_eq!(t.push(60., false, 1000), None, "not at the end");
        // A fling that reaches the end stops there, however far it goes on.
        assert_eq!(t.push(60., true, 1020), None);
        assert_eq!(t.push(600., true, 1040), None);
        // A mouse's wheel, a notch at a time after a pause: two notches turn it.
        assert_eq!(t.push(60., true, 1400), None);
        assert_eq!(t.push(60., true, 1700), Some(1));
        // The new chapter: the wheel going on doesn't turn it again till it pauses.
        assert_eq!(t.push(60., true, 1720), None);
        assert_eq!(t.push(60., true, 1740), None);
        assert_eq!(t.push(60., true, 1760), None);
        // Back the other way: the start's edge, counted the same.
        assert_eq!(t.push(-60., true, 2000), None, "the way changed");
        assert_eq!(t.push(-60., true, 2200), None);
        assert_eq!(t.push(-60., true, 2300), Some(-1));
        // A long pause between notches starts the count again.
        assert_eq!(t.push(60., true, 3000), None);
        assert_eq!(t.push(60., true, 3200), None);
        assert_eq!(t.push(60., true, 3200 + PAUSE + 1), None);
        assert_eq!(t.push(60., true, 3200 + PAUSE + 200), Some(1));
    }

    fn doc(html: &str) -> Doc {
        Doc::new(rich::parse(html))
    }

    fn q(find: &str, case: bool) -> Query {
        query_of(find.to_string(), (case, false, false))
    }

    #[test]
    fn marks_count_the_matches_before_each_unit() {
        let d = doc("<p>a cat and a Cat</p><img src=\"c.png\"/><h2>no</h2><p>cat</p>");
        let query = q("cat", false);
        let m = Marks::of(&d, |t| match_ranges(&query, None, t));
        assert_eq!(m.per_unit[0], vec![(2, 5), (12, 15)]);
        assert_eq!(m.before, vec![0, 2, 2]);
        assert_eq!(m.unit_of(0), Some(0));
        assert_eq!(m.unit_of(1), Some(0));
        assert_eq!(m.unit_of(2), Some(2));
        assert_eq!(m.unit_of(3), None);
        let query = q("cat", true);
        let m = Marks::of(&d, |t| match_ranges(&query, None, t));
        assert_eq!(m.unit_of(1), Some(2));
        assert_eq!(Marks::default().unit_of(0), None);
        // A picture isn't a unit: the third block is the heading, the fourth unit's block.
        assert_eq!(d.units, vec![(0, 0), (2, 0), (3, 0)]);
    }

    #[test]
    fn a_selection_covers_parts_of_units_and_copies_as_text() {
        let d = doc("<p>One two</p><p>Three</p><table><tr><td>a</td><td>b</td></tr></table>");
        assert_eq!(d.units.len(), 4);
        let s = Sel {
            anchor: (0, 4),
            focus: (1, 2),
        };
        assert_eq!(s.range(0, 7), Some(4..7));
        assert_eq!(s.range(1, 5), Some(0..2));
        assert_eq!(s.range(2, 1), None);
        assert_eq!(d.selected(s), "two\nTh");
        // The other way round, and the whole of it.
        let back = Sel {
            anchor: (1, 2),
            focus: (0, 4),
        };
        assert_eq!(d.selected(back), "two\nTh");
        let all = Sel {
            anchor: (0, 0),
            focus: d.end().unwrap(),
        };
        assert_eq!(d.selected(all), "One two\nThree\na\tb");
        assert!(
            Sel {
                anchor: (1, 1),
                focus: (1, 1)
            }
            .is_empty()
        );
    }

    #[test]
    fn a_click_that_slips_a_little_is_still_a_click() {
        let at = |x: f32, y: f32| gpui::point(px(x), px(y));
        assert!(still_click(at(10., 10.), at(10., 10.)));
        assert!(still_click(at(10., 10.), at(12., 13.)));
        assert!(!still_click(at(10., 10.), at(20., 10.)));
    }

    #[test]
    fn a_link_is_found_by_the_byte_pointed_at() {
        let d = doc("<p>See <a href=\"b.xhtml#x\">here</a> now</p>");
        let p = d.para(0).unwrap();
        assert_eq!(link_at(p, 5), Some("b.xhtml#x"));
        assert_eq!(link_at(p, 2), None);
        assert_eq!(link_at(p, 9), None);
    }

    #[test]
    fn the_count_and_the_steps_run_across_chapters() {
        use ferry_core::books::epub::Hit;
        let hit = |p: &str, n: usize| Hit {
            path: p.into(),
            label: String::new(),
            count: n,
            snippets: vec![],
        };
        let f = Found {
            total: 5,
            hits: vec![hit("a", 2), hit("b", 3)],
            ..Default::default()
        };
        assert_eq!(count_label(Some(2), 17), "3 of 17");
        assert_eq!(count_label(None, 1), "1 match");
        assert_eq!(count_label(None, 4), "4 matches");
        assert_eq!(next_hit(&f, None, 1), Some(("a".into(), 0)));
        assert_eq!(next_hit(&f, None, -1), Some(("b".into(), 2)));
        assert_eq!(next_hit(&f, Some(("a", 1)), 1), Some(("b".into(), 0)));
        assert_eq!(next_hit(&f, Some(("b", 0)), -1), Some(("a".into(), 1)));
        assert_eq!(next_hit(&f, Some(("b", 2)), 1), Some(("a".into(), 0)));
        assert_eq!(next_hit(&Found::default(), None, 1), None);
    }

    #[test]
    fn show_more_adds_hundreds() {
        assert_eq!(shown(0, 250), 100);
        assert_eq!(shown(100, 250), 200);
        assert_eq!(shown(200, 250), 250);
        assert_eq!(shown(0, 30), 30);
        assert_eq!(extra_for(99), 0);
        assert_eq!(extra_for(100), 100);
        assert!(extra_for(150) + SHOWN > 150);
    }
}
