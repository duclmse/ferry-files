//! Spreadsheets and Word documents in the preview. They are read in the background by
//! ferry-core (`preview::office`) and shown here: a sheet as a grid with its tabs (only the rows
//! and columns in view are built), a document as its paragraphs, tables and pictures.

use super::Shown;
use crate::icons::Icon;
use crate::scrollbar::Scrollbars;
use crate::theme::{theme, Theme};
use crate::widgets::icon_button;
use ferry_core::device::{Device, Entry};
use ferry_core::preview::office::{self, Block, Doc, Para, Sheet, Workbook};
use ferry_core::preview::pdfium::openable;
use gpui::{
    canvas, div, img, list, prelude::*, px, relative, uniform_list, AnyElement, App, Context,
    FocusHandle, Focusable, FontStyle, FontWeight, HighlightStyle, Hsla, Image, ImageFormat,
    InteractiveText, KeyDownEvent, ListAlignment, ListState, MouseButton, MouseDownEvent,
    MouseMoveEvent, StrikethroughStyle, StyledText, UnderlineStyle, UniformListScrollHandle,
    Window,
};
use std::cell::Cell;
use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

/// What was read, on its way to the UI thread.
pub(super) enum Parsed {
    Sheet(Workbook),
    Doc(Doc),
}

/// Reads `e` if it's a spreadsheet or document this preview shows. Slow: on a background thread.
pub(super) fn read(dev: &Device, e: &Entry) -> Option<Shown> {
    let ext = super::loading::ext(&e.name);
    let sheet = office::is_sheet(&ext);
    if !sheet && !office::is_doc(&ext) {
        return None;
    }
    let what = if sheet { "spreadsheet" } else { "document" };
    if e.size > office::MAX_FILE {
        return Some(Shown::Failed(office::too_big(what, e.size)));
    }
    // The ZIP is read a part at a time from the device, not fetched whole first.
    let src = ferry_core::device_reader::DeviceReader::of(dev, &e.path, e.size);
    let parsed = if sheet {
        office::read_sheet_from(src, e.size).map(Parsed::Sheet)
    } else {
        office::read_doc_from(src, e.size).map(Parsed::Doc)
    };
    Some(match parsed {
        Ok(p) => Shown::ToOffice(e.name.clone(), Box::new(p)),
        Err(why) => Shown::Failed(why),
    })
}

/// The view for what was read, made on the UI thread.
pub(super) fn built(name: String, parsed: Parsed, cx: &mut Context<super::Preview>) -> Shown {
    Shown::Office(name, cx.new(|cx| OfficeView::new(parsed, cx)))
}

enum Body {
    Sheets(SheetsView),
    Doc(DocView),
}

pub struct OfficeView {
    body: Body,
    focus: FocusHandle,
}

impl OfficeView {
    fn new(parsed: Parsed, cx: &mut Context<Self>) -> Self {
        let body = match parsed {
            Parsed::Sheet(wb) => Body::Sheets(SheetsView::new(wb)),
            Parsed::Doc(doc) => Body::Doc(DocView::new(doc)),
        };
        OfficeView {
            body,
            focus: cx.focus_handle(),
        }
    }

    /// The document's pictures, to free when it's no longer shown.
    pub fn take_images(&mut self) -> Vec<Arc<Image>> {
        match &mut self.body {
            Body::Doc(d) => std::mem::take(&mut d.images),
            Body::Sheets(_) => vec![],
        }
    }

    /// ⌘C copies what's selected (all of a document's text), ⌘A selects all.
    fn copy(&mut self, cx: &mut Context<Self>) {
        let text = match &self.body {
            Body::Sheets(s) => s.selected_text(),
            Body::Doc(d) => d.text.clone(),
        };
        if !text.is_empty() {
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
        }
    }
}

impl Focusable for OfficeView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for OfficeView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let inner = match &self.body {
            Body::Sheets(_) => sheets_view(self, t, cx),
            Body::Doc(_) => doc_view(self, t, cx),
        };
        div()
            .id("office")
            .size_full()
            .flex()
            .flex_col()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
                if !ev.keystroke.modifiers.secondary() {
                    return;
                }
                match ev.keystroke.key.as_str() {
                    "c" => this.copy(cx),
                    "a" => {
                        if let Body::Sheets(s) = &mut this.body {
                            s.select_all();
                            cx.notify();
                        }
                    }
                    _ => {}
                }
            }))
            .child(inner)
    }
}

// ---- Spreadsheets. ----

