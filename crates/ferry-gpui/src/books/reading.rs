//! The reading page (the Tauri app's `src/app/reading.rs`): quiet colours of its own, in light
//! or dark with the app, and scrolling on past the end of a chapter (or back before its start)
//! into the next (or previous) one. ← and → turn the chapter too; Page Down and Space scroll a
//! page, and turn at the end.

use super::{picture_block, BookView, PICTURE};
use gpui::{
    div, list, prelude::*, px, rgb, Context, Pixels, Rgba, ScrollWheelEvent, SharedString, Window,
};
use std::rc::Rc;
use std::time::{Duration, Instant};

gpui::actions!(book_read, [NextChapter, PrevChapter, PageDown, PageUp]);

const CONTEXT: &str = "BookRead";

pub fn bind_keys(cx: &mut gpui::App) {
    let at = Some(CONTEXT);
    cx.bind_keys([
        gpui::KeyBinding::new("right", NextChapter, at),
        gpui::KeyBinding::new("left", PrevChapter, at),
        gpui::KeyBinding::new("pagedown", PageDown, at),
        gpui::KeyBinding::new("space", PageDown, at),
        gpui::KeyBinding::new("pageup", PageUp, at),
        gpui::KeyBinding::new("shift-space", PageUp, at),
    ]);
}

/// Background, text and quiet text: each pair is over 6:1.
struct Page {
    bg: Rgba,
    fg: Rgba,
    quiet: Rgba,
}

fn page(dark: bool) -> Page {
    if dark {
        Page {
            bg: rgb(0x1c1c1e),
            fg: rgb(0xe6e6e6),
            quiet: rgb(0xa1a1a6),
        }
    } else {
        Page {
            bg: rgb(0xfbfaf7),
            fg: rgb(0x1d1d1f),
            quiet: rgb(0x5f5f63),
        }
    }
}

/// How far to scroll on, past the end, to turn to the next chapter.
const TURN: f32 = 240.0;
/// A pause this long between scrolls starts a new one: scrolling that only just reached the
/// end (a flick still gliding) doesn't turn the chapter.
const PAUSE: Duration = Duration::from_millis(250);

/// Scrolling at an edge: when the last scroll was, the way it is armed to turn (0: not), and
/// how far it has gone on past the edge.
#[derive(Default)]
pub(super) struct Wheel {
    last: Option<Instant>,
    armed: i32,
    sum: f32,
}

impl BookView {
    /// The blocks of the chapter, and a row at the end for the next chapter, as the list's items.
    fn rows(&self) -> usize {
        self.text.len() + usize::from(self.chapters.get(self.at + 1).is_some())
    }

    /// Puts a chapter's blocks in the list: from its top, or (`keep`) where it was scrolled.
    pub(super) fn set_text(&mut self, text: Vec<(u8, String)>, keep: bool) {
        let old = self.list.item_count();
        self.text = Rc::new(text.into_iter().map(|(h, w)| (h, w.into())).collect());
        let n = self.rows();
        if keep {
            self.list.splice(0..old, n);
        } else {
            self.list.reset(n);
        }
    }

    /// Scrolls the list to its end: a huge offset in the last row is held at the bottom.
    pub(super) fn scroll_to_end(&mut self) {
        let n = self.list.item_count();
        if n > 0 {
            self.list.scroll_to(gpui::ListOffset {
                item_ix: n - 1,
                offset_in_item: px(1.0e7),
            });
        }
    }

    /// How far the end of the last row is below the page's bottom; None while it isn't drawn
    /// (so it's more than a screen or two away).
    fn below(&self) -> Option<Pixels> {
        let n = self.list.item_count();
        let last = self.list.bounds_for_item(n.checked_sub(1)?)?;
        Some((last.bottom() - self.list.viewport_bounds().bottom()).max(Pixels::ZERO))
    }

    /// Whether the page is scrolled to its end (`dir` 1) or its start (-1).
    fn at_edge(&self, dir: i32) -> bool {
        if dir > 0 {
            self.below().is_some_and(|d| d <= px(2.))
        } else {
            let top = self.list.logical_scroll_top();
            top.item_ix == 0 && top.offset_in_item <= px(2.)
        }
    }

    /// The next chapter (`dir` 1) or the previous one (-1); the previous one shown from its end.
    pub(super) fn turn(&mut self, dir: i32, cx: &mut Context<Self>) {
        let to = self.at as isize + dir as isize;
        if to < 0 || to as usize >= self.chapters.len() {
            return;
        }
        self.wheel = Wheel::default();
        self.show(to as usize, cx);
        // The chapter is read in the background: it's scrolled to its end when it's in.
        self.land_at_end = dir < 0;
    }

