//! A Word document shown as Word lays it out: pages of the document's size on a grey desk, with
//! its margins, fonts, spacing, indents, tabs and colours, scaled to fit the preview (never above
//! 100%, and the text never below 75%, so a narrow preview stays readable).
//!
//! The document is laid out here, not by GPUI's flex boxes: every paragraph is shaped once in its
//! fonts (`Shaped`), and for the width shown its lines are wrapped and placed on pages, a new page
//! starting where the next line, picture or table row doesn't fit (`Layout`). Each page is then
//! painted line by line, so a page's height is known before it's drawn and nothing moves as the
//! document opens.
//!
//! Its text can be selected with the mouse and copied (⌘C, ⌘A), across paragraphs, tables and
//! pages: every run of text between pictures is a unit, numbered in reading order, and where each
//! line was painted is kept for the mouse.

use super::{Body, OfficeView};
use crate::books::{PICTURE_PX, Picture, glyph_starts, picture_of_format, runs_in, wrap_indented};
use crate::theme::Theme;
use ferry_core::books::epub::{Book, Query, match_ranges};
use ferry_core::preview::office::{Align, Block, Doc, Line, Para, Pic, Run, Table};
use ferry_core::preview::pdf::pdfium::openable;
use gpui::{
    AnyElement, App, Bounds, Context, Font, FontStyle, FontWeight, ImageFormat, ListAlignment,
    ListOffset, ListState, Pixels, Point, ShapedLine, SharedString, StrikethroughStyle, TextRun,
    UnderlineStyle, Window, canvas, div, fill, img, list, point, prelude::*, px, rgb, rgba, size,
};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;

/// Pixels in a point, at 100%.
const PX_PT: f32 = 4.0 / 3.0;
/// The smallest the text is drawn, against the page's own size.
const TEXT_MIN: f32 = 0.75;
/// The desk around the pages.
const GAP: f32 = 16.0;
/// What's left above a line scrolled to.
const ABOVE: f32 = 96.0;
/// Word's single spacing, against the font's size.
const SINGLE: f32 = 1.2;
/// Word's tab stops, every half inch, and the space either side of a table cell's text.
const TAB_PT: f32 = 36.0;
const CELL_PAD_PT: f32 = 5.4;

/// The page and what's on it: they stay as Word draws them in either mode.
const PAPER: u32 = 0xffffff;
const INK: u32 = 0x1a1a1a;
const LINK: u32 = 0x0563c1;
const EDGE: u32 = 0x00000026;
const RULE: u32 = 0xa6a6a6;
const CHOSEN: u32 = 0x3390ff4d;

thread_local! {
    /// The last width a document was shown at, so the next one opens laid out for it.
    static LAST_WIDTH: Cell<f32> = const { Cell::new(0.) };
    /// The fonts on this computer, by their name in lower case.
    static INSTALLED: RefCell<Option<Rc<HashMap<String, String>>>> = const { RefCell::new(None) };
}

/// A place in the text: a unit and a byte in it.
type At = (usize, usize);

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

/// How a run of text looks.
#[derive(Clone, Debug, PartialEq)]
struct Look {
    font: Option<String>,
    /// In points.
    size: f32,
    bold: bool,
    italic: bool,
    underline: bool,
    strike: bool,
    color: u32,
}

impl Look {
    fn of(r: &Run, base: f32) -> Look {
        let link = r.link.is_some();
        Look {
            font: r.font.clone(),
            size: r.size.unwrap_or(base).clamp(1.0, 400.0),
            bold: r.bold,
            italic: r.italic,
            underline: r.underline || link,
            strike: r.strike,
            color: if link { LINK } else { r.color.unwrap_or(INK) },
        }
    }
}

/// A run of text between pictures, as copied: what comes before it (a new line, or a tab between
/// a row's cells), a list item's marker, where its links go, and how each part looks.
struct Unit {
    text: String,
    join: &'static str,
    marker: Option<String>,
    links: Vec<(Range<usize>, String)>,
    looks: Vec<(Range<usize>, Look)>,
}

/// Where a line was painted, for the mouse: its box, its unit, and each piece's left edge (in the
/// window), first byte and shaped text.
struct LineSpot {
    bounds: Bounds<Pixels>,
    unit: usize,
    end: usize,
    pieces: Vec<(Pixels, usize, ShapedLine)>,
}

type Spots = Rc<RefCell<Vec<LineSpot>>>;

/// The document's pictures, decoded and scaled to at most `PICTURE_PX` on their longer side (so
/// they're pixels the preview owns and frees from the atlas, not GPUI's cached decodes). Slow: on a
/// background thread.
pub(super) fn pictures(doc: &Doc) -> Vec<Option<Picture>> {
    doc.pictures
        .iter()
        .map(|p| {
            let format = match p.ext {
                "png" => ImageFormat::Png,
                "gif" => ImageFormat::Gif,
                "webp" => ImageFormat::Webp,
                "bmp" => ImageFormat::Bmp,
                "tiff" => ImageFormat::Tiff,
                "svg" => ImageFormat::Svg,
                _ => ImageFormat::Jpeg,
            };
            picture_of_format(format, p.bytes.clone(), PICTURE_PX)
        })
        .collect()
}

pub(super) struct DocView {
    doc: Rc<Doc>,
    pub(super) images: Vec<Option<Picture>>,
    list: ListState,
    units: Rc<Vec<Unit>>,
    /// Every unit shaped at 100%, once.
    shapes: Option<Rc<Vec<Shaped>>>,
    layout: Option<Rc<Layout>>,
    sel: Option<Sel>,
    /// The place to scroll to once the pages are laid out.
    go: Option<At>,
    /// While the mouse is down: the link it went down on, if any.
    dragging: Option<Option<String>>,
    pressed: Option<Point<Pixels>>,
    over_link: bool,
    spots: Spots,
    /// The width the pages are laid out in.
    width: Rc<Cell<f32>>,
}

impl DocView {
    pub(super) fn new(doc: Doc, images: Vec<Option<Picture>>) -> Self {
        let mut w = Walk {
            out: vec![],
            next: "",
            gap: "\n",
            base: doc.base.max(1.0),
        };
        for b in &doc.blocks {
            w.block(b);
        }
        DocView {
            list: ListState::new(0, ListAlignment::Top, px(800.)),
            doc: Rc::new(doc),
            images,
            units: Rc::new(w.out),
            shapes: None,
            layout: None,
            sel: None,
            go: None,
            dragging: None,
            pressed: None,
            over_link: false,
            spots: Rc::default(),
            width: Rc::new(Cell::new(LAST_WIDTH.with(Cell::get))),
        }
    }

