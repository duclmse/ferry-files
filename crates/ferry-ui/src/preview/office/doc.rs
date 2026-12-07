//! A Word document shown as Word lays it out: pages of the document's size on a grey desk, with
//! its margins, spacing, indents and colours, scaled to fit the preview (never above 100%, and
//! the text never below 75%, so a narrow preview stays readable). Pages end only where the
//! document breaks them: a page's lines aren't measured to break it as Word would.
//!
//! Its text can be selected with the mouse and copied (⌘C, ⌘A), across paragraphs and tables,
//! as in the EPUB preview: every run of text between pictures is a unit, numbered in reading
//! order, and where each was drawn is kept for the mouse.

use super::{Body, OfficeView};
use crate::books::{prose, ProseLayout};
use crate::theme::Theme;
use ferry_core::preview::office::{Align, Block, Doc, Line, Para, Pic};
use ferry_core::preview::pdfium::openable;
use gpui::{
    canvas, combine_highlights, div, img, list, prelude::*, px, relative, rgb, rgba, AnyElement,
    Bounds, Context, FontStyle, FontWeight, HighlightStyle, Hsla, Image, ImageFormat,
    ListAlignment, ListState, Pixels, Point, SharedString, StrikethroughStyle, UnderlineStyle,
};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

/// Pixels in a point, at 100%.
const PX_PT: f32 = 4.0 / 3.0;
/// The smallest the text is drawn, against the page's own size.
const TEXT_MIN: f32 = 0.75;
/// The desk around the pages.
const GAP: f32 = 16.0;
/// Word's single spacing, against the font's size.
const SINGLE: f32 = 1.2;

/// The page and what's on it: they stay as Word draws them in either mode.
const PAPER: u32 = 0xffffff;
const INK: u32 = 0x1a1a1a;
const LINK: u32 = 0x0563c1;
const EDGE: u32 = 0x00000026;
const RULE: u32 = 0x00000059;
const CHOSEN: u32 = 0x3390ff4d;

/// A place in the text: a unit and a byte in it.
type At = (usize, usize);

/// Where each unit drawn is on screen, and its lines.
type Spots = Rc<RefCell<HashMap<usize, (Bounds<Pixels>, ProseLayout)>>>;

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

/// A run of text between pictures, as copied: what comes before it (a new line, or a tab between
/// a row's cells), a list item's marker, and where its links go.
struct Unit {
    text: String,
    join: &'static str,
    marker: Option<String>,
    links: Vec<(Range<usize>, String)>,
}

pub(super) struct DocView {
    doc: Rc<Doc>,
    pub(super) images: Vec<Arc<Image>>,
    list: ListState,
    units: Rc<Vec<Unit>>,
    /// Each block's first unit.
    first: Vec<usize>,
    sel: Option<Sel>,
    /// While the mouse is down: the link it went down on, if any.
    dragging: Option<Option<String>>,
    pressed: Option<Point<Pixels>>,
    over_link: bool,
    spots: Spots,
    /// The width the pages were last laid out in.
    width: Rc<Cell<f32>>,
}

