//! The hex view: any file's bytes, 16 to a row (where, in hex, and as text). Only the rows in
//! sight are drawn, and only the pieces of the file under them read, wherever it's scrolled to.
//! The scroll bar stands for the whole file: the rows are placed by their number (`top`), not
//! by a list's height, so a huge file scrolls as a small one does.

use crate::text_field::{FieldEvent, TextField};
use crate::theme::{theme, MONO};
use ferry_core::device::Device;
use gpui::{
    canvas, div, prelude::*, px, Bounds, ClipboardItem, Context, Entity, FocusHandle, KeyDownEvent,
    MouseButton, MouseDownEvent, MouseMoveEvent, Pixels, SharedString, Subscription, Window,
};
use std::cell::Cell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::rc::Rc;
use std::sync::Arc;

/// A row's height, in px.
const ROW_H: f32 = 16.0;
/// The piece of a file read at a time, and how many are kept.
const CHUNK: u64 = 64 * 1024;
const CHUNKS_KEPT: usize = 16;
/// The most bytes copied at once.
const COPY_MAX: u64 = 4 * 1024 * 1024;
/// The scroll bar's width, and its thumb's least length.
const BAR_W: f32 = 10.0;
const THUMB_MIN: f32 = 24.0;

/// Which of the two columns of bytes a selection was made in: it's copied as that.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Side {
    Hex,
    Text,
}

pub struct HexView {
    dev: Arc<Device>,
    path: String,
    size: u64,
    /// The row at the top of the view, and the part of a row scrolled but not yet a whole one.
    top: u64,
    carry: f32,
    chunks: HashMap<u64, Arc<Vec<u8>>>,
    /// The chunks in the order read, to drop the oldest.
    order: VecDeque<u64>,
    reading: HashSet<u64>,
    /// The offset gone to, marked.
    mark: Option<u64>,
    /// The bytes selected (the first picked and the last, either way round) and where.
    sel: Option<(u64, u64, Side)>,
    selecting: bool,
    /// The scroll bar's thumb being dragged, by how far into it it was taken.
    dragging: Option<f32>,
    goto: Entity<TextField>,
    focus: FocusHandle,
    /// Where the rows are drawn, as last laid out.
    area: Rc<Cell<Bounds<Pixels>>>,
    error: Option<String>,
    _sub: Subscription,
}

/// An offset typed to go to: hex (with 0x, or with a letter in it) or a number.
pub fn parse_offset(s: &str) -> Option<u64> {
    let s = s.trim().replace(['_', ' '], "").to_lowercase();
    if s.is_empty() {
        return None;
    }
    if let Some(h) = s.strip_prefix("0x") {
        u64::from_str_radix(h, 16).ok()
    } else if s.chars().all(|c| c.is_ascii_digit()) {
        s.parse().ok()
    } else {
        u64::from_str_radix(&s, 16).ok()
    }
}

/// One row: its offset (as wide as the file's last one needs), the bytes in hex with a gap after
/// eight, and the bytes as text, with `.` for what isn't printable.
pub fn row_text(at: u64, bytes: &[u8], digits: usize) -> (String, String, String) {
    let mut hex = String::with_capacity(50);
    for i in 0..16 {
        if i == 8 {
            hex.push(' ');
        }
        match bytes.get(i) {
            Some(b) => hex.push_str(&format!("{b:02x} ")),
            None => hex.push_str("   "),
        }
    }
    let text = bytes
        .iter()
        .map(|&b| {
            if (0x20..0x7f).contains(&b) {
                b as char
            } else {
                '.'
            }
        })
        .collect();
    (format!("{at:0digits$x}"), hex, text)
}

/// The most the first row can be: the view's rows then end at the file's last.
pub fn max_top(rows: u64, view: u64) -> u64 {
    rows.saturating_sub(view)
}

/// The top row after scrolling `by` rows (up is negative), kept within the file.
pub fn scroll_by(top: u64, by: i64, rows: u64, view: u64) -> u64 {
    let to = if by < 0 {
        top.saturating_sub(by.unsigned_abs())
    } else {
        top.saturating_add(by as u64)
    };
    to.min(max_top(rows, view))
}

/// The scroll bar's thumb for a track `track` tall: where it starts and how long it is. Its
/// length is the share of the file in view, and its place the share above the view.
pub fn thumb(rows: u64, view: u64, top: u64, track: f32) -> (f32, f32) {
    if rows == 0 || view >= rows {
        return (0.0, track);
    }
    let len = (track * view as f32 / rows as f32).clamp(THUMB_MIN.min(track), track);
    let room = track - len;
    let at = room * top as f32 / max_top(rows, view) as f32;
    (at.clamp(0.0, room), len)
}