    /// The text selected, paragraphs on lines and a row's cells apart with tabs.
    pub(super) fn selected_text(&self) -> String {
        let Some(sel) = self.sel.filter(|s| !s.is_empty()) else {
            return String::new();
        };
        let (a, b) = sel.ordered();
        let mut out = String::new();
        for u in a.0..=b.0.min(self.units.len().saturating_sub(1)) {
            let unit = &self.units[u];
            let from = if u == a.0 {
                a.1.min(unit.text.len())
            } else {
                0
            };
            let to = if u == b.0 {
                b.1.min(unit.text.len())
            } else {
                unit.text.len()
            };
            if u > a.0 {
                out.push_str(unit.join);
            }
            if let Some(m) = unit.marker.as_ref().filter(|_| from == 0) {
                out.push_str(m);
                out.push(' ');
            }
            out.push_str(unit.text.get(from..to).unwrap_or(""));
        }
        out
    }

    /// Selects the match Find in folder found, and has it scrolled to.
    pub(super) fn show_match(&mut self, look: &crate::find_in::Look) {
        let q = Query {
            find: look.text.clone(),
            replace: String::new(),
            match_case: look.opts.case,
            whole_word: look.opts.word,
            regex: look.opts.regex,
            preserve_case: false,
        };
        let Ok(re) = Book::regex(&q) else {
            return;
        };
        let found = self.units.iter().enumerate().flat_map(|(u, unit)| {
            let all = match_ranges(&q, re.as_ref(), &unit.text);
            all.into_iter().map(move |(a, b)| (u, a, b))
        });
        // The last one, should fewer be found here.
        let Some((u, a, b)) = found.take(look.nth + 1).last() else {
            return;
        };
        self.sel = Some(Sel {
            anchor: (u, a),
            focus: (u, b),
        });
        self.go = Some((u, a));
    }

    /// Scrolls to the line `go` is on, a little below the top.
    fn go_there(&mut self) {
        let Some(lay) = &self.layout else { return };
        let Some((u, i)) = self.go.take() else { return };
        let on = |l: &LineLay| l.unit == u && l.range.start <= i && i < l.range.end;
        let at = lay.pages.iter().enumerate().find_map(|(n, p)| {
            let line = p.lines.iter().find(|l| on(l))?;
            Some((n, line.top))
        });
        if let Some((n, top)) = at {
            self.list.scroll_to(ListOffset {
                item_ix: n,
                offset_in_item: px((top - ABOVE).max(0.)),
            });
        }
    }

    pub(super) fn select_all(&mut self) {
        self.sel = self.units.last().map(|last| Sel {
            anchor: (0, 0),
            focus: (self.units.len() - 1, last.text.len()),
        });
    }

    /// Lays the pages out for the width they're shown at, when it has changed, keeping the place
    /// being read.
    fn lay_out(&mut self, window: &mut Window) {
        let width = self.width.get();
        if width < 1. || self.layout.as_ref().is_some_and(|l| l.width == width) {
            return;
        }
        let mut fonts = Fonts::new(window);
        let units = self.units.clone();
        let shapes = self
            .shapes
            .get_or_insert_with(|| {
                Rc::new(units.iter().map(|u| shape(u, &mut fonts, window)).collect())
            })
            .clone();
        let s = Scale::of(width, self.doc.page.width);
        let lay = Layout::new(&self.doc, &units, &shapes, s, width);
        let n = lay.pages.len();
        let at = self.list.logical_scroll_top();
        let was = self.layout.as_ref().map(|l| l.page_h + GAP);
        self.list.reset(n);
        if let Some(was) = was.filter(|w| *w > 0.) {
            self.list.scroll_to(ListOffset {
                item_ix: at.item_ix.min(n.saturating_sub(1)),
                offset_in_item: at.offset_in_item * ((lay.page_h + GAP) / was),
            });
        }
        self.layout = Some(Rc::new(lay));
    }

    /// The place in the text at `pos`: on a line, or (`near`) on the closest one. True when it's
    /// on a character.
    fn at_point(&self, pos: Point<Pixels>, near: bool) -> Option<(At, bool)> {
        let spots = self.spots.borrow();
        let mut best: Option<(f32, usize)> = None;
        for (k, s) in spots.iter().enumerate() {
            let b = s.bounds;
            let off = |v: Pixels, lo: Pixels, hi: Pixels| {
                f32::from(if v < lo {
                    lo - v
                } else if v > hi {
                    v - hi
                } else {
                    px(0.)
                })
            };
            let d = off(pos.y, b.top(), b.bottom()) * 4. + off(pos.x, b.left(), b.right());
            if best.is_none_or(|(bd, _)| d < bd) {
                best = Some((d, k));
            }
            if d == 0. {
                break;
            }
        }
        let (d, k) = best?;
        if d > 0. && !near {
            return None;
        }
        let s = &spots[k];
        let mut at = (s.end, false);
        for (x, start, line) in &s.pieces {
            if pos.x < *x {
                at = (*start, false);
                break;
            }
            let rel = pos.x - *x;
            if rel <= line.width {
                at = match line.index_for_x(rel) {
                    Some(j) => (start + j, true),
                    None => (start + line.closest_index_for_x(rel), false),
                };
                break;
            }
        }
        Some(((s.unit, at.0), at.1 && d == 0.))
    }

    fn link_at(&self, (u, i): At) -> Option<String> {
        self.units
            .get(u)?
            .links
            .iter()
            .find(|(r, _)| r.contains(&i))
            .map(|l| l.1.clone())
    }

    fn press(&mut self, pos: Point<Pixels>) {
        let hit = self.at_point(pos, false);
        self.sel = hit.map(|(a, _)| Sel {
            anchor: a,
            focus: a,
        });
        let link = hit.filter(|h| h.1).and_then(|(a, _)| self.link_at(a));
        self.dragging = hit.map(|_| link);
        self.pressed = Some(pos);
    }

    /// Whether anything changed to draw.
    fn moved(&mut self, pos: Point<Pixels>) -> bool {
        if self.dragging.is_some() {
            let at = self.at_point(pos, true).map(|h| h.0);
            if let (Some(sel), Some(at)) = (self.sel.as_mut(), at)
                && sel.focus != at
            {
                sel.focus = at;
                return true;
            }
            return false;
        }
        let over = self
            .at_point(pos, false)
            .is_some_and(|(a, exact)| exact && self.link_at(a).is_some());
        let changed = over != self.over_link;
        self.over_link = over;
        changed
    }

    /// A click on a link (even one that slipped a pixel or two) opens it in the browser.
    fn release(&mut self, pos: Point<Pixels>, cx: &App) {
        let Some(link) = self.dragging.take() else {
            return;
        };
        let still = self.pressed.take().is_some_and(|p| {
            let d = p - pos;
            f32::from(d.x).abs() < 4. && f32::from(d.y).abs() < 4.
        });
        if let Some(url) = link.filter(|u| still && openable(u)) {
            self.sel = None;
            cx.open_url(&url);
        } else if self.sel.is_some_and(|s| s.is_empty()) {
            self.sel = None;
        }
    }
}