    fn wheel(&mut self, ev: &ScrollWheelEvent, cx: &mut Context<Self>) {
        let dy = ev.delta.pixel_delta(px(16.)).y;
        if dy == Pixels::ZERO {
            return;
        }
        let now = Instant::now();
        let gap = self.wheel.last.replace(now).map(|l| now - l);
        // Down the page is a negative delta.
        let dir = if dy < Pixels::ZERO { 1 } else { -1 };
        if !self.at_edge(dir) {
            self.wheel.armed = 0;
            return;
        }
        if self.wheel.armed != dir {
            if gap.is_some_and(|g| g < PAUSE) {
                return;
            }
            self.wheel.armed = dir;
            self.wheel.sum = 0.;
        }
        self.wheel.sum += f32::from(dy).abs();
        if self.wheel.sum >= TURN {
            self.turn(dir, cx);
        }
    }

    /// Page Down (`dir` 1) or Page Up (-1): a page less a little, or at the end, the chapter.
    fn page_key(&mut self, dir: i32, cx: &mut Context<Self>) {
        if self.at_edge(dir) {
            self.turn(dir, cx);
            return;
        }
        let h = self.list.viewport_bounds().size.height - px(40.);
        // Not past the end, where the list would show a blank.
        let by = if dir > 0 {
            self.below().map_or(h, |d| d.min(h))
        } else {
            h
        };
        self.list.scroll_by(by * dir as f32);
        cx.notify();
    }

    /// The chapter's text on its page, and a line at the end to the next chapter.
    pub(super) fn read_view(&self, dark: bool, cx: &mut Context<Self>) -> gpui::AnyElement {
        let p = page(dark);
        let next: Option<SharedString> = self.chapters.get(self.at + 1).map(|c| {
            if c.label.trim().is_empty() {
                ferry_core::device::basename(&c.path).to_string().into()
            } else {
                c.label.clone().into()
            }
        });
        let (text, pictures, total) = (self.text.clone(), self.pictures.clone(), self.rows());
        let view = cx.entity();
        div()
            .id("book-text")
            .key_context(CONTEXT)
            .track_focus(&self.read_focus)
            .on_action(cx.listener(|this, _: &NextChapter, _, cx| this.turn(1, cx)))
            .on_action(cx.listener(|this, _: &PrevChapter, _, cx| this.turn(-1, cx)))
            .on_action(cx.listener(|this, _: &PageDown, _, cx| this.page_key(1, cx)))
            .on_action(cx.listener(|this, _: &PageUp, _, cx| this.page_key(-1, cx)))
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|this, _, window: &mut Window, _| window.focus(&this.read_focus)),
            )
            .on_scroll_wheel(cx.listener(|this, ev: &ScrollWheelEvent, _, cx| this.wheel(ev, cx)))
            .size_full()
            .bg(p.bg)
            .text_color(p.fg)
            .text_size(px(15.))
            .line_height(gpui::relative(1.55))
            .pt_4()
            .px(px(20.))
            .child(
                // Only the blocks in view (and a little around them) are built and laid out.
                list(self.list.clone(), move |i, _, _| {
                    let last = i + 1 == total;
                    // Each row has its own space below it, as a list has no gap.
                    let row = div().pb(px(if last { 60. } else { 12. }));
                    if let Some((h, words)) = text.get(i) {
                        if *h == PICTURE {
                            return row
                                .child(picture_block(pictures.get(words.as_ref())))
                                .into_any_element();
                        }
                        return row
                            .child(
                                div()
                                    .when(*h > 0, |d| {
                                        d.font_weight(gpui::FontWeight::BOLD)
                                            .line_height(gpui::relative(1.3))
                                            .text_size(px(match h {
                                                1 => 22.,
                                                2 => 19.,
                                                _ => 16.,
                                            }))
                                    })
                                    .child(words.clone()),
                            )
                            .into_any_element();
                    }
                    let label = next.clone().unwrap_or_default();
                    let view = view.clone();
                    row.child(
                        div()
                            .mt(px(36.))
                            .pt_3()
                            .border_t_1()
                            .border_color(p.quiet)
                            .flex()
                            .flex_row()
                            .flex_wrap()
                            .justify_center()
                            .gap_1()
                            .text_size(px(13.))
                            .text_color(p.quiet)
                            .child("Next chapter:")
                            .child(
                                div()
                                    .id("book-next-note")
                                    .cursor_pointer()
                                    .underline()
                                    .child(label)
                                    .on_click(move |_, _, cx| {
                                        view.update(cx, |this, cx| this.turn(1, cx))
                                    }),
                            ),
                    )
                    .into_any_element()
                })
                .size_full(),
            )
            .into_any_element()
    }
}