impl DocView {
    pub(super) fn new(doc: Doc) -> Self {
        let images = doc
            .pictures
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
                Arc::new(Image::from_bytes(format, p.bytes.clone()))
            })
            .collect();
        let mut w = Walk {
            out: vec![],
            next: "",
            gap: "\n",
        };
        let mut first = vec![];
        for b in &doc.blocks {
            first.push(w.out.len());
            w.block(b);
        }
        DocView {
            list: ListState::new(doc.blocks.len(), ListAlignment::Top, px(800.)),
            doc: Rc::new(doc),
            images,
            units: Rc::new(w.out),
            first,
            sel: None,
            dragging: None,
            pressed: None,
            over_link: false,
            spots: Rc::default(),
            width: Rc::new(Cell::new(0.)),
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

    pub(super) fn select_all(&mut self) {
        self.sel = self.units.last().map(|last| Sel {
            anchor: (0, 0),
            focus: (self.units.len() - 1, last.text.len()),
        });
    }

    /// The place in the text at `pos`: exactly under it, or (`near`) in the closest unit.
    fn at_point(&self, pos: Point<Pixels>, near: bool) -> Option<(At, bool)> {
        let spots = self.spots.borrow();
        let mut best: Option<(f32, usize)> = None;
        for (&u, (b, _)) in spots.iter() {
            if b.contains(&pos) {
                best = Some((0., u));
                break;
            }
            let d = if pos.y < b.top() {
                f32::from(b.top() - pos.y)
            } else {
                f32::from((pos.y - b.bottom()).max(px(0.)))
            };
            if best.is_none_or(|(bd, _)| d < bd) {
                best = Some((d, u));
            }
        }
        let (d, u) = best?;
        if d > 0. && !near {
            return None;
        }
        let (_, layout) = spots.get(&u)?;
        Some(match layout.index_for_position(pos) {
            Ok(i) => ((u, i), true),
            Err(i) => ((u, i), false),
        })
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
            if let (Some(sel), Some(at)) = (self.sel.as_mut(), at) {
                if sel.focus != at {
                    sel.focus = at;
                    return true;
                }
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
    fn release(&mut self, pos: Point<Pixels>) {
        let Some(link) = self.dragging.take() else {
            return;
        };
        let still = self.pressed.take().is_some_and(|p| {
            let d = p - pos;
            f32::from(d.x).abs() < 4. && f32::from(d.y).abs() < 4.
        });
        if let Some(url) = link.filter(|u| still && openable(u)) {
            self.sel = None;
            let _ = ferry_core::platform::open_url(&url);
        } else if self.sel.is_some_and(|s| s.is_empty()) {
            self.sel = None;
        }
    }
}

/// Numbers the units in reading order, as they're drawn.
struct Walk {
    out: Vec<Unit>,
    /// What comes before the next unit, and between paragraphs here.
    next: &'static str,
    gap: &'static str,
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
                for piece in pieces(p) {
                    if let Piece::Text { text, links, .. } = piece {
                        self.out.push(Unit {
                            text,
                            join: self.next,
                            marker: marker.take(),
                            links,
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

/// A paragraph's text runs between its pictures, styled, and the pictures.
enum Piece<'a> {
    Text {
        text: String,
        marks: Vec<(Range<usize>, HighlightStyle)>,
        links: Vec<(Range<usize>, String)>,
    },
    Pic(&'a Pic),
}

fn pieces(p: &Para) -> Vec<Piece<'_>> {
    let mut out = vec![];
    let mut text = String::new();
    let mut marks = vec![];
    let mut links = vec![];
    let flush = |text: &mut String, marks: &mut Vec<_>, links: &mut Vec<_>, out: &mut Vec<_>| {
        if !text.is_empty() {
            out.push(Piece::Text {
                text: std::mem::take(text),
                marks: std::mem::take(marks),
                links: std::mem::take(links),
            });
        }
    };
    for r in &p.runs {
        if let Some(pic) = &r.pic {
            flush(&mut text, &mut marks, &mut links, &mut out);
            out.push(Piece::Pic(pic));
            continue;
        }
        let start = text.len();
        text.push_str(&r.text);
        let range = start..text.len();
        let link = r.link.is_some();
        let colour: Option<Hsla> = if link {
            Some(rgb(LINK).into())
        } else {
            r.color.map(|c| rgb(c).into())
        };
        marks.push((
            range.clone(),
            HighlightStyle {
                color: colour,
                font_weight: r.bold.then_some(FontWeight::BOLD),
                font_style: r.italic.then_some(FontStyle::Italic),
                underline: (r.underline || link).then_some(UnderlineStyle {
                    thickness: px(1.),
                    color: colour,
                    wavy: false,
                }),
                strikethrough: r.strike.then_some(StrikethroughStyle {
                    thickness: px(1.),
                    color: None,
                }),
                ..Default::default()
            },
        ));
        if let Some(url) = &r.link {
            links.push((range, url.clone()));
        }
    }
    flush(&mut text, &mut marks, &mut links, &mut out);
    out
}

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

struct Draw<'a> {
    doc: &'a Doc,
    images: &'a [Arc<Image>],
    sel: Option<Sel>,
    spots: Spots,
    /// The next unit's number.
    n: &'a Cell<usize>,
    s: Scale,
}

pub(super) fn view(me: &OfficeView, t: Theme, cx: &mut Context<OfficeView>) -> AnyElement {
    let Body::Doc(v) = &me.body else {
        return div().into_any_element();
    };
    let doc = v.doc.clone();
    let images = Rc::new(v.images.clone());
    let first = Rc::new(v.first.clone());
    let s = Scale::of(v.width.get(), doc.page.width);
    let sel = v.sel;
    let spots = v.spots.clone();
    spots.borrow_mut().clear();
    let (width, entity) = (v.width.clone(), cx.entity().entity_id());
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
                window.focus(&this.focus);
                if let Body::Doc(v) = &mut this.body {
                    v.press(ev.position);
                    cx.notify();
                }
            }),
        )
        .on_mouse_move(cx.listener(|this, ev: &gpui::MouseMoveEvent, _, cx| {
            if let Body::Doc(v) = &mut this.body {
                if v.moved(ev.position) {
                    cx.notify();
                }
            }
        }))
        .on_mouse_up(
            gpui::MouseButton::Left,
            cx.listener(|this, ev: &gpui::MouseUpEvent, _, cx| {
                if let Body::Doc(v) = &mut this.body {
                    v.release(ev.position);
                    cx.notify();
                }
            }),
        )
        .on_mouse_up_out(
            gpui::MouseButton::Left,
            cx.listener(|this, ev: &gpui::MouseUpEvent, _, cx| {
                if let Body::Doc(v) = &mut this.body {
                    v.release(ev.position);
                    cx.notify();
                }
            }),
        )
        // The width to fit the pages to, drawn again when it changes.
        .child(
            canvas(
                move |b, _, cx| {
                    let w = f32::from(b.size.width);
                    if (w - width.get()).abs() > 0.5 {
                        width.set(w);
                        cx.notify(entity);
                    }
                },
                |_, _, _, _| {},
            )
            .absolute()
            .size_full(),
        )
        .child(crate::scrollbar::list(
            "doc-blocks",
            list(v.list.clone(), move |ix, _, _| {
                let n = Cell::new(first.get(ix).copied().unwrap_or(0));
                let draw = Draw {
                    doc: &doc,
                    images: &images,
                    sel,
                    spots: spots.clone(),
                    n: &n,
                    s,
                };
                draw.page_part(ix)
            })
            .flex_1()
            .size_full(),
            &v.list,
        ))
        .into_any_element()
}

impl Draw<'_> {
    fn px(&self, pt: f32) -> Pixels {
        px(pt * PX_PT * self.s.page)
    }

    fn text_px(&self, pt: f32) -> f32 {
        pt * PX_PT * self.s.text
    }

    /// Block `ix` on its part of a page: the page's top margin above the first block after a
    /// break, its bottom margin below the last.
    fn page_part(&self, ix: usize) -> AnyElement {
        let blocks = &self.doc.blocks;
        let page = self.doc.page;
        let broken = |i: Option<usize>| {
            i.and_then(|i| blocks.get(i))
                .is_none_or(|b| *b == Block::PageBreak)
        };
        let top = broken(ix.checked_sub(1));
        let bottom = broken(Some(ix + 1));
        let paper = div()
            .w(self.px(page.width))
            .flex_none()
            .bg(rgb(PAPER))
            .text_color(rgb(INK))
            .border_color(rgba(EDGE))
            .border_l_1()
            .border_r_1();
        let part = match blocks.get(ix) {
            // Two breaks running, or one at either end, make a page with nothing on it.
            Some(Block::PageBreak) if top => paper
                .h(self.px(page.height))
                .border_t_1()
                .border_b_1()
                .into_any_element(),
            Some(Block::PageBreak) | None => return div().into_any_element(),
            Some(b) => paper
                .pl(self.px(page.left))
                .pr(self.px(page.right))
                .when(top, |d| d.border_t_1().pt(self.px(page.top)))
                .when(bottom, |d| d.border_b_1().pb(self.px(page.bottom)))
                .child(self.block(
                    b,
                    ix.checked_sub(1).and_then(|i| blocks.get(i)),
                    blocks.get(ix + 1),
                ))
                .into_any_element(),
        };
        div()
            .w_full()
            .flex()
            .flex_row()
            .justify_center()
            .px(px(GAP))
            .when(top, |d| d.pt(px(GAP)))
            .when(
                bottom || matches!(blocks.get(ix), Some(Block::PageBreak)),
                |d| d.pb(px(GAP)),
            )
            .child(part)
            .into_any_element()
    }

    fn block(&self, b: &Block, before: Option<&Block>, after: Option<&Block>) -> AnyElement {
        match b {
            Block::PageBreak => div().into_any_element(),
            Block::Para(p) => self.paragraph(p, before, after),
            Block::Table(t) => {
                let widths: Vec<f32> = t.widths.iter().map(|w| w.max(1.0)).collect();
                let cols = t
                    .rows
                    .iter()
                    .map(|r| r.iter().map(|c| c.span).sum::<usize>())
                    .max();
                let cols = cols.unwrap_or(1).max(widths.len()).max(1);
                // A column's share of the width: from the grid, else equal.
                let grid_total: f32 = if widths.len() == cols {
                    widths.iter().sum()
                } else {
                    cols as f32
                };
                let share = |from: usize, span: usize| -> f32 {
                    (from..from + span)
                        .map(|i| {
                            if widths.len() == cols {
                                widths[i.min(cols - 1)]
                            } else {
                                1.0
                            }
                        })
                        .sum::<f32>()
                        / grid_total
                };
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .border_t_1()
                    .border_l_1()
                    .border_color(rgba(RULE))
                    .children(t.rows.iter().map(|row| {
                        let mut at = 0;
                        div()
                            .w_full()
                            .flex()
                            .flex_row()
                            .children(row.iter().map(|c| {
                                let w = share(at, c.span);
                                at += c.span;
                                div()
                                    .flex_none()
                                    .w(relative(w.min(1.0)))
                                    .min_w_0()
                                    .px(self.px(5.4))
                                    .flex()
                                    .flex_col()
                                    .border_r_1()
                                    .border_b_1()
                                    .border_color(rgba(RULE))
                                    .children(c.blocks.iter().enumerate().map(|(i, b)| {
                                        let before = i.checked_sub(1).and_then(|i| c.blocks.get(i));
                                        self.block(b, before, c.blocks.get(i + 1))
                                    }))
                            }))
                    }))
                    .into_any_element()
            }
        }
    }

    fn paragraph(&self, p: &Para, before: Option<&Block>, after: Option<&Block>) -> AnyElement {
        let heading_scale = match p.heading {
            0 => 1.0,
            1 => 1.8,
            2 => 1.5,
            3 => 1.3,
            4 => 1.15,
            _ => 1.05,
        };
        // One size for the paragraph, from its runs (or the heading's).
        let pt = p
            .runs
            .iter()
            .find_map(|r| r.size)
            .unwrap_or(self.doc.base.max(1.0) * heading_scale);
        let size = self.text_px(pt).clamp(6.0, 96.0);
        let line = match p.line {
            Line::Multiple(m) => size * SINGLE * m,
            Line::Exact(l) => self.text_px(l),
            Line::AtLeast(l) => self.text_px(l).max(size * SINGLE),
        };
        // Space between paragraphs of one style that leave it out, as list items do.
        let same = |b: Option<&Block>| {
            p.contextual && matches!(b, Some(Block::Para(o)) if o.style == p.style)
        };
        let above = if same(before) { 0. } else { p.space_before };
        let below = if same(after) { 0. } else { p.space_after };
        let align = match p.align {
            Align::Left => 0.,
            Align::Center => 0.5,
            Align::Right => 1.,
        };
        let chosen = HighlightStyle {
            background_color: Some(rgba(CHOSEN).into()),
            ..Default::default()
        };
        let mut parts: Vec<AnyElement> = vec![];
        for piece in pieces(p) {
            match piece {
                Piece::Pic(pic) => {
                    if let Some(image) = self.images.get(pic.index) {
                        let mut i = img(image.clone()).max_w_full();
                        if let Some(w) = pic.width {
                            i = i.w(px(w.max(16.0) * self.s.page));
                        }
                        parts.push(
                            div()
                                .w_full()
                                .flex()
                                .when(align == 0.5, |d| d.justify_center())
                                .when(align == 1., |d| d.justify_end())
                                .child(i)
                                .into_any_element(),
                        );
                    }
                }
                Piece::Text { text, marks, .. } => {
                    let u = self.n.get();
                    self.n.set(u + 1);
                    let sel = self
                        .sel
                        .and_then(|s| s.range(u, text.len()))
                        .map(|r| (r, chosen));
                    let runs: Vec<_> = combine_highlights(marks, sel).collect();
                    let words = prose(SharedString::from(text))
                        .with_highlights(runs)
                        .align(align);
                    let layout = words.layout();
                    let spots = self.spots.clone();
                    parts.push(
                        div()
                            .relative()
                            .w_full()
                            .child(words)
                            // Where the words ended up on screen, for the mouse.
                            .child(
                                canvas(
                                    move |b, _, _| {
                                        spots.borrow_mut().insert(u, (b, layout));
                                    },
                                    |_, _, _, _| {},
                                )
                                .absolute()
                                .size_full(),
                            )
                            .into_any_element(),
                    );
                }
            }
        }
        // A list item's marker hangs in the space before its text.
        let hang = if p.first_line < 0. {
            -p.first_line
        } else {
            18.
        };
        let indent = match &p.list {
            Some(l) if p.indent <= 0. => 36. * (l.level as f32 + 1.),
            _ => p.indent,
        };
        let content = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .when(parts.is_empty(), |d| d.h(px(line)))
            .children(parts);
        div()
            .w_full()
            .flex()
            .flex_row()
            .text_size(px(size))
            .line_height(px(line))
            .pt(px(self.text_px(above)))
            .pb(px(self.text_px(below)))
            .map(|d| match &p.list {
                Some(l) => d.pl(self.px((indent - hang).max(0.))).child(
                    div()
                        .flex_none()
                        .w(self.px(hang))
                        .whitespace_nowrap()
                        .child(l.marker.clone()),
                ),
                None => d.pl(self.px(indent)),
            })
            .child(content)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferry_core::preview::office::{ListMark, Run, Table, TableCell};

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
        let mut v = DocView::new(Doc {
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
        });
        assert_eq!(v.first, vec![0, 1, 5, 5]);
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
    fn the_pages_fit_the_width_and_the_text_stays_readable() {
        let s = Scale::of(816. + 2. * GAP, 612.);
        assert_eq!((s.page, s.text), (1.0, 1.0));
        let s = Scale::of(2000., 612.);
        assert_eq!(s.page, 1.0);
        let s = Scale::of(408. + 2. * GAP, 612.);
        assert_eq!((s.page, s.text), (0.5, TEXT_MIN));
    }
}