/// Numbers the units in reading order, as they're laid out.
struct Walk {
    out: Vec<Unit>,
    /// What comes before the next unit, and between paragraphs here.
    next: &'static str,
    gap: &'static str,
    base: f32,
}

impl Walk {
    fn block(&mut self, b: &Block) {
        match b {
            Block::Para(p) => {
                let mut marker = p
                    .list
                    .as_ref()
                    .map(|l| l.marker.clone())
                    .filter(|m| !m.is_empty());
                for piece in pieces(p, self.base) {
                    if let Piece::Text { text, looks, links } = piece {
                        self.out.push(Unit {
                            text,
                            join: self.next,
                            marker: marker.take(),
                            links,
                            looks,
                        });
                        self.next = self.gap;
                    }
                }
            }
            Block::Table(t) => {
                let gap = std::mem::replace(&mut self.gap, " ");
                for row in &t.rows {
                    self.next = "\n";
                    for (c, cell) in row.iter().enumerate() {
                        if c > 0 {
                            self.next = "\t";
                        }
                        for b in &cell.blocks {
                            self.block(b);
                        }
                    }
                }
                self.gap = gap;
                self.next = gap;
            }
            Block::PageBreak => {}
        }
    }
}

/// A paragraph's text runs between its pictures, and the pictures.
enum Piece<'a> {
    Text {
        text: String,
        looks: Vec<(Range<usize>, Look)>,
        links: Vec<(Range<usize>, String)>,
    },
    Pic(&'a Pic),
}

fn pieces(p: &Para, base: f32) -> Vec<Piece<'_>> {
    let mut out = vec![];
    let mut text = String::new();
    let mut looks = vec![];
    let mut links = vec![];
    let flush = |text: &mut String, looks: &mut Vec<_>, links: &mut Vec<_>, out: &mut Vec<_>| {
        if !text.is_empty() {
            out.push(Piece::Text {
                text: std::mem::take(text),
                looks: std::mem::take(looks),
                links: std::mem::take(links),
            });
        }
    };
    for r in &p.runs {
        if let Some(pic) = &r.pic {
            flush(&mut text, &mut looks, &mut links, &mut out);
            out.push(Piece::Pic(pic));
            continue;
        }
        if r.text.is_empty() {
            continue;
        }
        let start = text.len();
        text.push_str(&r.text);
        let range = start..text.len();
        looks.push((range.clone(), Look::of(r, base)));
        if let Some(url) = &r.link {
            links.push((range, url.clone()));
        }
    }
    flush(&mut text, &mut looks, &mut links, &mut out);
    out
}

// ---- Fonts. ----

/// The installed font to draw `name` with: itself, else one made to replace it or one of its
/// kind (serif, sans serif, monospaced). Word's own default where a document names none is Times
/// New Roman. `has` gives an installed font's name as it's spelled there.
fn pick(name: Option<&str>, has: &dyn Fn(&str) -> Option<String>) -> Option<String> {
    let name = name.unwrap_or("Times New Roman");
    if let Some(f) = has(name) {
        return Some(f);
    }
    let l = name.to_lowercase();
    // Fonts with the same widths, so lines break where Word's do.
    let same: &[&str] = match l.as_str() {
        "calibri" | "calibri light" => &["Carlito"],
        "cambria" => &["Caladea"],
        "arial" => &["Arimo", "Liberation Sans", "Helvetica"],
        "times new roman" => &["Tinos", "Liberation Serif", "Times"],
        "courier new" => &["Cousine", "Liberation Mono", "Courier"],
        _ => &[],
    };
    let has_any = |keys: &[&str]| keys.iter().any(|k| l.contains(k));
    let kind: &[&str] = if has_any(&["mono", "courier", "consolas", "code", "menlo"]) {
        &[
            "Courier New",
            "Menlo",
            "Consolas",
            "Liberation Mono",
            "DejaVu Sans Mono",
        ]
    } else if !l.contains("sans")
        && has_any(&[
            "times",
            "roman",
            "serif",
            "georgia",
            "garamond",
            "cambria",
            "book",
            "palatino",
            "century",
            "minion",
            "baskerville",
            "bodoni",
            "caslon",
            "didot",
            "constantia",
        ])
    {
        &[
            "Times New Roman",
            "Times",
            "Georgia",
            "Liberation Serif",
            "DejaVu Serif",
            "Noto Serif",
        ]
    } else {
        &[
            "Helvetica Neue",
            "Helvetica",
            "Arial",
            "Segoe UI",
            "Liberation Sans",
            "DejaVu Sans",
            "Noto Sans",
        ]
    };
    same.iter().chain(kind).find_map(|f| has(f))
}

/// The fonts a document's runs are drawn in, each looked up once.
struct Fonts {
    installed: Rc<HashMap<String, String>>,
    ui: SharedString,
    chosen: HashMap<Option<String>, SharedString>,
}

impl Fonts {
    fn new(window: &Window) -> Fonts {
        let installed = INSTALLED.with(|i| {
            i.borrow_mut()
                .get_or_insert_with(|| {
                    Rc::new(
                        window
                            .text_system()
                            .all_font_names()
                            .into_iter()
                            .map(|n| (n.to_lowercase(), n))
                            .collect(),
                    )
                })
                .clone()
        });
        Fonts {
            installed,
            ui: window.text_style().font_family,
            chosen: HashMap::new(),
        }
    }

    fn font(&mut self, l: &Look) -> Font {
        let family = match self.chosen.get(&l.font) {
            Some(f) => f.clone(),
            None => {
                let installed = &self.installed;
                let has = |n: &str| installed.get(&n.to_lowercase()).cloned();
                let f: SharedString = pick(l.font.as_deref(), &has)
                    .map(SharedString::from)
                    .unwrap_or_else(|| self.ui.clone());
                self.chosen.insert(l.font.clone(), f.clone());
                f
            }
        };
        Font {
            weight: if l.bold {
                FontWeight::BOLD
            } else {
                FontWeight::NORMAL
            },
            style: if l.italic {
                FontStyle::Italic
            } else {
                FontStyle::Normal
            },
            ..gpui::font(family)
        }
    }
}

// ---- Shaping, once. ----

/// Part of a unit in one size: its runs, and its font's height above and below the line, in
/// pixels at 100%.
struct Span {
    range: Range<usize>,
    /// In points.
    size: f32,
    runs: Vec<TextRun>,
    ascent: f32,
    descent: f32,
}

/// A unit shaped as one line at 100%: its spans and where each byte starts along it.
struct Shaped {
    spans: Vec<Span>,
    xs: Vec<f32>,
}