/// The top row for a thumb whose start is at `at` in a track `track` tall (the other way round
/// from `thumb`).
pub fn top_at(rows: u64, view: u64, at: f32, track: f32) -> u64 {
    let (_, len) = thumb(rows, view, 0, track);
    let room = track - len;
    if room <= 0.0 {
        return 0;
    }
    let share = (at / room).clamp(0.0, 1.0) as f64;
    ((share * max_top(rows, view) as f64).round() as u64).min(max_top(rows, view))
}

/// "1f0 of 1.2 MB": where the top row starts and how big the file is.
pub fn readout(top: u64, size: u64) -> String {
    format!("{:x} of {}", top * 16, crate::folder::human_size(size))
}

/// The top row after a key, or None when the key isn't a move: ↑ ↓, PageUp, PageDown (a view
/// less one row), Space (a page on), Home and End.
pub fn key_top(key: &str, shift: bool, top: u64, rows: u64, view: u64) -> Option<u64> {
    let page = view.saturating_sub(1).max(1) as i64;
    Some(match key {
        "up" => scroll_by(top, -1, rows, view),
        "down" => scroll_by(top, 1, rows, view),
        "pageup" => scroll_by(top, -page, rows, view),
        "pagedown" => scroll_by(top, page, rows, view),
        "space" => scroll_by(top, if shift { -page } else { page }, rows, view),
        "home" => 0,
        "end" => max_top(rows, view),
        _ => return None,
    })
}

/// The bytes between two picked ones, first to last, either way round.
pub fn span(a: u64, b: u64) -> (u64, u64) {
    (a.min(b), a.max(b))
}

/// Bytes as copied: hex as "41 42", or as the text column shows them.
pub fn copy_text(bytes: &[u8], side_text: bool) -> String {
    if side_text {
        bytes
            .iter()
            .map(|&b| {
                if (0x20..0x7f).contains(&b) {
                    b as char
                } else {
                    '.'
                }
            })
            .collect()
    } else {
        bytes
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<Vec<_>>()
            .join(" ")
    }
}

impl HexView {
    pub fn new(dev: Arc<Device>, path: String, size: u64, cx: &mut Context<Self>) -> Self {
        let goto = cx.new(|cx| {
            let mut f = TextField::new("", 0..0, cx);
            f.set_hint("Go to offset (0x1F0 or 496)");
            f
        });
        let sub = cx.subscribe(&goto, |this, _, ev: &FieldEvent, cx| match ev {
            FieldEvent::Submit(text) => match parse_offset(text) {
                Some(at) if at < this.size.max(1) => {
                    this.error = None;
                    this.go_to(at, cx);
                }
                Some(_) => {
                    this.error = Some(format!(
                        "The file is {} bytes (0x{:x}): type an offset below that.",
                        this.size, this.size
                    ));
                    cx.notify();
                }
                None => {
                    this.error = Some("Type an offset as a number (496) or in hex (0x1F0).".into());
                    cx.notify();
                }
            },
            FieldEvent::Cancel => {
                this.mark = None;
                this.error = None;
                cx.notify();
            }
            FieldEvent::Changed(_) => {}
        });
        HexView {
            dev,
            path,
            size,
            top: 0,
            carry: 0.0,
            chunks: HashMap::new(),
            order: VecDeque::new(),
            reading: HashSet::new(),
            mark: None,
            sel: None,
            selecting: false,
            dragging: None,
            goto,
            focus: cx.focus_handle(),
            area: Rc::new(Cell::new(Bounds::default())),
            error: None,
            _sub: sub,
        }
    }

    fn rows(&self) -> u64 {
        self.size.div_ceil(16)
    }

    /// How many rows the view holds (one more than fit whole, for the one cut off).
    fn view_rows(&self) -> u64 {
        let h = f32::from(self.area.get().size.height);
        if h <= 0.0 {
            return 30;
        }
        (h / ROW_H).ceil() as u64
    }

    fn go_to(&mut self, at: u64, cx: &mut Context<Self>) {
        let (rows, view) = (self.rows(), self.view_rows());
        self.top = (at / 16).saturating_sub(view / 2).min(max_top(rows, view));
        self.mark = Some(at);
        cx.notify();
    }

    fn scroll_rows(&mut self, by: i64, cx: &mut Context<Self>) {
        self.top = scroll_by(self.top, by, self.rows(), self.view_rows());
        cx.notify();
    }

