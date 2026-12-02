//! The reading page (the Tauri app's `src/app/reading.rs`): quiet colours of its own, in light
//! or dark with the app, and scrolling on past the end of a chapter (or back before its start)
//! into the next (or previous) one. ← and → turn the chapter too; Page Down and Space scroll a
//! page, and turn at the end.

use super::{picture_block, BookView, PICTURE};
use gpui::{div, prelude::*, px, rgb, Context, Pixels, Rgba, ScrollWheelEvent, Window};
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
    /// Whether the page is scrolled to its end (`dir` 1) or its start (-1).
    fn at_edge(&self, dir: i32) -> bool {
        let y = self.scroll.offset().y;
        if dir > 0 {
            y <= -self.scroll.max_offset().height + px(2.)
        } else {
            y >= px(-2.)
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
        if dir < 0 {
            self.scroll.scroll_to_bottom();
        }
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
        let h = self.scroll.bounds().size.height - px(40.);
        let max = self.scroll.max_offset().height;
        let mut o = self.scroll.offset();
        o.y = (o.y - h * dir as f32).clamp(-max, Pixels::ZERO);
        self.scroll.set_offset(o);
        cx.notify();
    }

    /// The chapter's text on its page, and a line at the end to the next chapter.
    pub(super) fn read_view(&self, dark: bool, cx: &mut Context<Self>) -> gpui::AnyElement {
        let p = page(dark);
        let next = self.chapters.get(self.at + 1).map(|c| {
            if c.label.trim().is_empty() {
                ferry_core::device::basename(&c.path).to_string()
            } else {
                c.label.clone()
            }
        });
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
            .track_scroll(&self.scroll)
            .size_full()
            .overflow_y_scroll()
            .bg(p.bg)
            .text_color(p.fg)
            .text_size(px(15.))
            .line_height(gpui::relative(1.55))
            .pt_4()
            .px(px(20.))
            .pb(px(60.))
            .flex()
            .flex_col()
            .gap_3()
            .children(self.text.iter().map(|(h, words)| {
                if *h == PICTURE {
                    return picture_block(self.pictures.get(words));
                }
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
                    .child(words.clone())
                    .into_any_element()
            }))
            .when_some(next, |d, label| {
                d.child(
                    div()
                        .mt(px(48.))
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
                                .on_click(cx.listener(|this, _, _, cx| this.turn(1, cx))),
                        ),
                )
            })
            .into_any_element()
    }
}