const ROW_H: f32 = 24.0;
const GUTTER: f32 = 44.0;
/// Widths in pixels: a character in the sheet's units, the padding of a cell, and the bounds.
const CHAR_W: f32 = 7.0;
const PAD_W: f32 = 12.0;
const COL_MIN: f32 = 36.0;
const COL_MAX: f32 = 420.0;
const COL_DEFAULT: f32 = 72.0;

struct SheetState {
    /// Where each column starts, in pixels from the first (one more than there are columns).
    col_x: Vec<f32>,
    /// The merges reaching each row.
    merges: HashMap<usize, Vec<office::Merge>>,
}

/// A cell: row and column.
type At = (usize, usize);

struct SheetsView {
    book: Rc<Workbook>,
    states: Rc<Vec<SheetState>>,
    at: usize,
    /// Pixels scrolled sideways, and the width of the grid, measured at the last frame.
    x: f32,
    width: Rc<Cell<f32>>,
    scroll: UniformListScrollHandle,
    /// The selection: where it began and where it is now.
    sel: Option<(At, At)>,
    /// Where the list of sheets was asked for, while it's open.
    menu: Option<gpui::Point<gpui::Pixels>>,
}

impl SheetsView {
    fn new(wb: Workbook) -> Self {
        let states = wb.sheets.iter().map(layout).collect();
        SheetsView {
            book: Rc::new(wb),
            states: Rc::new(states),
            at: 0,
            x: 0.0,
            width: Rc::new(Cell::new(900.0)),
            scroll: UniformListScrollHandle::new(),
            sel: None,
            menu: None,
        }
    }

    fn sheet(&self) -> &Sheet {
        &self.book.sheets[self.at]
    }

    fn total_width(&self) -> f32 {
        self.states[self.at].col_x.last().copied().unwrap_or(0.0)
    }

    fn switch(&mut self, i: usize) {
        self.at = i.min(self.book.sheets.len() - 1);
        self.x = 0.0;
        self.sel = None;
        self.scroll = UniformListScrollHandle::new();
    }

    fn scroll_x(&mut self, by: f32) {
        let max = (self.total_width() + GUTTER - self.width.get()).max(0.0);
        self.x = (self.x.min(max) + by).clamp(0.0, max);
    }

    fn select_all(&mut self) {
        let s = self.sheet();
        if !s.rows.is_empty() && s.cols > 0 {
            self.sel = Some(((0, 0), (s.rows.len() - 1, s.cols - 1)));
        }
    }

    fn selected_text(&self) -> String {
        match self.sel {
            Some(sel) => tsv(self.sheet(), sel),
            None => String::new(),
        }
    }
}

/// Column positions from the sheet's widths, or from what's in the columns, and the merges by row.
fn layout(s: &Sheet) -> SheetState {
    let mut col_x = vec![0.0];
    for c in 0..s.cols.max(1) {
        let w = match s.widths.get(c).copied().flatten() {
            Some(w) => (w * CHAR_W + PAD_W).clamp(0.0, COL_MAX),
            None => {
                let longest = s
                    .rows
                    .iter()
                    .take(300)
                    .filter_map(|r| r.get(c))
                    .map(|cell| cell.text.chars().count())
                    .max()
                    .unwrap_or(0);
                if longest == 0 {
                    COL_DEFAULT
                } else {
                    (longest as f32 * CHAR_W + PAD_W).clamp(COL_MIN, COL_MAX)
                }
            }
        };
        let last = col_x.last().copied().unwrap_or(0.0);
        col_x.push(last + w);
    }
    let mut merges: HashMap<usize, Vec<office::Merge>> = HashMap::new();
    let mut entries = 0;
    for m in &s.merges {
        for r in m.r0..=m.r1 {
            entries += 1;
            if entries > 200_000 {
                break;
            }
            merges.entry(r).or_default().push(*m);
        }
    }
    SheetState { col_x, merges }
}

/// The cells in a selection as text for pasting: tabs between columns, a line for each row.
fn tsv(s: &Sheet, sel: (At, At)) -> String {
    let (r0, r1) = (sel.0 .0.min(sel.1 .0), sel.0 .0.max(sel.1 .0));
    let (c0, c1) = (sel.0 .1.min(sel.1 .1), sel.0 .1.max(sel.1 .1));
    let mut out = String::new();
    for r in r0..=r1 {
        if r > r0 {
            out.push('\n');
        }
        for c in c0..=c1 {
            if c > c0 {
                out.push('\t');
            }
            if let Some(cell) = s.rows.get(r).and_then(|row| row.get(c)) {
                out.push_str(&cell.text.replace(['\t', '\n', '\r'], " "));
            }
        }
    }
    out
}