fn shape(unit: &Unit, fonts: &mut Fonts, window: &Window) -> Shaped {
    let text = &unit.text;
    let mut spans = vec![];
    let mut xs = vec![0f32; text.len() + 1];
    let looks = &unit.looks;
    let mut i = 0;
    while i < looks.len() {
        let size = looks[i].1.size;
        let mut j = i;
        while j + 1 < looks.len() && looks[j + 1].1.size == size {
            j += 1;
        }
        let range = looks[i].0.start..looks[j].0.end;
        let runs: Vec<TextRun> = looks[i..=j]
            .iter()
            .map(|(r, l)| {
                let color = rgb(l.color).into();
                TextRun {
                    len: r.len(),
                    font: fonts.font(l),
                    color,
                    background_color: None,
                    underline: l.underline.then_some(UnderlineStyle {
                        thickness: px(1.),
                        color: None,
                        wavy: false,
                    }),
                    strikethrough: l.strike.then_some(StrikethroughStyle {
                        thickness: px(1.),
                        color: None,
                    }),
                }
            })
            .collect();
        // Shaped as one line: line breaks and tabs are spaces there (same length).
        let flat: String = text[range.clone()]
            .chars()
            .map(|c| {
                if matches!(c, '\n' | '\t' | '\r') {
                    ' '
                } else {
                    c
                }
            })
            .collect();
        let line = window
            .text_system()
            .shape_line(flat.into(), px(size * PX_PT), &runs, None);
        let glyphs = glyph_starts(&line);
        let full = f32::from(line.width);
        let off = xs[range.start];
        for b in range.clone() {
            let k = glyphs.partition_point(|g| g.0 < b - range.start);
            xs[b] = off + glyphs.get(k).map_or(full, |g| g.1);
        }
        xs[range.end] = off + full;
        spans.push(Span {
            range,
            size,
            runs,
            ascent: f32::from(line.ascent),
            descent: f32::from(line.descent),
        });
        i = j + 1;
    }
    Shaped { spans, xs }
}

/// Moves what follows each tab to the next tab stop: `xs` are where bytes start along the line,
/// which starts `origin` from the stops' left edge, every `tab`.
fn expand_tabs(text: &str, xs: &mut [f32], origin: f32, tab: f32) {
    let mut delta = 0.;
    let bytes = text.as_bytes();
    for b in 0..xs.len() {
        xs[b] += delta;
        if bytes.get(b) == Some(&b'\t') && b + 1 < xs.len() {
            let at = origin + xs[b];
            let stop = ((at / tab).floor() + 1.) * tab;
            delta += stop - origin - (xs[b + 1] + delta);
        }
    }
}

// ---- Layout, for a width. ----

/// How big things are drawn: `page` for the page's size, margins and indents, `text` for the
/// text and the space around it.
#[derive(Clone, Copy)]
struct Scale {
    page: f32,
    text: f32,
}

impl Scale {
    fn of(width: f32, page_pt: f32) -> Scale {
        let fit = ((width - 2. * GAP) / (page_pt * PX_PT)).clamp(0.2, 1.0);
        Scale {
            page: fit,
            text: fit.max(TEXT_MIN),
        }
    }
}

/// A line of a unit, in pixels from its page's corner: its box (`x0`, `top`, `w`, `height`),
/// its baseline below the top, and its pieces, each `x` from `x0`.
struct LineLay {
    top: f32,
    x0: f32,
    w: f32,
    height: f32,
    baseline: f32,
    unit: usize,
    range: Range<usize>,
    pieces: Vec<PieceLay>,
}

/// Part of a line drawn as one: in one span, between tabs (and spaces, where it's justified).
#[derive(Debug, PartialEq)]
struct PieceLay {
    x: f32,
    range: Range<usize>,
    span: usize,
}

/// A list item's marker, on its first line's baseline.
struct MarkLay {
    x: f32,
    baseline: f32,
    text: SharedString,
    size: f32,
    run: TextRun,
}

#[derive(Default)]
struct PageLay {
    lines: Vec<LineLay>,
    marks: Vec<MarkLay>,
    /// A picture's box, and which.
    pics: Vec<([f32; 4], usize)>,
    /// Table borders: boxes to fill.
    rules: Vec<[f32; 4]>,
}

impl PageLay {
    /// Everything here, `dy` lower, onto `into`.
    fn shift_into(self, dy: f32, into: &mut PageLay) {
        into.lines.extend(self.lines.into_iter().map(|mut l| {
            l.top += dy;
            l
        }));
        into.marks.extend(self.marks.into_iter().map(|mut m| {
            m.baseline += dy;
            m
        }));
        into.pics.extend(
            self.pics
                .into_iter()
                .map(|(b, i)| ([b[0], b[1] + dy, b[2], b[3]], i)),
        );
        into.rules.extend(
            self.rules
                .into_iter()
                .map(|b| [b[0], b[1] + dy, b[2], b[3]]),
        );
    }
}

/// Pages being filled: what's on them, how far down the last one is filled (`y`, below its top
/// margin `top`) and how far it can be (`limit`; a table cell's never ends).
struct Flow {
    pages: Vec<PageLay>,
    y: f32,
    limit: f32,
    top: f32,
}

impl Flow {
    fn new(limit: f32, top: f32) -> Flow {
        Flow {
            pages: vec![PageLay::default()],
            y: 0.,
            limit,
            top,
        }
    }

    /// Where something `h` high goes, on a new page if it doesn't fit on this one (unless it's
    /// first on it: too tall for any page, it's cut off at the bottom).
    fn room(&mut self, h: f32) -> f32 {
        if self.y > 0. && self.y + h > self.limit + 0.5 {
            self.break_page();
        }
        self.top + self.y
    }

    fn break_page(&mut self) {
        if self.limit.is_finite() {
            self.pages.push(PageLay::default());
            self.y = 0.;
        }
    }

    fn at_top(&self) -> bool {
        self.y == 0. && self.pages.len() > 1
    }

    fn here(&mut self) -> &mut PageLay {
        let n = self.pages.len() - 1;
        &mut self.pages[n]
    }
}

/// The pages laid out for a width.
struct Layout {
    width: f32,
    text: f32,
    page_w: f32,
    page_h: f32,
    pages: Vec<PageLay>,
}

impl Layout {
    fn new(doc: &Doc, units: &[Unit], shapes: &[Shaped], s: Scale, width: f32) -> Layout {
        let p = doc.page;
        let at = |pt: f32| pt * PX_PT * s.page;
        let (page_w, page_h) = (at(p.width), at(p.height));
        let x0 = at(p.left);
        let w = (page_w - x0 - at(p.right)).max(20.);
        let mut flow = Flow::new((page_h - at(p.top) - at(p.bottom)).max(20.), at(p.top));
        let mut lay = Lay {
            base: doc.base.max(1.0),
            pictures: &doc.pictures,
            units,
            shapes,
            s,
            n: 0,
        };
        lay.blocks(&doc.blocks, x0, w, &mut flow);
        Layout {
            width,
            text: s.text,
            page_w,
            page_h,
            pages: flow.pages,
        }
    }
}

