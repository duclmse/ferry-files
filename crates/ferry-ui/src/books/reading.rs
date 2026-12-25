//! The reading page: quiet colours of its own, in light or dark with the app, and scrolling on past
//! the end of a chapter (or back before its start) into the next (or previous) one. ← and → turn
//! the chapter too; Page Down and Space scroll a page, and turn at the end. A click leaves a caret
//! for typing (`typing.rs`), drawn in the accent colour: then the arrows (with ⌘ or ⌥ on a Mac,
//! Ctrl elsewhere), Home and End move it, and Space is typed.

use super::typing::Move;
use super::{BookView, Land, PICTURE, TEXT_KEY, TEXT_PX, list_depth, picture_block, resplice};
use gpui::{
    Context, Pixels, Rgba, ScrollEvent, SharedString, Window, div, list, prelude::*, px, rgb,
};
use std::rc::Rc;
use std::time::{Duration, Instant};

gpui::actions!(
    book_read,
    [
        NextChapter,
        PrevChapter,
        PageDown,
        PageUp,
        CopyText,
        SelectAllText,
        DeleteBack,
        DeleteForward,
        CaretLeft,
        CaretRight,
        CaretLineStart,
        CaretLineEnd,
        CaretUp,
        CaretDown,
        CaretWordLeft,
        CaretWordRight,
        CaretParagraphUp,
        CaretParagraphDown,
        CaretTop,
        CaretBottom,
        CutText,
        PasteText,
        UndoTyping,
        StopTyping,
        SelectLeft,
        SelectRight,
        SelectLineStart,
        SelectLineEnd,
        SelectUp,
        SelectDown,
        SelectWordLeft,
        SelectWordRight,
        SelectParagraphUp,
        SelectParagraphDown,
        SelectTop,
        SelectBottom
    ]
);
gpui::actions!(
    book,
    [
        FindInBook, SaveBook, NextMatch, PrevMatch, Bigger, Smaller, UsualSize, PrevName
    ]
);

/// Contents' Find and Replace in the names: ⇧↩ goes to the name found before.
pub(super) const NAMES: &str = "BookNames";

/// The whole book view's keys (the reading page's are `CONTEXT`'s).
pub(super) const BOOK: &str = "Book";

const CONTEXT: &str = "BookRead";
/// The reading page with a caret in it: the arrows, Home and End move it, and Space is typed.
const TYPING: &str = "BookType";