/// "A", "B", … "Z", "AA".
fn col_name(mut c: usize) -> String {
    let mut s = String::new();
    loop {
        s.insert(0, (b'A' + (c % 26) as u8) as char);
        if c < 26 {
            break;
        }
        c = c / 26 - 1;
    }
    s
}

/// A selection as the cells it covers: "B2:D5", or the one cell.
fn range_name(sel: (At, At)) -> String {
    let name = |(r, c): At| format!("{}{}", col_name(c), r + 1);
    if sel.0 == sel.1 {
        name(sel.0)
    } else {
        let (r0, r1) = (sel.0 .0.min(sel.1 .0), sel.0 .0.max(sel.1 .0));
        let (c0, c1) = (sel.0 .1.min(sel.1 .1), sel.0 .1.max(sel.1 .1));
        format!("{}:{}", name((r0, c0)), name((r1, c1)))
    }
}

fn with_commas(n: usize) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (k, c) in s.chars().enumerate() {
        if k > 0 && (s.len() - k).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

fn sheets_view(me: &OfficeView, t: Theme, cx: &mut Context<OfficeView>) -> AnyElement {
    let Body::Sheets(v) = &me.body else {
        return div().into_any_element();
    };
    let book = v.book.clone();
    let states = v.states.clone();
    let at = v.at;
    let sheet = &book.sheets[at];
    let width = v.width.clone();
    let x = v.x;
    let sel = v.sel;
    let n_rows = sheet.rows.len();
    let n_cols = sheet.cols;

    let value_bar = value_bar(v, t, cx);
    let max_x = (v.total_width() + GUTTER - width.get()).max(0.0);
    // The width last measured may have grown since it was scrolled.
    let x = x.min(max_x);

    // The header: the column letters.
    let head_cells: Vec<AnyElement> = {
        let col_x = &states[at].col_x;
        let (first, last) = visible(col_x, x, width.get());
        (first..last.min(n_cols))
            .map(|c| {
                let w = col_x[c + 1] - col_x[c];
                let first_x = col_x[first];
                let on = sel.is_some_and(|s| c >= s.0 .1.min(s.1 .1) && c <= s.0 .1.max(s.1 .1));
                div()
                    .id(("col", c))
                    .flex_none()
                    .w(px(w))
                    .h_full()
                    .when(c == first, |d| d.ml(px(GUTTER + first_x - x)))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_xs()
                    .text_color(if on { t.text } else { t.subtle })
                    .when(on, |d| d.bg(t.selected))
                    .border_r_1()
                    .border_color(t.line)
                    .cursor_pointer()
                    .child(col_name(c))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        window.focus(&this.focus);
                        if let Body::Sheets(v) = &mut this.body {
                            let rows = v.sheet().rows.len();
                            if rows > 0 {
                                v.sel = Some(((0, c), (rows - 1, c)));
                            }
                        }
                        cx.notify();
                    }))
                    .into_any_element()
            })
            .collect()
    };
    let header = div()
        .flex_none()
        .h(px(ROW_H))
        .w_full()
        .relative()
        .overflow_hidden()
        .flex()
        .flex_row()
        .bg(t.side)
        .border_b_1()
        .border_color(t.line_strong)
        .children(head_cells)
        .child(
            // The corner, over the first column.
            div()
                .absolute()
                .left_0()
                .top_0()
                .w(px(GUTTER))
                .h_full()
                .bg(t.side)
                .border_r_1()
                .border_color(t.line_strong),
        );

    let rows = {
        let book = book.clone();
        let states = states.clone();
        let width = width.clone();
        crate::scrollbar::uniform(
            uniform_list(
                "sheet-rows",
                n_rows,
                cx.processor(move |_, range: Range<usize>, _, cx| {
                    let t = theme(cx);
                    let sheet = &book.sheets[at];
                    let st = &states[at];
                    let (first, last) = visible(&st.col_x, x, width.get());
                    let last = last.min(sheet.cols);
                    range
                        .map(|r| row(r, sheet, st, (first, last), x, sel, t, cx))
                        .collect()
                }),
            )
            .track_scroll(v.scroll.clone())
            .flex_1()
            .w_full(),
            Some(&v.scroll),
        )
    };

    let me_wheel = cx.entity().downgrade();
    let grid = div()
        .flex_1()
        .min_h_0()
        .relative()
        .flex()
        .flex_col()
        .overflow_hidden()
        .child(
            canvas(
                {
                    let width = width.clone();
                    move |bounds, window, _| {
                        width.set(f32::from(bounds.size.width));
                        window.insert_hitbox(bounds, gpui::HitboxBehavior::Normal)
                    }
                },
                move |_, hitbox, window, _| {
                    // Before the rows' list sees it: that list scrolls only up and down, and
                    // takes a swipe across with nothing up or down in it as one up or down.
                    window.on_mouse_event(move |ev: &gpui::ScrollWheelEvent, phase, window, cx| {
                        if phase != gpui::DispatchPhase::Capture
                            || !hitbox.should_handle_scroll(window)
                        {
                            return;
                        }
                        let d = ev.delta.pixel_delta(px(ROW_H));
                        let (dx, dy) = (f32::from(d.x), f32::from(d.y));
                        // Sideways with the trackpad, or with Shift on a wheel (which macOS
                        // and Windows already turn sideways).
                        let by = if dx != 0.0 {
                            dx
                        } else if ev.modifiers.shift {
                            dy
                        } else {
                            return;
                        };
                        let _ = me_wheel.update(cx, |this, cx| {
                            if let Body::Sheets(v) = &mut this.body {
                                v.scroll_x(-by);
                                cx.notify();
                            }
                        });
                        // Mostly across: the rows stay where they are.
                        if dx.abs() > dy.abs() || ev.modifiers.shift {
                            cx.stop_propagation();
                        }
                    });
                },
            )
            .absolute()
            .size_full(),
        )
        .child(header)
        .child(rows)
        .when(n_rows == 0, |d| {
            d.child(
                div()
                    .absolute()
                    .top(px(ROW_H + 12.))
                    .left(px(GUTTER + 12.))
                    .text_color(t.muted)
                    .child("This sheet is empty."),
            )
        });

    let tabs = div()
        .id("sheet-tabs")
        .flex_1()
        .min_w_0()
        .flex()
        .flex_row()
        .gap_1()
        .overflow_x_scroll()
        .children(book.sheets.iter().enumerate().map(|(i, s)| {
            div()
                .id(("sheet-tab", i))
                .flex_none()
                .px_2()
                .h(px(22.))
                .flex()
                .items_center()
                .rounded(crate::theme::size::r4())
                .text_xs()
                .cursor_pointer()
                .when(i == at, |d| d.bg(t.selected).text_color(t.text))
                .when(i != at, |d| d.text_color(t.muted).hover(|h| h.bg(t.hover)))
                .child(s.name.clone())
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Body::Sheets(v) = &mut this.body {
                        v.switch(i);
                    }
                    cx.notify();
                }))
        }))
        .scrollbars();
    let status = {
        let mut s = format!(
            "{} rows, {} columns",
            with_commas(n_rows + sheet.more_rows),
            n_cols
        );
        if sheet.more_rows > 0 {
            s = format!(
                "First {} rows shown; {} more rows aren't.",
                with_commas(n_rows),
                with_commas(sheet.more_rows)
            );
        }
        div()
            .flex_none()
            .text_xs()
            .text_color(t.muted)
            .whitespace_nowrap()
            .child(s)
    };
    // All the sheets by name, for a book with more than the tabs show.
    let list = icon_button(
        "sheet-list",
        Icon::Menu,
        "All sheets",
        true,
        t,
        cx.listener(|this, ev: &gpui::ClickEvent, _, cx| {
            if let Body::Sheets(v) = &mut this.body {
                v.menu = Some(ev.position());
            }
            cx.notify();
        }),
    );
    let menu = v.menu.map(|at_point| {
        let (me, me2) = (cx.entity().downgrade(), cx.entity().downgrade());
        crate::widgets::dropdown(
            "sheet-list-menu",
            at_point,
            book.sheets.iter().map(|s| s.name.clone().into()).collect(),
            at,
            t,
            3,
            move |i, _, cx| {
                let _ = me.update(cx, |this, cx| {
                    if let Body::Sheets(v) = &mut this.body {
                        if v.at != i {
                            v.switch(i);
                        }
                    }
                    cx.notify();
                });
            },
            move |_, cx| {
                let _ = me2.update(cx, |this, cx| {
                    if let Body::Sheets(v) = &mut this.body {
                        v.menu = None;
                    }
                    cx.notify();
                });
            },
        )
    });
    // The sheets below the grid, as in Excel, with the size of this one on the right.
    let bottom = div()
        .flex_none()
        .flex()
        .flex_row()
        .items_center()
        .gap_3()
        .px_3()
        .py_1()
        .border_t_1()
        .border_color(t.line)
        .child(list)
        .child(tabs)
        .child(status);
    // The bar for sideways: the grid keeps its own place across (`x`), as only the columns in
    // view are built.
    let me_bar = cx.entity().downgrade();
    let grid = crate::scrollbar::custom(
        "sheet-grid",
        grid,
        gpui::point(px(x), px(0.)),
        gpui::size(px(max_x), px(0.)),
        move |to, cx| {
            let _ = me_bar.update(cx, |this, cx| {
                if let Body::Sheets(v) = &mut this.body {
                    v.x = f32::from(to.x).clamp(0.0, max_x);
                    cx.notify();
                }
            });
        },
    );
    div()
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .child(value_bar)
        .child(grid)
        .child(bottom)
        .children(menu)
        .into_any_element()
}