struct Lay<'a> {
    base: f32,
    pictures: &'a [ferry_core::preview::office::Picture],
    units: &'a [Unit],
    shapes: &'a [Shaped],
    s: Scale,
    /// The next unit, in the order `Walk` numbered them.
    n: usize,
}

impl Lay<'_> {
    fn page_px(&self, pt: f32) -> f32 {
        pt * PX_PT * self.s.page
    }

    fn text_px(&self, pt: f32) -> f32 {
        pt * PX_PT * self.s.text
    }

    fn blocks(&mut self, blocks: &[Block], x0: f32, w: f32, flow: &mut Flow) {
        for (i, b) in blocks.iter().enumerate() {
            match b {
                Block::PageBreak => flow.break_page(),
                Block::Para(p) => {
                    let before = i.checked_sub(1).and_then(|i| blocks.get(i));
                    self.para(p, before, blocks.get(i + 1), x0, w, flow);
                }
                Block::Table(t) => self.table(t, x0, w, flow),
            }
        }
    }

    /// A line's height, and its baseline below its top, from the spans on it.
    fn line_box(&self, sh: &Shaped, r: &Range<usize>, line: Line) -> (f32, f32) {
        let ts = self.s.text;
        let (mut a, mut d, mut natural) = (0f32, 0f32, 0f32);
        let on: Vec<&Span> = sh
            .spans
            .iter()
            .filter(|sp| sp.range.start < r.end.max(r.start + 1) && sp.range.end > r.start)
            .collect();
        let on = if on.is_empty() {
            sh.spans.last().into_iter().collect()
        } else {
            on
        };
        for sp in on {
            let (sa, sd) = (sp.ascent * ts, sp.descent * ts);
            a = a.max(sa);
            d = d.max(sd);
            natural = natural.max((sp.size * PX_PT * ts * SINGLE).max(sa + sd));
        }
        self.spaced(natural, a, d, line)
    }

    /// A line `natural` high at single spacing, its font `a` above and `d` below the baseline,
    /// spaced as the paragraph says.
    fn spaced(&self, natural: f32, a: f32, d: f32, line: Line) -> (f32, f32) {
        let h = match line {
            Line::Multiple(m) => natural * m,
            Line::Exact(l) => self.text_px(l),
            Line::AtLeast(l) => self.text_px(l).max(natural),
        };
        let used = match line {
            // Word adds the spacing below the text.
            Line::Multiple(_) => natural.min(h),
            _ => h,
        };
        (h, (used - (a + d)) / 2. + a)
    }

    fn para(
        &mut self,
        p: &Para,
        before: Option<&Block>,
        after: Option<&Block>,
        x0: f32,
        w: f32,
        flow: &mut Flow,
    ) {
        // Space between paragraphs of one style that leave it out, as list items do.
        let same = |b: Option<&Block>| {
            p.contextual && matches!(b, Some(Block::Para(o)) if o.style == p.style)
        };
        if !same(before) && !flow.at_top() {
            flow.y += self.text_px(p.space_before);
        }
        let hang = if p.first_line < 0. {
            -p.first_line
        } else {
            18.
        };
        let (left, first) = match &p.list {
            Some(l) if p.indent <= 0. => (36. * (l.level as f32 + 1.), 0.),
            Some(_) => (p.indent, 0.),
            None => (p.indent, p.first_line),
        };
        let left_px = self.page_px(left).min(w * 0.8);
        let first_px = (left_px + self.page_px(first)).clamp(0., w * 0.8);
        let mut marker = p
            .list
            .as_ref()
            .map(|l| SharedString::from(l.marker.clone()))
            .filter(|m| !m.is_empty())
            .map(|m| (m, x0 + self.page_px((left - hang).max(0.))));
        // A heading keeps a couple of lines of what follows it on its page.
        let mut keep = if p.heading > 0 {
            self.text_px(self.base) * SINGLE * 2.
        } else {
            0.
        };
        let mut first_line = true;
        for piece in pieces(p, self.base) {
            match piece {
                Piece::Pic(pic) => {
                    let (pw, ph) = self.pic_size(pic, w - left_px);
                    let top = flow.room(ph + keep);
                    let free = (w - left_px - pw).max(0.);
                    let x = x0
                        + left_px
                        + match p.align {
                            Align::Center => free / 2.,
                            Align::Right => free,
                            _ => 0.,
                        };
                    flow.here().pics.push(([x, top, pw, ph], pic.index));
                    flow.y += ph;
                    keep = 0.;
                    first_line = false;
                }
                Piece::Text { .. } => {
                    let u = self.n;
                    self.n += 1;
                    let indent = if first_line { first_px } else { left_px };
                    self.lines(u, p, x0, w, indent, left_px, keep, &mut marker, flow);
                    keep = 0.;
                    first_line = false;
                }
            }
        }
        if first_line {
            // An empty paragraph is a line of its size.
            let size = p
                .runs
                .iter()
                .find_map(|r| r.size)
                .unwrap_or(self.base)
                .max(1.0);
            let px_size = self.text_px(size);
            let (h, _) = self.spaced(px_size * SINGLE, px_size * 0.8, px_size * 0.2, p.line);
            flow.room(h);
            flow.y += h;
        }
        if !same(after) {
            flow.y += self.text_px(p.space_after);
        }
    }

    /// Unit `u`'s lines, the first starting `indent` into the column and the rest `left`.
    #[allow(clippy::too_many_arguments)]
    fn lines(
        &mut self,
        u: usize,
        p: &Para,
        x0: f32,
        w: f32,
        indent: f32,
        left: f32,
        keep: f32,
        marker: &mut Option<(SharedString, f32)>,
        flow: &mut Flow,
    ) {
        let (Some(unit), Some(sh)) = (self.units.get(u), self.shapes.get(u)) else {
            return;
        };
        let text = &unit.text;
        let mut xs: Vec<f32> = sh.xs.iter().map(|x| x * self.s.text).collect();
        expand_tabs(text, &mut xs, indent, self.text_px(TAB_PT));
        let (first_w, rest_w) = ((w - indent).max(10.), (w - left).max(10.));
        let ranges = wrap_indented(text, first_w, rest_w, |i| xs[i]);
        let spans: Vec<Range<usize>> = sh.spans.iter().map(|s| s.range.clone()).collect();
        for (k, r) in ranges.iter().enumerate() {
            let (lx, avail) = if k == 0 {
                (indent, first_w)
            } else {
                (left, rest_w)
            };
            let (h, base) = self.line_box(sh, r, p.line);
            let top = flow.room(h + if k == 0 { keep } else { 0. });
            let last = k + 1 == ranges.len() || text.as_bytes().get(r.end) == Some(&b'\n');
            let pieces = line_pieces(text, &spans, &xs, r.clone(), avail, p.align, last);
            if let Some((m, mx)) = marker.take()
                && let Some(sp) = sh.spans.first()
            {
                flow.here().marks.push(MarkLay {
                    x: mx,
                    baseline: top + base,
                    text: m,
                    size: self.text_px(sp.size),
                    run: TextRun {
                        underline: None,
                        strikethrough: None,
                        ..sp.runs[0].clone()
                    },
                });
            }
            flow.here().lines.push(LineLay {
                top,
                x0: x0 + lx,
                w: avail,
                height: h,
                baseline: base,
                unit: u,
                range: r.clone(),
                pieces,
            });
            flow.y += h;
        }
    }

    /// A picture's size on the page, made to fit `avail`: as Word gave it, else its own.
    fn pic_size(&self, pic: &Pic, avail: f32) -> (f32, f32) {
        let own = self
            .pictures
            .get(pic.index)
            .and_then(|p| p.size)
            .map(|(w, h)| (w.max(1) as f32, h.max(1) as f32));
        let (w, h) = match (pic.width, pic.height, own) {
            (Some(w), Some(h), _) => (w, h),
            (Some(w), None, Some((ow, oh))) => (w, w * oh / ow),
            (None, _, Some(own)) => own,
            (Some(w), None, None) => (w, w * 0.75),
            (None, _, None) => (200., 150.),
        };
        let (w, h) = (w * self.s.page, h * self.s.page);
        let fit = (avail.max(8.) / w).min(1.);
        (w * fit, h * fit)
    }

    fn table(&mut self, t: &Table, x0: f32, w: f32, flow: &mut Flow) {
        let cols = t
            .rows
            .iter()
            .map(|r| r.iter().map(|c| c.span).sum::<usize>())
            .max()
            .unwrap_or(1)
            .max(t.widths.len())
            .max(1);
        let given = t.widths.len() == cols && t.widths.iter().all(|w| *w > 0.);
        let grid: Vec<f32> = if given {
            t.widths.clone()
        } else {
            vec![1.; cols]
        };
        let total: f32 = grid.iter().sum::<f32>().max(1.);
        let table_w = if given { self.page_px(total).min(w) } else { w };
        let mut edges = vec![0.];
        for g in &grid {
            let last = edges[edges.len() - 1];
            edges.push(last + g / total * table_w);
        }
        let pad = self.page_px(CELL_PAD_PT);
        for row in &t.rows {
            let mut cells = vec![];
            let mut at = 0;
            for c in row {
                let (a, b) = (at.min(cols), (at + c.span).min(cols));
                at += c.span;
                let (cx, cw) = (x0 + edges[a], (edges[b] - edges[a]).max(1.));
                let mut sub = Flow::new(f32::INFINITY, 0.);
                self.blocks(&c.blocks, cx + pad, (cw - 2. * pad).max(4.), &mut sub);
                cells.push((cx, cw, sub));
            }
            let h = cells.iter().map(|c| c.2.y).fold(4f32, f32::max);
            let top = flow.room(h);
            for (cx, cw, sub) in cells {
                let here = flow.here();
                for page in sub.pages {
                    page.shift_into(top, here);
                }
                here.rules.extend([
                    [cx, top, cw, 1.],
                    [cx, top + h - 1., cw, 1.],
                    [cx, top, 1., h],
                    [cx + cw - 1., top, 1., h],
                ]);
            }
            flow.y += h;
        }
    }
}