pub fn bind_keys(cx: &mut gpui::App) {
    let at = Some(CONTEXT);
    cx.bind_keys([
        crate::keys::key("right", NextChapter, at, cx),
        crate::keys::key("left", PrevChapter, at, cx),
        crate::keys::key("pagedown", PageDown, at, cx),
        crate::keys::key("space", PageDown, at, cx),
        crate::keys::key("pageup", PageUp, at, cx),
        crate::keys::key("shift-space", PageUp, at, cx),
        crate::keys::key("secondary-c", CopyText, at, cx),
        crate::keys::key("secondary-a", SelectAllText, at, cx),
        // Typing taken back leaves no caret; ⌘Z goes on taking it back.
        crate::keys::key("secondary-z", UndoTyping, at, cx),
    ]);
    let at = Some(TYPING);
    cx.bind_keys([
        crate::keys::key("pagedown", PageDown, at, cx),
        crate::keys::key("pageup", PageUp, at, cx),
        crate::keys::key("secondary-c", CopyText, at, cx),
        crate::keys::key("secondary-a", SelectAllText, at, cx),
        crate::keys::key("secondary-x", CutText, at, cx),
        crate::keys::key("secondary-v", PasteText, at, cx),
        crate::keys::key("secondary-z", UndoTyping, at, cx),
        crate::keys::key("backspace", DeleteBack, at, cx),
        crate::keys::key("delete", DeleteForward, at, cx),
        crate::keys::key("left", CaretLeft, at, cx),
        crate::keys::key("right", CaretRight, at, cx),
        crate::keys::key("escape", StopTyping, at, cx),
        crate::keys::key("home", CaretLineStart, at, cx),
        crate::keys::key("end", CaretLineEnd, at, cx),
        crate::keys::key("up", CaretUp, at, cx),
        crate::keys::key("down", CaretDown, at, cx),
        crate::keys::key("ctrl-left", CaretWordLeft, at, cx),
        crate::keys::key("ctrl-right", CaretWordRight, at, cx),
        crate::keys::key("ctrl-home", CaretTop, at, cx),
        crate::keys::key("ctrl-end", CaretBottom, at, cx),
    ]);
    // A Mac's, as in its text views: ⌘ to the line's ends (↑ and ↓: the chapter's), ⌥ by words
    // and paragraphs, and Ctrl-A and Ctrl-E. Elsewhere Ctrl-↑ and Ctrl-↓ go by paragraphs, and
    // Alt does what ⌘ does on a Mac.
    #[cfg(target_os = "macos")]
    cx.bind_keys([
        crate::keys::key("cmd-left", CaretLineStart, at, cx),
        crate::keys::key("cmd-right", CaretLineEnd, at, cx),
        crate::keys::key("ctrl-a", CaretLineStart, at, cx),
        crate::keys::key("ctrl-e", CaretLineEnd, at, cx),
        crate::keys::key("alt-left", CaretWordLeft, at, cx),
        crate::keys::key("alt-right", CaretWordRight, at, cx),
        crate::keys::key("alt-up", CaretParagraphUp, at, cx),
        crate::keys::key("alt-down", CaretParagraphDown, at, cx),
        crate::keys::key("cmd-up", CaretTop, at, cx),
        crate::keys::key("cmd-down", CaretBottom, at, cx),
    ]);
    #[cfg(not(target_os = "macos"))]
    cx.bind_keys([
        crate::keys::key("ctrl-up", CaretParagraphUp, at, cx),
        crate::keys::key("ctrl-down", CaretParagraphDown, at, cx),
        crate::keys::key("alt-left", CaretLineStart, at, cx),
        crate::keys::key("alt-right", CaretLineEnd, at, cx),
        crate::keys::key("alt-up", CaretTop, at, cx),
        crate::keys::key("alt-down", CaretBottom, at, cx),
    ]);
    // ⇧ with those keys selects, with a caret or a selection, which may go over several
    // paragraphs (and so out of typing).
    for at in [Some(TYPING), Some(CONTEXT)] {
        cx.bind_keys([
            crate::keys::key("shift-left", SelectLeft, at, cx),
            crate::keys::key("shift-right", SelectRight, at, cx),
            crate::keys::key("shift-up", SelectUp, at, cx),
            crate::keys::key("shift-down", SelectDown, at, cx),
            crate::keys::key("shift-home", SelectLineStart, at, cx),
            crate::keys::key("shift-end", SelectLineEnd, at, cx),
            crate::keys::key("shift-ctrl-left", SelectWordLeft, at, cx),
            crate::keys::key("shift-ctrl-right", SelectWordRight, at, cx),
            crate::keys::key("shift-ctrl-home", SelectTop, at, cx),
            crate::keys::key("shift-ctrl-end", SelectBottom, at, cx),
        ]);
        #[cfg(target_os = "macos")]
        cx.bind_keys([
            crate::keys::key("shift-cmd-left", SelectLineStart, at, cx),
            crate::keys::key("shift-cmd-right", SelectLineEnd, at, cx),
            crate::keys::key("shift-alt-left", SelectWordLeft, at, cx),
            crate::keys::key("shift-alt-right", SelectWordRight, at, cx),
            crate::keys::key("shift-alt-up", SelectParagraphUp, at, cx),
            crate::keys::key("shift-alt-down", SelectParagraphDown, at, cx),
            crate::keys::key("shift-cmd-up", SelectTop, at, cx),
            crate::keys::key("shift-cmd-down", SelectBottom, at, cx),
        ]);
        #[cfg(not(target_os = "macos"))]
        cx.bind_keys([
            crate::keys::key("shift-ctrl-up", SelectParagraphUp, at, cx),
            crate::keys::key("shift-ctrl-down", SelectParagraphDown, at, cx),
            crate::keys::key("shift-alt-left", SelectLineStart, at, cx),
            crate::keys::key("shift-alt-right", SelectLineEnd, at, cx),
            crate::keys::key("shift-alt-up", SelectTop, at, cx),
            crate::keys::key("shift-alt-down", SelectBottom, at, cx),
        ]);
    }
    let at = Some(BOOK);
    cx.bind_keys([
        crate::keys::key("cmd-f", FindInBook, at, cx),
        crate::keys::key("cmd-s", SaveBook, at, cx),
        crate::keys::key("cmd-g", NextMatch, at, cx),
        crate::keys::key("cmd-shift-g", PrevMatch, at, cx),
        crate::keys::key("shift-enter", PrevName, Some(NAMES), cx),
        crate::keys::key("cmd-=", Bigger, at, cx),
        crate::keys::key("cmd-+", Bigger, at, cx),
        crate::keys::key("cmd--", Smaller, at, cx),
        crate::keys::key("cmd-0", UsualSize, at, cx),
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

/// How far in each level of a list is.
const LEVEL: f32 = 22.0;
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
        // Another chapter, or this one read again: the selection's places would be wrong.
        self.sel = None;
        self.selecting = false;
        self.typing_state.reset();
        self.text = Rc::new(text.into_iter().map(|(h, w)| (h, w.into())).collect());
        let n = self.rows();
        if keep {
            resplice(&self.list, n);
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

    /// The blocks of the chapter shown that hold a match, and how many each holds.
    fn marked(&self) -> Vec<(usize, usize)> {
        let Some(m) = &self.marker else {
            return vec![];
        };
        self.text
            .iter()
            .enumerate()
            .filter(|(_, (h, _))| *h != PICTURE)
            .map(|(i, (_, w))| (i, m(w).len()))
            .filter(|(_, n)| *n > 0)
            .collect()
    }

    /// Scrolls to the block holding the chapter's match numbered `k` (None: the last one).
    pub(super) fn scroll_to_mark(&mut self, k: Option<usize>) {
        let marked = self.marked();
        let last = marked.last().map(|&(b, n)| (b, n - 1));
        let to = match k {
            None => last,
            Some(mut k) => marked
                .iter()
                .find_map(|&(b, n)| {
                    let here = (k < n).then_some((b, k));
                    k = k.saturating_sub(n);
                    here
                })
                .or(last),
        };
        if let Some(m) = to {
            self.go_mark(m);
        }
    }

    /// Makes match `j` of block `i` the current one, scrolling to its block unless that's in
    /// view already and was the current one's.
    fn go_mark(&mut self, (i, j): (usize, usize)) {
        let same = self.mark_at.is_some_and(|m| m.0 == i) && self.list.bounds_for_item(i).is_some();
        self.mark_at = Some((i, j));
        if !same {
            self.list.scroll_to(gpui::ListOffset {
                item_ix: i,
                offset_in_item: px(0.),
            });
        }
    }

    /// The next match (`dir` 1) or the one before (-1): after the last one gone to while its block
    /// is in view, else after the top of the page; past the chapter's, the next (or previous)
    /// chapter with one, round the book.
    pub(super) fn step_mark(&mut self, dir: i32, cx: &mut Context<Self>) {
        if self.mode == super::Mode::Source {
            self.step_source(dir, cx);
            return;
        }
        if self.marker.is_none() || self.hits.is_empty() {
            return;
        }
        let top = self.list.logical_scroll_top().item_ix;
        let from = self
            .mark_at
            .filter(|&(b, _)| self.list.bounds_for_item(b).is_some());
        // Every match of the chapter, in order: its block, and which of the block's it is.
        let all: Vec<(usize, usize)> = self
            .marked()
            .into_iter()
            .flat_map(|(b, n)| (0..n).map(move |j| (b, j)))
            .collect();
        let here = match (dir > 0, from) {
            (true, Some(m)) => all.iter().find(|&&a| a > m),
            (true, None) => all.iter().find(|&&a| a.0 >= top),
            (false, Some(m)) => all.iter().rev().find(|&&a| a < m),
            (false, None) => all.iter().rev().find(|&&a| a.0 < top),
        };
        if let Some(&m) = here {
            self.go_mark(m);
            cx.notify();
            return;
        }
        // Chapters with a match, in order; the one after (or before) this one, going round.
        let with: Vec<usize> = self
            .chapters
            .iter()
            .enumerate()
            .filter(|(_, c)| self.hits.iter().any(|h| h.path == c.path))
            .map(|(i, _)| i)
            .collect();
        let next = if dir > 0 {
            with.iter().find(|&&i| i > self.at).or(with.first())
        } else {
            with.iter().rev().find(|&&i| i < self.at).or(with.last())
        };
        let Some(&i) = next else {
            return;
        };
        if i == self.at {
            self.scroll_to_mark(if dir > 0 { Some(0) } else { None });
            cx.notify();
            return;
        }
        self.show(i, cx);
        if self.at == i {
            self.land = if dir > 0 {
                Land::FirstMark
            } else {
                Land::LastMark
            };
        }
    }

    /// Makes the reading text bigger (`by` > 0) or smaller, or (`by` 0) its usual size, and keeps
    /// the size.
    pub(super) fn text_size(&mut self, by: f32, cx: &mut Context<Self>) {
        self.text_px = if by == 0. {
            15.
        } else {
            (self.text_px + by).clamp(TEXT_PX.0, TEXT_PX.1)
        };
        let mut p = crate::settings::prefs(cx);
        p.sizes.insert(TEXT_KEY.to_string(), self.text_px);
        cx.set_global(p);
        cx.emit(super::BookEvent::Prefs);
        // The blocks are measured again at the new size.
        let n = self.list.item_count();
        resplice(&self.list, n);
        cx.notify();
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
        if dir < 0 {
            self.land = super::Land::End;
        }
    }

    fn wheel(&mut self, ev: &ScrollEvent, cx: &mut Context<Self>) {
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

    /// The reading page's menu: a bookmark where it was opened, and what copies its words.
    pub(super) fn page_menu_view(
        &self,
        t: crate::theme::Theme,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement> {
        use crate::icons::Icon;
        use crate::widgets::{menu_box, menu_item, separator};
        let (at, block) = self.page_menu?;
        let m = menu_box(t)
            .id("book-page-menu")
            .role(gpui::Role::Menu)
            .occlude()
            .child(menu_item(
                "page-bookmark",
                Icon::Plus,
                "Set bookmark here…",
                "",
                block.is_some(),
                t,
                cx.listener(move |this, _, window, cx| {
                    this.page_menu = None;
                    if let Some(b) = block {
                        this.start_bookmark_at(b, window, cx);
                    }
                    cx.notify();
                }),
            ))
            .child(separator(t))
            .child(menu_item(
                "page-copy",
                Icon::Copy,
                "Copy",
                crate::pane::keys("⌘C", "Ctrl+C"),
                self.sel.is_some_and(|s| !s.is_empty()),
                t,
                cx.listener(|this, _, _, cx| {
                    this.page_menu = None;
                    this.copy(cx);
                    cx.notify();
                }),
            ))
            .child(menu_item(
                "page-all",
                Icon::Text,
                "Select all",
                crate::pane::keys("⌘A", "Ctrl+A"),
                !self.text.is_empty(),
                t,
                cx.listener(|this, _, _, cx| {
                    this.page_menu = None;
                    this.select_all(cx);
                }),
            ))
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.page_menu = None;
                cx.notify();
            }));
        Some(gpui::deferred(
            gpui::anchored().position(at).snap_to_window().child(m),
        ))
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
        let (marker, size) = (self.marker.clone(), self.text_px);
        let mark = gpui::HighlightStyle {
            background_color: Some(if dark {
                gpui::rgba(0x9a7b0099).into()
            } else {
                gpui::rgba(0xffd54f99).into()
            }),
            ..Default::default()
        };
        // The match gone to: stronger, and orange, so it stands out from the others.
        let current = gpui::HighlightStyle {
            background_color: Some(if dark {
                gpui::rgba(0xe0761fcc).into()
            } else {
                gpui::rgba(0xff9632e6).into()
            }),
            ..Default::default()
        };
        let mark_at = self.mark_at;
        // The contents page's levels have lines down them, as a tree has.
        let tree = self
            .chapters
            .get(self.at)
            .is_some_and(|c| Some(&c.path) == self.toc_page.as_ref());
        let guide = crate::theme::theme(cx).line_strong;
        let chosen = gpui::HighlightStyle {
            background_color: Some(crate::theme::theme(cx).text_sel.into()),
            ..Default::default()
        };
        let (sel, spots) = (self.sel, self.spots.clone());
        spots.borrow_mut().clear();
        let view = cx.entity();
        let typing = self.typing();
        // The caret: only for a click without a drag, in the block it's in.
        let caret = sel.filter(|s| s.is_empty()).map(|s| s.focus);
        let composed = self
            .typing_at()
            .and_then(|(b, _)| Some((b, self.typing_state.marked()?)));
        let underline = gpui::HighlightStyle {
            underline: Some(gpui::UnderlineStyle {
                thickness: px(1.),
                ..Default::default()
            }),
            ..Default::default()
        };
        let (focus, caret_color) = (self.read_focus.clone(), crate::theme::theme(cx).accent);
        let input = typing.then(|| {
            let (focus, view) = (focus.clone(), view.clone());
            // Takes the keyboard's text (and the input method's) while there's a caret.
            gpui::canvas(
                |_, _, _| {},
                move |b, _, window, cx| {
                    window.handle_input(
                        &focus,
                        gpui::ElementInputHandler::new(b, view.clone()),
                        cx,
                    );
                },
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full()
        });
        div()
            .id("book-text")
            .key_context(if typing { TYPING } else { CONTEXT })
            .track_focus(&self.read_focus)
            .children(input)
            .on_action(cx.listener(|this, _: &DeleteBack, _, cx| this.delete_char(true, cx)))
            .on_action(cx.listener(|this, _: &DeleteForward, _, cx| this.delete_char(false, cx)))
            .on_action(
                cx.listener(|this, _: &SelectLeft, _, cx| this.select_by(Move::Char(true), cx)),
            )
            .on_action(
                cx.listener(|this, _: &SelectRight, _, cx| this.select_by(Move::Char(false), cx)),
            )
            .on_action(cx.listener(|this, _: &SelectLineStart, _, cx| {
                this.select_by(Move::LineEnd(true), cx)
            }))
            .on_action(cx.listener(|this, _: &SelectLineEnd, _, cx| {
                this.select_by(Move::LineEnd(false), cx)
            }))
            .on_action(
                cx.listener(|this, _: &SelectUp, _, cx| this.select_by(Move::Line(true), cx)),
            )
            .on_action(
                cx.listener(|this, _: &SelectDown, _, cx| this.select_by(Move::Line(false), cx)),
            )
            .on_action(
                cx.listener(|this, _: &SelectWordLeft, _, cx| this.select_by(Move::Word(true), cx)),
            )
            .on_action(
                cx.listener(|this, _: &SelectWordRight, _, cx| {
                    this.select_by(Move::Word(false), cx)
                }),
            )
            .on_action(cx.listener(|this, _: &SelectParagraphUp, _, cx| {
                this.select_by(Move::Paragraph(true), cx)
            }))
            .on_action(cx.listener(|this, _: &SelectParagraphDown, _, cx| {
                this.select_by(Move::Paragraph(false), cx)
            }))
            .on_action(
                cx.listener(|this, _: &SelectTop, _, cx| this.select_by(Move::Chapter(true), cx)),
            )
            .on_action(
                cx.listener(|this, _: &SelectBottom, _, cx| {
                    this.select_by(Move::Chapter(false), cx)
                }),
            )
            .on_action(cx.listener(|this, _: &CaretLeft, _, cx| this.move_caret(true, cx)))
            .on_action(cx.listener(|this, _: &CaretRight, _, cx| this.move_caret(false, cx)))
            .on_action(
                cx.listener(|this, _: &CaretLineStart, _, cx| {
                    this.move_by(Move::LineEnd(true), cx)
                }),
            )
            .on_action(
                cx.listener(|this, _: &CaretLineEnd, _, cx| this.move_by(Move::LineEnd(false), cx)),
            )
            .on_action(cx.listener(|this, _: &CaretUp, _, cx| this.move_by(Move::Line(true), cx)))
            .on_action(
                cx.listener(|this, _: &CaretDown, _, cx| this.move_by(Move::Line(false), cx)),
            )
            .on_action(
                cx.listener(|this, _: &CaretWordLeft, _, cx| this.move_by(Move::Word(true), cx)),
            )
            .on_action(
                cx.listener(|this, _: &CaretWordRight, _, cx| this.move_by(Move::Word(false), cx)),
            )
            .on_action(cx.listener(|this, _: &CaretParagraphUp, _, cx| {
                this.move_by(Move::Paragraph(true), cx)
            }))
            .on_action(cx.listener(|this, _: &CaretParagraphDown, _, cx| {
                this.move_by(Move::Paragraph(false), cx)
            }))
            .on_action(
                cx.listener(|this, _: &CaretTop, _, cx| this.move_by(Move::Chapter(true), cx)),
            )
            .on_action(
                cx.listener(|this, _: &CaretBottom, _, cx| this.move_by(Move::Chapter(false), cx)),
            )
            .on_action(cx.listener(|this, _: &CutText, _, cx| this.cut(cx)))
            .on_action(cx.listener(|this, _: &PasteText, _, cx| this.paste(cx)))
            .on_action(cx.listener(|this, _: &UndoTyping, _, cx| this.undo_typing(cx)))
            .on_action(cx.listener(|this, _: &StopTyping, _, cx| this.stop_typing(cx)))
            // A selection over several paragraphs closes to its edge first, as in typing.
            .on_action(cx.listener(|this, _: &NextChapter, _, cx| {
                if this.sel.is_some_and(|s| !s.is_empty()) {
                    this.move_caret(false, cx)
                } else {
                    this.turn(1, cx)
                }
            }))
            .on_action(cx.listener(|this, _: &PrevChapter, _, cx| {
                if this.sel.is_some_and(|s| !s.is_empty()) {
                    this.move_caret(true, cx)
                } else {
                    this.turn(-1, cx)
                }
            }))
            .on_action(cx.listener(|this, _: &PageDown, _, cx| this.page_key(1, cx)))
            .on_action(cx.listener(|this, _: &PageUp, _, cx| this.page_key(-1, cx)))
            .on_action(cx.listener(|this, _: &CopyText, _, cx| this.copy(cx)))
            .on_action(cx.listener(|this, _: &SelectAllText, _, cx| this.select_all(cx)))
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|this, ev: &gpui::MouseDownEvent, window: &mut Window, cx| {
                    window.focus(&this.read_focus, cx);
                    this.typing_state.reset();
                    this.press(ev.position, ev.modifiers.shift, ev.click_count, cx);
                }),
            )
            .on_mouse_down(
                gpui::MouseButton::Right,
                cx.listener(|this, ev: &gpui::MouseDownEvent, window: &mut Window, cx| {
                    cx.stop_propagation();
                    window.focus(&this.read_focus, cx);
                    this.page_menu = Some((ev.position, this.block_at(ev.position)));
                    cx.notify();
                }),
            )
            .on_mouse_move(
                cx.listener(|this, ev: &gpui::MouseMoveEvent, _, cx| this.drag(ev.position, cx)),
            )
            .on_mouse_up(
                gpui::MouseButton::Left,
                cx.listener(|this, _, _, cx| this.release(cx)),
            )
            .on_mouse_up_out(
                gpui::MouseButton::Left,
                cx.listener(|this, _, _, cx| this.release(cx)),
            )
            .on_scroll(cx.listener(|this, ev: &ScrollEvent, _, cx| this.wheel(ev, cx)))
            .size_full()
            .bg(p.bg)
            .text_color(p.fg)
            .text_size(px(size))
            .line_height(gpui::relative(1.55))
            .pt_4()
            .child(
                // Only the blocks in view (and a little around them) are built and laid out.
                crate::scrollbar::list(
                    "book-blocks",
                    list(self.list.clone(), move |i, _, _| {
                        let last = i + 1 == total;
                        // Each row has its own space below it, as a list has no gap.
                        // The page's margins are the rows', so the scroll bar is past the
                        // words, at the page's edge.
                        let row = div().px(px(20.)).pb(px(if last { 60. } else { 12. }));
                        if let Some((h, words)) = text.get(i) {
                            if *h == PICTURE {
                                return row
                                    .child(picture_block(pictures.get(words.as_ref())))
                                    .into_any_element();
                            }
                            // A list in a list is further in.
                            let deep = list_depth(*h).saturating_sub(1);
                            return row
                                .relative()
                                .children((0..deep).filter(|_| tree).map(|k| {
                                    div()
                                        .absolute()
                                        .top_0()
                                        .bottom_0()
                                        .left(px(26. + LEVEL * f32::from(k)))
                                        .w(px(1.))
                                        .bg(guide)
                                }))
                                .child(
                                    div()
                                        .pl(px(LEVEL * f32::from(deep)))
                                        .when((1..=6).contains(h), |d| {
                                            d.font_weight(gpui::FontWeight::BOLD)
                                                .line_height(gpui::relative(1.3))
                                                .text_size(px(size
                                                    * match h {
                                                        1 => 22. / 15.,
                                                        2 => 19. / 15.,
                                                        _ => 16. / 15.,
                                                    }))
                                        })
                                        .cursor_text()
                                        .child({
                                            let marks: Vec<_> =
                                                marker.as_ref().map_or(vec![], |m| {
                                                    m(words)
                                                        .into_iter()
                                                        .enumerate()
                                                        .map(|(j, (a, b))| {
                                                            let on = mark_at == Some((i, j));
                                                            (a..b, if on { current } else { mark })
                                                        })
                                                        .collect()
                                                });
                                            let chosen = sel
                                                .and_then(|s| s.range(i, words.len()))
                                                .map(|r| (r, chosen));
                                            let lined: Vec<_> = composed
                                                .clone()
                                                .filter(|(b, _)| *b == i)
                                                .map(|(_, r)| (r, underline))
                                                .into_iter()
                                                .collect();
                                            let lights: Vec<_> =
                                                gpui::combine_highlights(marks, chosen).collect();
                                            let text = super::prose(words.clone()).with_highlights(
                                                gpui::combine_highlights(lights, lined),
                                            );
                                            let layout = text.layout();
                                            let spots = spots.clone();
                                            let here = caret.filter(|c| c.0 == i).map(|c| c.1);
                                            let focus = focus.clone();
                                            div().relative().child(text).child(
                                                // Where the words are on screen, for the mouse,
                                                // and the caret, while the page has the keys.
                                                gpui::canvas(
                                                    {
                                                        let layout = layout.clone();
                                                        move |b, _, _| {
                                                            spots
                                                                .borrow_mut()
                                                                .insert(i, (b, layout));
                                                        }
                                                    },
                                                    move |_, _, window, _| {
                                                        let Some(at) = here else {
                                                            return;
                                                        };
                                                        if !focus.is_focused(window) {
                                                            return;
                                                        }
                                                        if let Some(c) = layout.caret_at(at) {
                                                            // A little past the line both ways,
                                                            // so it reads as the line's height.
                                                            let out = c.size.height * 0.1;
                                                            let x = c.left() - px(1.);
                                                            let c = crate::text_field::caret_bounds(
                                                                x,
                                                                x,
                                                                c.top() - out,
                                                                c.size.height + out * 2.,
                                                                window.scale_factor(),
                                                            );
                                                            window.paint_quad(gpui::fill(
                                                                c,
                                                                caret_color,
                                                            ));
                                                        }
                                                    },
                                                )
                                                .absolute()
                                                .top_0()
                                                .left_0()
                                                .size_full(),
                                            )
                                        }),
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
                    &self.list,
                ),
            )
            .into_any_element()
    }
}