/// Above the grid, as Excel's formula bar: the cells picked, and the first one's value as stored
/// (its formula, if it has one, with the result after it) and type, with Copy.
fn value_bar(v: &SheetsView, t: Theme, cx: &mut Context<OfficeView>) -> gpui::Div {
    let picked = v.sel.map(|sel| {
        // A merged range's value is in its first cell.
        let (r, c) = sel.0;
        let (r, c) = v.states[v.at]
            .merges
            .get(&r)
            .and_then(|ms| ms.iter().find(|m| m.c0 <= c && c <= m.c1))
            .map_or((r, c), |m| (m.r0, m.c0));
        let cell = v.sheet().rows.get(r).and_then(|row| row.get(c)).cloned();
        (range_name(sel), cell)
    });
    let chip = |label: &'static str| {
        div()
            .flex_none()
            .px_1p5()
            .rounded(crate::theme::size::r4())
            .bg(t.hover)
            .text_xs()
            .text_color(t.muted)
            .child(label)
    };
    let one_line = |s: &str| s.replace(['\r', '\n', '\t'], " ");
    let mut bar = div()
        .flex_none()
        .h(px(30.))
        .flex()
        .flex_row()
        .items_center()
        .gap_2()
        .px_3()
        .border_b_1()
        .border_color(t.line)
        .child(
            div()
                .flex_none()
                .min_w(px(72.))
                .h(px(22.))
                .px_1p5()
                .flex()
                .items_center()
                .rounded(crate::theme::size::r4())
                .border_1()
                .border_color(t.line)
                .text_xs()
                .whitespace_nowrap()
                .child(picked.as_ref().map(|p| p.0.clone()).unwrap_or_default()),
        );
    let value = div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_row()
        .items_center()
        .gap_2()
        .text_xs()
        .whitespace_nowrap()
        .overflow_hidden();
    // The value first, then what kind it is, as the value is what's looked for.
    let mut chips = vec![];
    bar = match picked {
        None => bar.child(value),
        Some((_, None)) => {
            chips.push(chip("Empty"));
            bar.child(value)
        }
        Some((_, Some(cell))) => {
            chips.push(chip(cell.kind.name()));
            if cell.formula().is_some() {
                chips.push(chip("Formula"));
            }
            bar.child(match cell.formula() {
                Some(f) => value
                    .child(div().truncate().child(format!("={}", one_line(f))))
                    .child(
                        div()
                            .flex_none()
                            .text_color(t.muted)
                            .child(format!("→ {}", one_line(cell.value()))),
                    ),
                None => value.child(div().truncate().child(one_line(cell.value()))),
            })
        }
    };
    bar.children(chips).child(icon_button(
        "sheet-copy",
        Icon::Copy,
        "Copy the selected cells",
        v.sel.is_some(),
        t,
        cx.listener(|this, _, _, cx| this.copy(cx)),
    ))
}