/// The pieces line `r` is drawn in, each `x` from the line's start: where the span changes, after
/// each tab, and where justified after each space, the spaces stretched to fill `avail`. Centred
/// and right-aligned lines move over.
fn line_pieces(
    text: &str,
    spans: &[Range<usize>],
    xs: &[f32],
    r: Range<usize>,
    avail: f32,
    align: Align,
    last: bool,
) -> Vec<PieceLay> {
    let width = xs[r.end] - xs[r.start];
    let line = &text[r.clone()];
    let justify = align == Align::Justify && !last && !line.contains('\t');
    let gaps = if justify {
        line.matches(' ').count()
    } else {
        0
    };
    let extra = if gaps > 0 {
        ((avail - width) / gaps as f32).max(0.)
    } else {
        0.
    };
    let shift = match align {
        Align::Center => ((avail - width) / 2.).max(0.),
        Align::Right => (avail - width).max(0.),
        _ => 0.,
    };
    let span_of = |b: usize| spans.iter().position(|s| s.contains(&b)).unwrap_or(0);
    let mut out = vec![];
    let mut start = r.start;
    let mut spaces = 0;
    let push = |from: usize, to: usize, spaces: usize, out: &mut Vec<PieceLay>| {
        if from < to {
            out.push(PieceLay {
                x: xs[from] - xs[r.start] + shift + extra * spaces as f32,
                range: from..to,
                span: span_of(from),
            });
        }
    };
    for (i, c) in line.char_indices() {
        let b = r.start + i;
        if b > start && spans.iter().any(|s| s.start == b) {
            push(start, b, spaces, &mut out);
            start = b;
        }
        if c == '\t' {
            push(start, b, spaces, &mut out);
            start = b + 1;
        } else if c == ' ' && extra > 0. {
            push(start, b + 1, spaces, &mut out);
            spaces += 1;
            start = b + 1;
        }
    }
    push(start, r.end, spaces, &mut out);
    out
}

// ---- Drawing. ----

/// What a page is painted from.
#[derive(Clone)]
struct PageCx {
    lay: Rc<Layout>,
    units: Rc<Vec<Unit>>,
    shapes: Rc<Vec<Shaped>>,
    images: Rc<Vec<Option<Picture>>>,
    sel: Option<Sel>,
    spots: Spots,
}

