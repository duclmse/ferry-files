//! The hex view: any file's bytes, 16 to a row (where, in hex, and as text). Only the rows in
//! sight are drawn, and only the pieces of the file under them read, wherever it's scrolled to.

use crate::text_field::{FieldEvent, TextField};
use crate::theme::{theme, MONO};
use ferry_core::device::Device;
use gpui::{
    div, prelude::*, px, uniform_list, Context, Entity, ListHorizontalSizingBehavior,
    ScrollStrategy, SharedString, Subscription, UniformListScrollHandle, Window,
};
use std::collections::{HashMap, HashSet, VecDeque};
use std::ops::Range;
use std::sync::Arc;

/// A row's height, in px.
const ROW_H: f32 = 16.0;
/// The piece of a file read at a time, and how many are kept.
const CHUNK: u64 = 64 * 1024;
const CHUNKS_KEPT: usize = 16;
/// The most rows listed at once (16 MB of the file): a list taller than this loses its place
/// to rounding. Past it, going to an offset moves the rows listed.
const WINDOW: u64 = 1 << 20;

pub struct HexView {
    dev: Arc<Device>,
    path: String,
    size: u64,
    /// The first row listed (see `WINDOW`).
    base: u64,
    chunks: HashMap<u64, Arc<Vec<u8>>>,
    /// The chunks in the order read, to drop the oldest.
    order: VecDeque<u64>,
    reading: HashSet<u64>,
    /// The offset gone to, marked.
    mark: Option<u64>,
    goto: Entity<TextField>,
    scroll: UniformListScrollHandle,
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
            base: 0,
            chunks: HashMap::new(),
            order: VecDeque::new(),
            reading: HashSet::new(),
            mark: None,
            goto,
            scroll: UniformListScrollHandle::new(),
            error: None,
            _sub: sub,
        }
    }

    fn rows(&self) -> u64 {
        self.size.div_ceil(16)
    }

    /// How many rows are listed from `base`.
    fn listed(&self) -> u64 {
        self.rows().saturating_sub(self.base).min(WINDOW)
    }

    fn go_to(&mut self, at: u64, cx: &mut Context<Self>) {
        let row = at / 16;
        if row < self.base || row >= self.base + WINDOW {
            // Its row in the middle of the rows listed, where it can.
            let last_base = self.rows().saturating_sub(WINDOW);
            self.base = row.saturating_sub(WINDOW / 2).min(last_base);
        }
        self.mark = Some(at);
        self.scroll
            .scroll_to_item((row - self.base) as usize, ScrollStrategy::Center);
        cx.notify();
    }

    /// Reads the chunk `n` in the background, unless it's here or being read.
    fn want(&mut self, n: u64, cx: &mut Context<Self>) {
        if self.chunks.contains_key(&n) || !self.reading.insert(n) {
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

    fn bytes_of(&self, row: u64) -> Option<&[u8]> {
        let at = row * 16;
        let chunk = self.chunks.get(&(at / CHUNK))?;
        let from = (at % CHUNK) as usize;
        let to = (from + 16).min(chunk.len());
        chunk.get(from..to)
    }
}

impl Render for HexView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let digits = format!("{:x}", self.size.saturating_sub(1)).len().max(8);
        let listed = self.listed();
        let note = if listed < self.rows() {
            let from = self.base * 16;
            Some(format!(
                "Showing bytes 0x{from:x} to 0x{:x} of 0x{:x}: go to an offset for the rest.",
                (from + listed * 16).min(self.size),
                self.size
            ))
        } else {
            None
        };
        let list = uniform_list(
            "hex-rows",
            listed as usize,
            cx.processor(move |this, range: Range<usize>, _, cx| {
                let t = theme(cx);
                let base = this.base;
                // The chunks under the rows in sight, read when they aren't here yet.
                if let (Some(a), Some(b)) = (range.clone().next(), range.clone().last()) {
                    let (first, last) = ((base + a as u64) * 16, (base + b as u64) * 16 + 15);
                    for n in first / CHUNK..=last.min(this.size.saturating_sub(1)) / CHUNK {
                        this.want(n, cx);
                    }
                }
                range
                    .map(|i| {
                        let row = base + i as u64;
                        let at = row * 16;
                        let bytes = this.bytes_of(row).unwrap_or(&[]);
                        let (off, hex, text) = row_text(at, bytes, digits);
                        let marked = this.mark.filter(|m| m / 16 == row);
                        // The font is on each row: `uniform_list` lays its rows out
                        // without its own text style.
                        div()
                            .id(i)
                            .h(px(ROW_H))
                            .font_family(MONO)
                            .text_xs()
                            .px_3()
                            .flex()
                            .flex_row()
                            .gap_4()
                            .whitespace_nowrap()
                            .when(marked.is_some(), |d| d.bg(t.selected))
                            .child(div().text_color(t.subtle).child(off))
                            .child(div().child(SharedString::from(hex)))
                            .child(div().text_color(t.muted).child(text))
                    })
                    .collect()
            }),
        )
        // Rows wider than a narrow preview scroll sideways.
        .with_horizontal_sizing_behavior(ListHorizontalSizingBehavior::Unconstrained)
        .track_scroll(self.scroll.clone())
        .flex_1()
        .py_1();
        div()
            .size_full()
            .flex()
            .flex_col()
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
                        d.child(div().text_xs().text_color(t.danger).child(e))
                    })
                    .when_some(note, |d, n| {
                        d.child(div().text_xs().text_color(t.subtle).child(n))
                    }),
            )
            .child(list)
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
}