/// The columns in view, from `x` pixels along and `w` wide: first, and one past the last.
fn visible(col_x: &[f32], x: f32, w: f32) -> (usize, usize) {
    let cols = col_x.len().saturating_sub(1);
    // Columns sit from GUTTER, moved left by x: those from x to x + w - GUTTER show.
    let first = col_x.partition_point(|&p| p <= x).saturating_sub(1);
    let last = col_x.partition_point(|&p| p < x + w - GUTTER) + 1;
    (first.min(cols), last.min(cols))
}

#[allow(clippy::too_many_arguments)]
fn row(
    r: usize,
    sheet: &Sheet,
    st: &SheetState,
    (first, last): (usize, usize),
    x: f32,
    sel: Option<(At, At)>,
    t: Theme,
    cx: &mut Context<OfficeView>,
) -> AnyElement {
    let (sr0, sr1, sc0, sc1) = match sel {
        Some(s) => (
            s.0 .0.min(s.1 .0),
            s.0 .0.max(s.1 .0),
            s.0 .1.min(s.1 .1),
            s.0 .1.max(s.1 .1),
        ),
        None => (1, 0, 1, 0),
    };
    let in_sel = |r: usize, c: usize| r >= sr0 && r <= sr1 && c >= sc0 && c <= sc1;
    let merges = st.merges.get(&r);
    let mut cells: Vec<AnyElement> = vec![];
    let mut c = first;
    while c < last {
        // A merged range: its first cell is as wide as the range; the rest show nothing.
        let m = merges.and_then(|ms| ms.iter().find(|m| m.c0 <= c && c <= m.c1));
        let (c_end, origin) = match m {
            Some(m) => (m.c1 + 1, m.r0 == r && m.c0 == c),
            None => (c + 1, true),
        };
        let w = st.col_x[c_end.min(st.col_x.len() - 1)] - st.col_x[c];
        let cell = sheet.rows.get(r).and_then(|row| row.get(c));
        let on = in_sel(r, c);
        let mut d = div()
            .id(("cell", c))
            .flex_none()
            .w(px(w))
            .h_full()
            .px(px(5.))
            .flex()
            .items_center()
            .overflow_hidden()
            .whitespace_nowrap()
            .text_xs()
            .border_r_1()
            .border_b_1()
            .border_color(t.line)
            .when(c == first, |d| d.ml(px(GUTTER + st.col_x[first] - x)))
            .when(on, |d| d.bg(t.selected))
            .when(m.is_some() && !on, |d| d.bg(t.hover));
        if origin {
            if let Some(cell) = cell {
                d = d
                    .when(cell.right, |d| d.justify_end())
                    .child(cell.text.clone());
            }
        }
        let cc = c;
        cells.push(
            d.on_mouse_down(
                MouseButton::Left,
                cx.listener(move |view, _: &MouseDownEvent, window, cx| {
                    window.focus(&view.focus);
                    if let Body::Sheets(v) = &mut view.body {
                        v.sel = Some(((r, cc), (r, cc)));
                    }
                    cx.notify();
                }),
            )
            .on_mouse_move(cx.listener(move |view, ev: &MouseMoveEvent, _, cx| {
                if !ev.dragging() {
                    return;
                }
                if let Body::Sheets(v) = &mut view.body {
                    if let Some((a, head)) = v.sel.as_mut() {
                        if *head != (r, cc) {
                            let _ = a;
                            *head = (r, cc);
                            cx.notify();
                        }
                    }
                }
            }))
            .into_any_element(),
        );
        c = c_end.max(c + 1);
    }
    div()
        .h(px(ROW_H))
        .w_full()
        .relative()
        .overflow_hidden()
        .flex()
        .flex_row()
        .children(cells)
        .child(
            div()
                .absolute()
                .left_0()
                .top_0()
                .w(px(GUTTER))
                .h_full()
                .flex()
                .items_center()
                .justify_center()
                .text_xs()
                .text_color(t.subtle)
                .bg(t.side)
                .border_r_1()
                .border_b_1()
                .border_color(t.line)
                .child((r + 1).to_string()),
        )
        .into_any_element()
}