pub(super) fn view(
    me: &mut OfficeView,
    window: &mut Window,
    t: Theme,
    cx: &mut Context<OfficeView>,
) -> AnyElement {
    let entity = cx.entity().entity_id();
    let Body::Doc(v) = &mut me.body else {
        return div().into_any_element();
    };
    v.lay_out(window);
    v.go_there();
    v.spots.borrow_mut().clear();
    let page = match (&v.layout, &v.shapes) {
        (Some(lay), Some(shapes)) => Some(PageCx {
            lay: lay.clone(),
            units: v.units.clone(),
            shapes: shapes.clone(),
            images: Rc::new(v.images.clone()),
            sel: v.sel,
            spots: v.spots.clone(),
        }),
        _ => None,
    };
    let width = v.width.clone();
    let desk = if t.dark { t.side } else { rgb(0xe8e8e8) };
    div()
        .relative()
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .bg(desk)
        .when(v.over_link, |d| d.cursor_pointer())
        // The pages take the focus, for ⌘C and ⌘A.
        .on_mouse_down(
            gpui::MouseButton::Left,
            cx.listener(|this, ev: &gpui::MouseDownEvent, window, cx| {
                window.focus(&this.focus, cx);
                if let Body::Doc(v) = &mut this.body {
                    v.press(ev.position);
                    cx.notify();
                }
            }),
        )
        .on_mouse_move(cx.listener(|this, ev: &gpui::MouseMoveEvent, _, cx| {
            if let Body::Doc(v) = &mut this.body
                && v.moved(ev.position)
            {
                cx.notify();
            }
        }))
        .on_mouse_up(
            gpui::MouseButton::Left,
            cx.listener(|this, ev: &gpui::MouseUpEvent, _, cx| {
                if let Body::Doc(v) = &mut this.body {
                    v.release(ev.position, cx);
                    cx.notify();
                }
            }),
        )
        .on_mouse_up_out(
            gpui::MouseButton::Left,
            cx.listener(|this, ev: &gpui::MouseUpEvent, _, cx| {
                if let Body::Doc(v) = &mut this.body {
                    v.release(ev.position, cx);
                    cx.notify();
                }
            }),
        )
        // The width to fit the pages to, laid out again when it changes.
        .child(
            canvas(
                move |b, window, _| {
                    let w = f32::from(b.size.width).round();
                    if w != width.get() {
                        width.set(w);
                        LAST_WIDTH.with(|l| l.set(w));
                        // Laid out again next frame: a notify while drawing is dropped.
                        window.on_next_frame(move |_, cx| cx.notify(entity));
                    }
                },
                |_, _, _, _| {},
            )
            .absolute()
            .size_full(),
        )
        .when_some(page, |d, page| {
            d.child(crate::scrollbar::list(
                "doc-pages",
                list(v.list.clone(), move |ix, _, _| page_view(ix, &page))
                    .flex_1()
                    .size_full(),
                &v.list,
            ))
        })
        .into_any_element()
}

/// Page `ix`: the paper, its pictures, and its text and rules painted over them.
fn page_view(ix: usize, p: &PageCx) -> AnyElement {
    let Some(page) = p.lay.pages.get(ix) else {
        return div().into_any_element();
    };
    let paint = p.clone();
    let paper = div()
        .relative()
        .flex_none()
        .w(px(p.lay.page_w))
        .h(px(p.lay.page_h))
        .bg(rgb(PAPER))
        .overflow_hidden()
        .children(page.pics.iter().filter_map(|(b, i)| {
            let image = p.images.get(*i)?.as_ref()?.source();
            Some(
                img(image)
                    .absolute()
                    .left(px(b[0]))
                    .top(px(b[1]))
                    .w(px(b[2]))
                    .h(px(b[3])),
            )
        }))
        .child(
            canvas(
                |_, _, _| {},
                move |bounds, _, window, cx| paint_page(ix, &paint, bounds.origin, window, cx),
            )
            .absolute()
            .size_full(),
        );
    div()
        .w_full()
        .flex()
        .flex_row()
        .justify_center()
        .px(px(GAP))
        .when(ix == 0, |d| d.pt(px(GAP)))
        .pb(px(GAP))
        .child(
            div()
                .flex_none()
                .border_1()
                .border_color(rgba(EDGE))
                .child(paper),
        )
        .into_any_element()
}