    /// Reads the chunk `n` in the background, unless it's here or being read, or a read failed
    /// (it's asked for again by Try again).
    fn want(&mut self, n: u64, cx: &mut Context<Self>) {
        if self.error.is_some() || self.chunks.contains_key(&n) || !self.reading.insert(n) {
            return;
        }
        let (dev, path) = (self.dev.clone(), self.path.clone());
        let start = n * CHUNK;
        let len = CHUNK.min(self.size.saturating_sub(start));
        cx.spawn(async move |this, cx| {
            let got = cx
                .background_executor()
                .spawn(async move { dev.read_range(&path, start, len) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.reading.remove(&n);
                match got {
                    Ok(b) => {
                        // A file that ends sooner than listed: its end is where the bytes stop.
                        if (b.len() as u64) < len {
                            this.size = start + b.len() as u64;
                        }
                        this.chunks.insert(n, Arc::new(b));
                        this.order.push_back(n);
                        while this.order.len() > CHUNKS_KEPT {
                            if let Some(old) = this.order.pop_front() {
                                this.chunks.remove(&old);
                            }
                        }
                    }
                    Err(e) => this.error = Some(format!("Couldn't read the file: {e}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Forgets the error and what was read, to read what's in view again.
    fn retry(&mut self, cx: &mut Context<Self>) {
        self.error = None;
        self.reading.clear();
        self.chunks.clear();
        self.order.clear();
        cx.notify();
    }

    fn bytes_of(&self, row: u64) -> Option<&[u8]> {
        let at = row * 16;
        let chunk = self.chunks.get(&(at / CHUNK))?;
        let from = (at % CHUNK) as usize;
        let to = (from + 16).min(chunk.len());
        chunk.get(from..to)
    }

    /// Copies the selected bytes (the first `COPY_MAX`) in the form of the column picked in.
    fn copy(&mut self, cx: &mut Context<Self>) {
        let Some((a, b, side)) = self.sel else {
            return;
        };
        let (from, to) = span(a, b);
        let len = (to + 1 - from)
            .min(COPY_MAX)
            .min(self.size.saturating_sub(from));
        let (dev, path) = (self.dev.clone(), self.path.clone());
        cx.spawn(async move |this, cx| {
            let got = cx
                .background_executor()
                .spawn(async move { dev.read_range(&path, from, len) })
                .await;
            let _ = this.update(cx, |this, cx| match got {
                Ok(bytes) => {
                    cx.write_to_clipboard(ClipboardItem::new_string(copy_text(
                        &bytes,
                        side == Side::Text,
                    )));
                }
                Err(e) => {
                    this.error = Some(format!("Couldn't read the file: {e}"));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn keys(&mut self, ev: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let k = &ev.keystroke;
        if k.modifiers.platform {
            match k.key.as_str() {
                "c" => self.copy(cx),
                "a" if self.size > 0 => {
                    self.sel = Some((0, self.size - 1, Side::Hex));
                    cx.notify();
                }
                _ => return,
            }
            cx.stop_propagation();
            return;
        }
        if let Some(top) = key_top(
            k.key.as_str(),
            k.modifiers.shift,
            self.top,
            self.rows(),
            self.view_rows(),
        ) {
            self.top = top;
            cx.stop_propagation();
            cx.notify();
        }
    }

    /// A byte picked at `at`, in `side`'s column: it starts a selection, or with `extend`, ends it.
    fn pick(&mut self, at: u64, side: Side, extend: bool, cx: &mut Context<Self>) {
        match (&mut self.sel, extend) {
            (Some((_, b, _)), true) => *b = at,
            _ => self.sel = Some((at, at, side)),
        }
        cx.notify();
    }

    /// The scroll bar's track, as (top, height) in the window.
    fn track(&self) -> (f32, f32) {
        let b = self.area.get();
        (f32::from(b.origin.y), f32::from(b.size.height))
    }

    fn drag_bar(&mut self, y: f32, grab: f32, cx: &mut Context<Self>) {
        let (top, h) = self.track();
        self.top = top_at(self.rows(), self.view_rows(), y - top - grab, h);
        cx.notify();
    }
}

impl Render for HexView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        if self.size == 0 {
            return crate::widgets::empty_state(crate::icons::Icon::File, "Empty", None, t)
                .into_any_element();
        }
        let digits = format!("{:x}", self.size.saturating_sub(1)).len().max(8);
        let (rows, view) = (self.rows(), self.view_rows());
        self.top = self.top.min(max_top(rows, view));
        // The chunks under the rows in sight (and the next one), read when they aren't here yet.
        let last_row = (self.top + view).min(rows.saturating_sub(1));
        for n in (self.top * 16 / CHUNK)..=(last_row * 16 / CHUNK + 1).min((self.size - 1) / CHUNK)
        {
            self.want(n, cx);
        }
        let sel = self.sel.map(|(a, b, side)| (span(a, b), side));
        let mark = self.mark;
        let mut body = div().flex().flex_col().overflow_hidden().size_full();
        for row in self.top..(self.top + view).min(rows) {
            let at = row * 16;
            let bytes = self.bytes_of(row).unwrap_or(&[]).to_vec();
            let (off, _, text) = crate::hex::row_text(at, &bytes, digits);
            // A byte selected shows in both columns; the copy is as the column picked in.
            let picked = |i: u64| sel.is_some_and(|((a, b), _)| (a..=b).contains(&(at + i)));
            let mut hex_cells = div().flex().flex_row().gap(px(6.));
            let mut text_cells = div().flex().flex_row().text_color(t.muted);
            for (i, ch) in (0..16u64).zip(text.chars().map(Some).chain(std::iter::repeat(None))) {
                let hit = at + i;
                let listed = hit < self.size;
                let on = listed && picked(i);
                hex_cells = hex_cells.child(
                    div()
                        .id(("hx", row * 16 + i))
                        .w(px(15.))
                        .when(i == 8, |d| d.ml_2())
                        .when(on, |d| d.bg(t.selected))
                        .when(listed, |d| {
                            d.on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _: &MouseDownEvent, window, cx| {
                                    window.focus(&this.focus);
                                    this.selecting = true;
                                    this.pick(hit, Side::Hex, false, cx);
                                }),
                            )
                            .on_mouse_move(cx.listener(
                                move |this, _: &MouseMoveEvent, _, cx| {
                                    if this.selecting {
                                        this.pick(hit, Side::Hex, true, cx);
                                    }
                                },
                            ))
                        })
                        .child(match bytes.get(i as usize) {
                            Some(b) => SharedString::from(format!("{b:02x}")),
                            None => SharedString::from(""),
                        }),
                );
                if let Some(c) = ch {
                    let on = listed && picked(i);
                    text_cells = text_cells.child(
                        div()
                            .id(("tx", row * 16 + i))
                            .w(px(7.))
                            .when(on, |d| d.bg(t.selected))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _: &MouseDownEvent, window, cx| {
                                    window.focus(&this.focus);
                                    this.selecting = true;
                                    this.pick(hit, Side::Text, false, cx);
                                }),
                            )
                            .on_mouse_move(cx.listener(move |this, _: &MouseMoveEvent, _, cx| {
                                if this.selecting {
                                    this.pick(hit, Side::Text, true, cx);
                                }
                            }))
                            .child(c.to_string()),
                    );
                }
            }
            let marked = mark.is_some_and(|m| m / 16 == row);
            // The font is on each row, as a list lays its rows out without its own text style.
            body = body.child(
                div()
                    .h(px(ROW_H))
                    .flex_none()
                    .font_family(MONO)
                    .text_xs()
                    .px_3()
                    .flex()
                    .flex_row()
                    .gap_4()
                    .whitespace_nowrap()
                    .when(marked, |d| d.bg(t.selected))
                    .child(div().text_color(t.subtle).child(off))
                    .child(hex_cells)
                    .child(text_cells),
            );
        }
        let (_, track_h) = self.track();
        let (thumb_at, thumb_len) = thumb(rows, view, self.top, track_h);
        let area = self.area.clone();
        let dragging = self.dragging.is_some();
        let bar = div()
            .id("hex-bar")
            .absolute()
            .top_0()
            .bottom_0()
            .right_0()
            .w(px(BAR_W))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, ev: &MouseDownEvent, _, cx| {
                    // On the track, the thumb's middle goes where it was pressed.
                    let (top, h) = this.track();
                    let (_, len) = thumb(this.rows(), this.view_rows(), 0, h);
                    let (at, _) = thumb(this.rows(), this.view_rows(), this.top, h);
                    let y = f32::from(ev.position.y) - top;
                    let grab = if y >= at && y <= at + len {
                        y - at
                    } else {
                        len / 2.0
                    };
                    this.dragging = Some(grab);
                    this.drag_bar(f32::from(ev.position.y), grab, cx);
                }),
            )
            .child(
                div()
                    .absolute()
                    .right(px(2.))
                    .w(px(6.))
                    .top(px(thumb_at))
                    .h(px(thumb_len))
                    .rounded(px(3.))
                    .bg(if dragging { t.muted } else { t.line_strong }),
            );
        let readout = readout(self.top, self.size);
        div()
            .id("hex-view")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::keys))
            .size_full()
            .flex()
            .flex_col()
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, _| {
                    this.selecting = false;
                    this.dragging = None;
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _, _, _| {
                    this.selecting = false;
                    this.dragging = None;
                }),
            )
            .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, _, cx| {
                if let Some(grab) = this.dragging {
                    this.drag_bar(f32::from(ev.position.y), grab, cx);
                }
            }))
            .child(
                div()
                    .flex_none()
                    .px_3()
                    .pb_2()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(self.goto.clone())
                    .when_some(self.error.clone(), |d, e| {
                        d.child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap_2()
                                .child(div().text_xs().text_color(t.danger).child(e))
                                .child(crate::widgets::word_button(
                                    "hex-retry",
                                    None,
                                    "Try again",
                                    false,
                                    t,
                                    cx.listener(|this, _, _, cx| this.retry(cx)),
                                )),
                        )
                    })
                    .child(div().text_xs().text_color(t.subtle).child(readout)),
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .py_1()
                    .on_scroll_wheel(cx.listener(|this, ev: &gpui::ScrollWheelEvent, _, cx| {
                        let dy = f32::from(ev.delta.pixel_delta(px(ROW_H)).y);
                        this.carry -= dy / ROW_H;
                        let whole = this.carry.trunc();
                        this.carry -= whole;
                        if whole != 0.0 {
                            this.scroll_rows(whole as i64, cx);
                        }
                    }))
                    .child(
                        canvas(move |b, _, _| area.set(b), |_, _, _, _| {})
                            .absolute()
                            .size_full(),
                    )
                    .child(body)
                    .child(bar),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offsets_are_read_as_typed() {
        assert_eq!(parse_offset("496"), Some(496));
        assert_eq!(parse_offset("0x1F0"), Some(496));
        assert_eq!(parse_offset("1f0"), Some(496));
        assert_eq!(parse_offset(" 1_000 "), Some(1000));
        assert_eq!(parse_offset("zz"), None);
        assert_eq!(parse_offset(""), None);
    }

    #[test]
    fn a_row_is_hex_and_text() {
        let (off, hex, text) = row_text(0x20, b"AB\0", 8);
        assert_eq!(off, "00000020");
        assert!(hex.starts_with("41 42 00 "));
        assert_eq!(hex.len(), 16 * 3 + 1);
        assert_eq!(text, "AB.");
    }

    #[test]
    fn the_scroll_bar_stands_for_the_whole_file() {
        // A 1 GB file: 64 Mi rows, 40 in view, in a 400 px track.
        let rows = (1u64 << 30) / 16;
        let (at, len) = thumb(rows, 40, 0, 400.0);
        assert_eq!((at, len), (0.0, THUMB_MIN));
        let (at, len) = thumb(rows, 40, max_top(rows, 40), 400.0);
        assert!((at + len - 400.0).abs() < 0.01);
        // A thumb halfway down is half the file.
        let top = top_at(rows, 40, (400.0 - THUMB_MIN) / 2.0, 400.0);
        assert!(top.abs_diff(rows / 2) < 40, "{top}");
        // A file that fits has no room to move.
        assert_eq!(thumb(10, 40, 0, 400.0), (0.0, 400.0));
        assert_eq!(top_at(10, 40, 100.0, 400.0), 0);
    }

    #[test]
    fn scrolling_stays_inside_the_file() {
        assert_eq!(scroll_by(5, -10, 100, 20), 0);
        assert_eq!(scroll_by(75, 10, 100, 20), 80);
        assert_eq!(scroll_by(0, 3, 100, 20), 3);
        assert_eq!(max_top(5, 20), 0);
    }

    #[test]
    fn keys_move_by_rows_and_pages() {
        let k = |key, top| key_top(key, false, top, 100, 21);
        assert_eq!(k("down", 0), Some(1));
        assert_eq!(k("up", 0), Some(0));
        assert_eq!(k("pagedown", 0), Some(20));
        assert_eq!(k("space", 10), Some(30));
        assert_eq!(key_top("space", true, 30, 100, 21), Some(10));
        assert_eq!(k("home", 50), Some(0));
        assert_eq!(k("end", 0), Some(79));
        assert_eq!(k("a", 0), None);
    }

    #[test]
    fn the_readout_says_where_and_how_big() {
        assert_eq!(readout(0x1f, 1_258_291), "1f0 of 1.2 MB");
        assert_eq!(readout(0, 0), "0 of 0 B");
    }

    #[test]
    fn a_selection_copies_as_hex_or_as_text() {
        assert_eq!(span(9, 3), (3, 9));
        assert_eq!(copy_text(b"A\x00z", false), "41 00 7a");
        assert_eq!(copy_text(b"A\x00z", true), "A.z");
    }
}