// ---- Documents. ----

/// Body text size in pixels, and a page's reading width.
const BODY_PX: f32 = 14.0;
const PAGE_W: f32 = 760.0;

struct DocView {
    doc: Rc<Doc>,
    images: Vec<Arc<Image>>,
    list: ListState,
    /// All the text, for Copy.
    text: String,
}

impl DocView {
    fn new(doc: Doc) -> Self {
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
        let text = doc_text(&doc.blocks);
        DocView {
            list: ListState::new(doc.blocks.len(), ListAlignment::Top, px(800.)),
            doc: Rc::new(doc),
            images,
            text,
        }
    }
}

/// The document's text as plain lines, table cells separated by tabs.
fn doc_text(blocks: &[Block]) -> String {
    let mut lines: Vec<String> = vec![];
    for b in blocks {
        match b {
            Block::Para(p) => lines.push(para_text(p)),
            Block::PageBreak => lines.push(String::new()),
            Block::Table(t) => {
                for row in &t.rows {
                    let cells: Vec<String> = row
                        .iter()
                        .map(|c| doc_text(&c.blocks).replace('\n', " "))
                        .collect();
                    lines.push(cells.join("\t"));
                }
            }
        }
    }
    lines.join("\n")
}

fn para_text(p: &Para) -> String {
    let body: String = p.runs.iter().map(|r| r.text.as_str()).collect();
    match &p.list {
        Some(l) if !l.marker.is_empty() => format!("{} {body}", l.marker),
        _ => body,
    }
}