fn paint_page(ix: usize, p: &PageCx, o: Point<Pixels>, window: &mut Window, cx: &mut App) {
    let Some(page) = p.lay.pages.get(ix) else {
        return;
    };
    let at = |x: f32, y: f32| point(o.x + px(x), o.y + px(y));
    for r in &page.rules {
        window.paint_quad(fill(
            Bounds::new(at(r[0], r[1]), size(px(r[2]), px(r[3]))),
            rgb(RULE),
        ));
    }
    let ts = window.text_system().clone();
    let mut spots = p.spots.borrow_mut();
    for l in &page.lines {
        let (Some(unit), Some(sh)) = (p.units.get(l.unit), p.shapes.get(l.unit)) else {
            continue;
        };
        let top = o.y + px(l.top);
        let drawn: Vec<(Pixels, usize, ShapedLine)> = l
            .pieces
            .iter()
            .filter_map(|pc| {
                let sp = sh.spans.get(pc.span)?;
                let local = pc.range.start - sp.range.start..pc.range.end - sp.range.start;
                let text: String = unit.text[pc.range.clone()]
                    .chars()
                    .map(|c| {
                        if matches!(c, '\n' | '\t' | '\r') {
                            ' '
                        } else {
                            c
                        }
                    })
                    .collect();
                let line = ts.shape_line(
                    text.into(),
                    px(sp.size * PX_PT * p.lay.text),
                    &runs_in(&sp.runs, &local),
                    None,
                );
                Some((o.x + px(l.x0 + pc.x), pc.range.start, line))
            })
            .collect();
        if let Some(c) = p.sel.and_then(|s| s.range(l.unit, unit.text.len())) {
            let mut mark = |x0: Pixels, x1: Pixels| {
                if x1 > x0 {
                    window.paint_quad(fill(
                        Bounds::new(point(x0, top), size(x1 - x0, px(l.height))),
                        rgba(CHOSEN),
                    ));
                }
            };
            for (k, (x, start, line)) in drawn.iter().enumerate() {
                let end = start + line.len;
                let (a, b) = (c.start.max(*start), c.end.min(end));
                if a < b {
                    mark(
                        *x + line.x_for_index(a - start),
                        *x + line.x_for_index(b - start),
                    );
                }
                // The space a tab or a justified line leaves between pieces.
                if let Some((nx, nstart, _)) = drawn.get(k + 1)
                    && c.start <= end
                    && c.end >= *nstart
                {
                    mark(*x + line.width, *nx);
                }
            }
        }
        for (x, _, line) in &drawn {
            let _ = line.paint(
                point(*x, top + px(l.baseline) - line.ascent),
                line.ascent + line.descent,
                gpui::TextAlign::Left,
                None,
                window,
                cx,
            );
        }
        spots.push(LineSpot {
            bounds: Bounds::new(point(o.x + px(l.x0), top), size(px(l.w), px(l.height))),
            unit: l.unit,
            end: if drawn.is_empty() {
                l.range.start
            } else {
                l.range.end
            },
            pieces: drawn,
        });
    }
    for m in &page.marks {
        let run = TextRun {
            len: m.text.len(),
            ..m.run.clone()
        };
        let line = ts.shape_line(m.text.clone(), px(m.size), &[run], None);
        let _ = line.paint(
            at(m.x, m.baseline) - point(px(0.), line.ascent),
            line.ascent + line.descent,
            gpui::TextAlign::Left,
            None,
            window,
            cx,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferry_core::preview::office::{ListMark, TableCell};

    fn para(t: &str) -> Block {
        Block::Para(Para {
            runs: vec![Run {
                text: t.into(),
                ..Default::default()
            }],
            ..Default::default()
        })
    }

    #[test]
    fn the_text_selected_copies_with_lines_tabs_and_markers() {
        let cell = |t: &str| TableCell {
            blocks: vec![para(t)],
            span: 1,
        };
        let mut item = para("item");
        if let Block::Para(p) = &mut item {
            p.list = Some(ListMark {
                level: 0,
                marker: "1.".into(),
            });
        }
        let mut v = DocView::new(
            Doc {
                blocks: vec![
                    para("Title"),
                    Block::Table(Table {
                        widths: vec![],
                        rows: vec![vec![cell("a"), cell("b")], vec![cell("c"), cell("d")]],
                    }),
                    Block::PageBreak,
                    item,
                ],
                ..Default::default()
            },
            vec![],
        );
        assert_eq!(v.selected_text(), "");
        v.select_all();
        assert_eq!(v.selected_text(), "Title\na\tb\nc\td\n1. item");
        // Part of the title to part of the first cell, dragged backwards.
        v.sel = Some(Sel {
            anchor: (1, 1),
            focus: (0, 2),
        });
        assert_eq!(v.selected_text(), "tle\na");
    }

    #[test]
    fn a_match_found_is_selected() {
        let doc = Doc {
            blocks: vec![para("A needle"), para("nothing"), para("Needle, needle")],
            ..Default::default()
        };
        let mut v = DocView::new(doc, vec![]);
        let look = |nth| crate::find_in::Look {
            text: "needle".into(),
            opts: Default::default(),
            place: ferry_core::find_in::Place::Paragraph(3),
            nth,
        };
        v.show_match(&look(2));
        assert_eq!(v.go, Some((2, 8)));
        assert_eq!(v.selected_text(), "needle");
        // Fewer than when it was searched: the last.
        v.show_match(&look(7));
        assert_eq!(v.go, Some((2, 8)));
        v.show_match(&look(1));
        assert_eq!((v.go, v.selected_text()), (Some((2, 0)), "Needle".into()));
    }

    #[test]
    fn the_pages_fit_the_width_and_the_text_stays_readable() {
        let s = Scale::of(816. + 2. * GAP, 612.);
        assert_eq!((s.page, s.text), (1.0, 1.0));
        let s = Scale::of(2000., 612.);
        assert_eq!(s.page, 1.0);
        let s = Scale::of(408. + 2. * GAP, 612.);
        assert_eq!((s.page, s.text), (0.5, TEXT_MIN));
    }

    /// Every byte 10 px wide.
    fn xs(text: &str) -> Vec<f32> {
        (0..=text.len()).map(|i| i as f32 * 10.).collect()
    }

    #[test]
    fn tabs_move_text_to_the_next_stop() {
        let text = "ab\tc\td";
        let mut x = xs(text);
        expand_tabs(text, &mut x, 0., 50.);
        // "ab" ends at 20, so "c" starts at 50; "c" ends at 60, so "d" starts at 100.
        assert_eq!((x[3], x[5], x[6]), (50., 100., 110.));
        // Stops are counted from the column's edge, not the line's start.
        let mut x = xs(text);
        expand_tabs(text, &mut x, 40., 50.);
        assert_eq!(x[3], 60.);
    }

    #[test]
    fn lines_are_cut_into_pieces_to_place() {
        let text = "ab cd\tef";
        let x = xs(text);
        let all = std::slice::from_ref(&(0..text.len())).to_vec();
        let at = |p: &[PieceLay]| p.iter().map(|p| (p.x, p.range.clone())).collect::<Vec<_>>();
        // Left: one piece, and the tab ends it.
        let left = line_pieces(text, &all, &x, 0..8, 200., Align::Left, true);
        assert_eq!(at(&left), [(0., 0..5), (60., 6..8)]);
        // Centred in 100: 50 wide, so 25 over.
        let mid = line_pieces(text, &all, &x, 0..5, 100., Align::Center, true);
        assert_eq!(at(&mid), [(25., 0..5)]);
        // Justified in 70: the one space takes the 20 left.
        let just = line_pieces(text, &all, &x, 0..5, 70., Align::Justify, false);
        assert_eq!(at(&just), [(0., 0..3), (50., 3..5)]);
        // A paragraph's last line isn't stretched.
        let end = line_pieces(text, &all, &x, 0..5, 70., Align::Justify, true);
        assert_eq!(at(&end), [(0., 0..5)]);
        // A change of size starts a piece.
        let two = [0..3, 3..8];
        let split = line_pieces(text, &two, &x, 0..5, 200., Align::Left, true);
        assert_eq!(split.iter().map(|p| p.span).collect::<Vec<_>>(), [0, 1]);
    }

    #[test]
    fn a_missing_font_is_drawn_in_one_like_it() {
        let installed = ["Helvetica Neue", "Times", "Menlo", "Georgia"];
        let has = |n: &str| {
            installed
                .iter()
                .find(|f| f.eq_ignore_ascii_case(n))
                .map(|f| f.to_string())
        };
        assert_eq!(pick(Some("georgia"), &has).as_deref(), Some("Georgia"));
        assert_eq!(
            pick(Some("Calibri"), &has).as_deref(),
            Some("Helvetica Neue")
        );
        assert_eq!(
            pick(Some("Times New Roman"), &has).as_deref(),
            Some("Times")
        );
        assert_eq!(pick(Some("Book Antiqua"), &has).as_deref(), Some("Times"));
        assert_eq!(pick(Some("Courier New"), &has).as_deref(), Some("Menlo"));
        assert_eq!(pick(None, &has).as_deref(), Some("Times"));
        assert_eq!(pick(Some("x"), &|_| None), None);
    }

    #[test]
    fn pictures_are_decoded_as_pixels_or_left_out() {
        let mut png = vec![];
        image::RgbaImage::from_pixel(4000, 10, image::Rgba([1, 2, 3, 255]))
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        let pic = |bytes, ext| ferry_core::preview::office::Picture {
            bytes,
            ext,
            size: None,
        };
        let doc = Doc {
            pictures: vec![pic(png, "png"), pic(b"not a picture".to_vec(), "jpeg")],
            ..Default::default()
        };
        let got = pictures(&doc);
        match &got[0] {
            Some(Picture::Raster(r)) => {
                // Scaled down to PICTURE_PX on its longer side.
                assert_eq!(r.size(0).width.0 as u32, PICTURE_PX);
            }
            _ => panic!("the PNG wasn't decoded to pixels"),
        }
        assert!(got[1].is_none());
    }
}