fn doc_view(me: &OfficeView, t: Theme, cx: &mut Context<OfficeView>) -> AnyElement {
    let Body::Doc(v) = &me.body else {
        return div().into_any_element();
    };
    let doc = v.doc.clone();
    let images = Rc::new(v.images.clone());
    let bar = div()
        .flex_none()
        .flex()
        .flex_row()
        .items_center()
        .gap_1()
        .px_3()
        .pb_2()
        .child(icon_button(
            "doc-copy",
            Icon::Copy,
            "Copy all the text",
            true,
            t,
            cx.listener(|this, _, _, cx| this.copy(cx)),
        ))
        .child(
            div()
                .flex_1()
                .text_xs()
                .text_color(t.muted)
                .child("Shown as text; the layout may differ from Word."),
        );
    div()
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .child(bar)
        .child(crate::scrollbar::list(
            "doc-blocks",
            list(v.list.clone(), move |ix, _, _| {
                let n = Rc::new(Cell::new(ix * 1000));
                let cx = DocCx {
                    doc: &doc,
                    images: &images,
                    t,
                    n,
                };
                div()
                    .w_full()
                    .px_3()
                    .pb_2()
                    .flex()
                    .flex_col()
                    .items_center()
                    .child(
                        div()
                            .w_full()
                            .max_w(px(PAGE_W))
                            .child(match doc.blocks.get(ix) {
                                Some(b) => block(b, &cx),
                                None => div().into_any_element(),
                            }),
                    )
                    .into_any_element()
            })
            .flex_1()
            .size_full(),
            &v.list,
        ))
        .into_any_element()
}

struct DocCx<'a> {
    doc: &'a Doc,
    images: &'a [Arc<Image>],
    t: Theme,
    /// Counts the clickable texts, for their ids.
    n: Rc<Cell<usize>>,
}

fn block(b: &Block, cx: &DocCx) -> AnyElement {
    match b {
        Block::PageBreak => div()
            .my_3()
            .h(px(1.))
            .w_full()
            .bg(cx.t.line_strong)
            .into_any_element(),
        Block::Para(p) => paragraph(p, cx),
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
                .my_1()
                .flex()
                .flex_col()
                .border_t_1()
                .border_l_1()
                .border_color(cx.t.line_strong)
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
                                .p_1()
                                .flex()
                                .flex_col()
                                .border_r_1()
                                .border_b_1()
                                .border_color(cx.t.line_strong)
                                .children(c.blocks.iter().map(|b| block(b, cx)))
                        }))
                }))
                .into_any_element()
        }
    }
}

fn paragraph(p: &Para, cx: &DocCx) -> AnyElement {
    let t = cx.t;
    let heading_scale = match p.heading {
        0 => 1.0,
        1 => 1.8,
        2 => 1.5,
        3 => 1.3,
        4 => 1.15,
        _ => 1.05,
    };
    // One size for the paragraph, from its runs (or the heading's).
    let size = p
        .runs
        .iter()
        .find_map(|r| r.size)
        .map_or(BODY_PX * heading_scale, |pt| {
            pt / cx.doc.base.max(1.0) * BODY_PX
        })
        .clamp(9.0, 56.0);
    // Pieces: text runs together, and pictures between them.
    let mut parts: Vec<AnyElement> = vec![];
    let mut text = String::new();
    let mut marks: Vec<(Range<usize>, HighlightStyle)> = vec![];
    let mut links: Vec<(Range<usize>, String)> = vec![];
    let flush = |text: &mut String,
                 marks: &mut Vec<(Range<usize>, HighlightStyle)>,
                 links: &mut Vec<(Range<usize>, String)>,
                 parts: &mut Vec<AnyElement>| {
        if text.is_empty() {
            return;
        }
        let styled = StyledText::new(std::mem::take(text)).with_highlights(std::mem::take(marks));
        let links = std::mem::take(links);
        let el = if links.is_empty() {
            styled.into_any_element()
        } else {
            let id = cx.n.get();
            cx.n.set(id + 1);
            let urls: Vec<String> = links.iter().map(|l| l.1.clone()).collect();
            InteractiveText::new(("doc-text", id), styled)
                .on_click(links.into_iter().map(|l| l.0).collect(), move |i, _, _| {
                    if let Some(u) = urls.get(i).filter(|u| openable(u)) {
                        let _ = ferry_core::platform::open_url(u);
                    }
                })
                .into_any_element()
        };
        parts.push(el);
    };
    for r in &p.runs {
        if let Some(pic) = &r.pic {
            flush(&mut text, &mut marks, &mut links, &mut parts);
            if let Some(image) = cx.images.get(pic.index) {
                let mut i = img(image.clone()).max_w_full();
                if let Some(w) = pic.width {
                    i = i.w(px(w.clamp(16.0, PAGE_W)));
                }
                parts.push(div().py_1().child(i).into_any_element());
            }
            continue;
        }
        let start = text.len();
        text.push_str(&r.text);
        let range = start..text.len();
        let bold = r.bold || p.heading > 0;
        let link = r.link.is_some();
        let colour: Option<Hsla> = link.then(|| t.accent.into());
        let line = |c: Option<Hsla>| {
            (r.underline || link).then_some(UnderlineStyle {
                thickness: px(1.),
                color: c,
                wavy: false,
            })
        };
        marks.push((
            range.clone(),
            HighlightStyle {
                color: colour,
                font_weight: bold.then_some(FontWeight::BOLD),
                font_style: r.italic.then_some(FontStyle::Italic),
                underline: line(colour),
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
    flush(&mut text, &mut marks, &mut links, &mut parts);
    // Tabs and line breaks come through as they are: text keeps its lines.
    let content = div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .text_size(px(size))
        .when(matches!(p.align, office::Align::Center), |d| {
            d.items_center().text_center()
        })
        .when(matches!(p.align, office::Align::Right), |d| {
            d.items_end().text_right()
        })
        .when(parts.is_empty(), |d| d.h(px(size * 0.8)))
        .children(parts);
    let indent = p.indent
        + p.list
            .as_ref()
            .map_or(0.0, |l| 22.0 * (l.level as f32 + 1.0));
    div()
        .w_full()
        .flex()
        .flex_row()
        .pl(px(indent))
        .pt(px(if p.heading > 0 { 10.0 } else { 2.0 }))
        .when_some(p.list.as_ref(), |d, l| {
            d.child(
                div()
                    .flex_none()
                    .w(px(24.))
                    .pr_1()
                    .text_size(px(size))
                    .text_color(t.muted)
                    .child(l.marker.clone()),
            )
        })
        .child(content)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferry_core::preview::office::{Cell as C, Run, Table, TableCell};

    fn sheet() -> Sheet {
        let c = |t: &str| C {
            text: t.into(),
            ..Default::default()
        };
        Sheet {
            name: "s".into(),
            rows: vec![vec![c("a"), c("b\tx")], vec![c("c"), c("d")]],
            cols: 2,
            ..Default::default()
        }
    }

    #[test]
    fn a_selection_copies_as_tab_separated_text() {
        let s = sheet();
        assert_eq!(tsv(&s, ((0, 0), (1, 1))), "a\tb x\nc\td");
        // Dragged backwards.
        assert_eq!(tsv(&s, ((1, 1), (0, 1))), "b x\nd");
        assert_eq!(range_name(((1, 1), (0, 0))), "A1:B2");
        assert_eq!(range_name(((2, 27), (2, 27))), "AB3");
    }

    #[test]
    fn columns_are_lettered_and_laid_out() {
        assert_eq!(col_name(0), "A");
        assert_eq!(col_name(25), "Z");
        assert_eq!(col_name(26), "AA");
        let st = layout(&sheet());
        assert_eq!(st.col_x.len(), 3);
        let (first, last) = visible(&st.col_x, 0.0, 10_000.0);
        assert_eq!((first, last), (0, 2));
        assert_eq!(with_commas(1234567), "1,234,567");
    }

    #[test]
    fn a_documents_text_is_copyable() {
        let run = |t: &str| Run {
            text: t.into(),
            ..Default::default()
        };
        let para = |t: &str| {
            Block::Para(Para {
                runs: vec![run(t)],
                ..Default::default()
            })
        };
        let cell = |t: &str| TableCell {
            blocks: vec![para(t)],
            span: 1,
        };
        let blocks = vec![
            para("Title"),
            Block::Table(Table {
                widths: vec![],
                rows: vec![vec![cell("a"), cell("b")]],
            }),
        ];
        assert_eq!(doc_text(&blocks), "Title\na\tb");
    }
}
