//! Typing on the reading page: a click in a paragraph (or heading) puts a caret there, and what's
//! typed, deleted, cut or pasted changes that block's words in the chapter's XHTML
//! (`Book::edit_words`), only the words changed being spliced in, so its markup keeps its bytes.
//! Words that span blocks, or a block the chapter's text doesn't show as one, are changed in
//! Raw content instead. ⌘Z takes back a burst of typing at a time.

use super::select::Sel;
use super::{BookView, PICTURE};
use crate::text_field::{byte_of_utf16, composing_selection};
use gpui::{Bounds, Context, EntityInputHandler, Pixels, Point, UTF16Selection, Window};
use std::ops::Range;
use std::time::{Duration, Instant};

/// Typing after a pause this long, or in another block, is taken back by its own ⌘Z.
const BURST: Duration = Duration::from_millis(1500);
/// How many bursts ⌘Z can take back.
const UNDO_MAX: usize = 100;

/// What typing on the page keeps: the input method's text being composed (bytes in the caret's
/// block), the chapters as they were before each burst, and where the last burst was.
#[derive(Default)]
pub(super) struct Typing {
    marked: Option<Range<usize>>,
    undo: Vec<(String, String)>,
    last: Option<(usize, Instant)>,
    /// Where ↑ and ↓ keep the caret across lines: the x it started from.
    column: Option<Pixels>,
}

impl Typing {
    pub fn marked(&self) -> Option<Range<usize>> {
        self.marked.clone()
    }

    /// The chapter at `path` (every one, for None) was changed another way (Raw content,
    /// Replace): taking typing back would take that back too, so it can't be.
    pub fn forget(&mut self, path: Option<&str>) {
        self.undo
            .retain(|(p, _)| path.is_some_and(|path| p != path));
        self.last = None;
    }

    /// The caret moved by the mouse, or the chapter shown again: nothing's being composed, and
    /// what's typed next is a burst of its own.
    pub fn reset(&mut self) {
        self.marked = None;
        self.last = None;
        self.column = None;
    }
}

/// Words with their spaces collapsed, as the chapter's blocks are compared.
fn collapsed(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn utf16_len(s: &str) -> usize {
    s.chars().map(char::len_utf16).sum()
}

/// A move of the caret, `true` being back (or up).
#[derive(Clone, Copy)]
pub(super) enum Move {
    /// A character along, into the block before or after at an edge.
    Char(bool),
    /// To the start or end of the line it's on (as wrapped).
    LineEnd(bool),
    /// A line up or down, keeping across from where it was.
    Line(bool),
    Word(bool),
    /// To the start or end of its paragraph, or the one before or after at an edge.
    Paragraph(bool),
    /// To the chapter's first words or its last.
    Chapter(bool),
}

impl Move {
    fn back(self) -> bool {
        match self {
            Move::Char(b) | Move::LineEnd(b) | Move::Line(b) | Move::Word(b) => b,
            Move::Paragraph(b) | Move::Chapter(b) => b,
        }
    }
}

/// The place before `at` (a character back), or after it.
fn step(s: &str, at: usize, back: bool) -> usize {
    if back {
        s[..at]
            .chars()
            .next_back()
            .map_or(at, |c| at - c.len_utf8())
    } else {
        s[at..].chars().next().map_or(at, |c| at + c.len_utf8())
    }
}

impl BookView {
    /// The block a caret or a selection within one block is in, and the selected bytes.
    pub(super) fn typing_at(&self) -> Option<(usize, Range<usize>)> {
        let s = self.sel?;
        if s.anchor.0 != s.focus.0 {
            return None;
        }
        let b = s.anchor.0;
        let (kind, words) = self.text.get(b)?;
        if *kind == PICTURE {
            return None;
        }
        let len = words.len();
        let (a, f) = (s.anchor.1.min(len), s.focus.1.min(len));
        Some((b, a.min(f)..a.max(f)))
    }

    /// Which of the blocks with the same words block `b` is (from 0), and how many there are: how
    /// the book finds it in the chapter's XHTML.
    pub(super) fn nth_same(&self, b: usize) -> (usize, usize) {
        let want = collapsed(self.words(b));
        let same: Vec<usize> = self
            .text
            .iter()
            .enumerate()
            .filter(|(_, (k, w))| *k != PICTURE && collapsed(w) == want)
            .map(|(i, _)| i)
            .collect();
        (same.iter().position(|&i| i == b).unwrap_or(0), same.len())
    }

    /// Whether the page takes typing: there's a caret, or words selected in one block.
    pub(super) fn typing(&self) -> bool {
        self.mode == super::Mode::Read && self.typing_at().is_some()
    }

    /// Puts `with` in place of `r` (bytes) in block `b`'s words, in the book and on the page;
    /// the caret goes after it, or (`mark`) the input method's text is kept as composed, its
    /// caret at `inner` (UTF-16, within `with`).
    fn put(
        &mut self,
        b: usize,
        r: Range<usize>,
        with: &str,
        mark: Option<Option<Range<usize>>>,
        cx: &mut Context<Self>,
    ) {
        let (Some(book), Some(ch)) = (self.book.clone(), self.chapters.get(self.at).cloned())
        else {
            return;
        };
        let Some(old) = self.text.get(b).map(|t| t.1.to_string()) else {
            return;
        };
        // A paragraph's words are one line: a line break typed or pasted is a space.
        let with = with.replace(['\n', '\r', '\t'], " ");
        let mut new = old.clone();
        new.replace_range(r.clone(), &with);
        let nth = self.nth_same(b);
        let now = Instant::now();
        let new_burst = self
            .typing_state
            .last
            .is_none_or(|(lb, t)| lb != b || now - t > BURST);
        let before = new_burst
            .then(|| book.borrow().text(&ch.path).ok())
            .flatten();
        let done = book.borrow_mut().edit_words(&ch.path, &old, nth, &new);
        if let Err(e) = done {
            self.typing_state.marked = None;
            self.note = Some((e.to_string(), true));
            cx.notify();
            return;
        }
        if let Some(src) = before {
            let undo = &mut self.typing_state.undo;
            undo.push((ch.path.clone(), src));
            if undo.len() > UNDO_MAX {
                undo.remove(0);
            }
        }
        self.typing_state.last = Some((b, now));
        std::rc::Rc::make_mut(&mut self.text)[b].1 = new.into();
        self.list.splice(b..b + 1, 1);
        let start = r.start;
        let (sel, marked) = match mark {
            Some(inner) => (
                composing_selection(start, &with, inner),
                (!with.is_empty()).then(|| start..start + with.len()),
            ),
            None => (start + with.len()..start + with.len(), None),
        };
        self.typing_state.marked = marked;
        self.typing_state.column = None;
        self.sel = Some(Sel {
            anchor: (b, sel.start),
            focus: (b, sel.end),
        });
        self.note = None;
        if self.find.is_some() {
            self.search_soon(cx);
        }
        cx.notify();
    }

    /// Typing over a selection that spans blocks isn't done here: it says so, and nothing
    /// changes.
    fn one_block(&mut self, cx: &mut Context<Self>) -> Option<(usize, Range<usize>)> {
        let at = self.typing_at();
        if at.is_none() && self.sel.is_some_and(|s| !s.is_empty()) {
            self.note = Some((
                "Select words within one paragraph to type over them.".into(),
                true,
            ));
            cx.notify();
        }
        at
    }

    /// Backspace (`back`) or Delete: the words selected, else a character.
    pub(super) fn delete_char(&mut self, back: bool, cx: &mut Context<Self>) {
        let Some((b, r)) = self.one_block(cx) else {
            return;
        };
        let r = if r.is_empty() {
            let words = &self.text[b].1;
            let other = step(words, r.start, back);
            r.start.min(other)..r.start.max(other)
        } else {
            r
        };
        if !r.is_empty() {
            self.put(b, r, "", None, cx);
        }
    }

    /// ← and →: the caret a character along, on into the block before or after at an edge; a
    /// selection closes to its edge.
    pub(super) fn move_caret(&mut self, back: bool, cx: &mut Context<Self>) {
        let Some(s) = self.sel else {
            return;
        };
        let to = if !s.is_empty() {
            self.edge(back)
        } else {
            let (b, i) = s.focus;
            let j = step(self.words(b), i.min(self.words(b).len()), back);
            if j != i {
                (b, j)
            } else {
                self.over_edge(b, back).unwrap_or((b, i))
            }
        };
        self.caret_to(to, None, cx);
    }

    /// The other keys that move the caret: to a line's ends, a line up or down, by words, by
    /// paragraphs and to the chapter's ends. From a selection, they start at its edge that way.
    pub(super) fn move_by(&mut self, m: Move, cx: &mut Context<Self>) {
        if self.sel.is_none() {
            return;
        }
        let (to, column) = self.moved(m, self.edge(m.back()));
        self.caret_to(to, column, cx);
    }

    /// ⇧ with a key that moves the caret: the selection's moving end goes that way, its other
    /// end staying where it was; from a caret, it starts there.
    pub(super) fn select_by(&mut self, m: Move, cx: &mut Context<Self>) {
        let Some(s) = self.sel else {
            return;
        };
        let (to, column) = self.moved(m, s.focus);
        self.typing_state.marked = None;
        self.typing_state.column = column;
        self.sel = Some(Sel {
            anchor: s.anchor,
            focus: to,
        });
        if to.0 != s.focus.0 {
            self.list.scroll_to_reveal_item(to.0);
        }
        cx.notify();
    }

    /// Where `m` takes a place, and the column to keep for the next ↑ or ↓.
    fn moved(&self, m: Move, (b, i): (usize, usize)) -> ((usize, usize), Option<Pixels>) {
        let len = self.words(b).len();
        let i = i.min(len);
        let mut column = None;
        let to = match m {
            Move::Char(back) => {
                let j = step(self.words(b), i, back);
                if j != i {
                    (b, j)
                } else {
                    self.over_edge(b, back).unwrap_or((b, i))
                }
            }
            Move::LineEnd(back) => {
                let r = self.line_of(b, i).map_or(0..len, |(_, r, _)| r);
                (b, if back { r.start } else { r.end })
            }
            Move::Line(up) => {
                let layout = self.spots.borrow().get(&b).map(|s| s.1.clone());
                let x = self
                    .typing_state
                    .column
                    .or_else(|| Some(layout.as_ref()?.caret_at(i)?.left()));
                column = x;
                let here = layout.as_ref().zip(x).and_then(|(l, x)| {
                    let (k, _, n) = l.line_of(i)?;
                    let k = if up { k.checked_sub(1)? } else { k + 1 };
                    (k < n).then(|| l.index_on_line(k, x)).flatten()
                });
                match here {
                    Some(j) => (b, j),
                    None => match self.next_text(b, up) {
                        Some(k) => {
                            let line = if up { usize::MAX } else { 0 };
                            let j = self
                                .spots
                                .borrow()
                                .get(&k)
                                .zip(x)
                                .and_then(|(s, x)| s.1.index_on_line(line, x));
                            (k, j.unwrap_or(if up { self.words(k).len() } else { 0 }))
                        }
                        // On the first line or the last, it goes to that end.
                        None => (b, if up { 0 } else { len }),
                    },
                }
            }
            Move::Word(back) => {
                let j = crate::text_field::word_edge(self.words(b), i, !back);
                if j != i {
                    (b, j)
                } else {
                    self.over_edge(b, back).unwrap_or((b, i))
                }
            }
            Move::Paragraph(back) => {
                if back && i > 0 {
                    (b, 0)
                } else if !back && i < len {
                    (b, len)
                } else {
                    match self.next_text(b, back) {
                        Some(k) => (k, if back { 0 } else { self.words(k).len() }),
                        None => (b, i),
                    }
                }
            }
            Move::Chapter(back) => {
                let k = if back {
                    (0..self.text.len()).find(|&k| self.text[k].0 != PICTURE)
                } else {
                    (0..self.text.len())
                        .rev()
                        .find(|&k| self.text[k].0 != PICTURE)
                };
                k.map_or((b, i), |k| (k, if back { 0 } else { self.words(k).len() }))
            }
        };
        (to, column)
    }

    /// The caret at `to`, in view; `column` kept for the next ↑ or ↓.
    fn caret_to(&mut self, to: (usize, usize), column: Option<Pixels>, cx: &mut Context<Self>) {
        let from = self.sel.map(|s| s.focus.0);
        self.typing_state.marked = None;
        self.typing_state.column = column;
        self.sel = Some(Sel {
            anchor: to,
            focus: to,
        });
        if from != Some(to.0) {
            self.list.scroll_to_reveal_item(to.0);
        }
        cx.notify();
    }

    /// A block's words ("" for a picture or none).
    fn words(&self, b: usize) -> &str {
        self.text.get(b).map_or("", |t| t.1.as_ref())
    }

    /// The selection's edge that way (`back`: the one nearer the start), or the caret.
    fn edge(&self, back: bool) -> (usize, usize) {
        let Some(s) = self.sel else {
            return (0, 0);
        };
        let (a, f) = (s.anchor, s.focus);
        if back == (a <= f) {
            a
        } else {
            f
        }
    }

    /// The next block of words before or after block `b`, past any pictures.
    fn next_text(&self, b: usize, back: bool) -> Option<usize> {
        if back {
            (0..b).rev().find(|&k| self.text[k].0 != PICTURE)
        } else {
            (b + 1..self.text.len()).find(|&k| self.text[k].0 != PICTURE)
        }
    }

    /// Past the edge of block `b`: the near end of the next block of words that way.
    fn over_edge(&self, b: usize, back: bool) -> Option<(usize, usize)> {
        let k = self.next_text(b, back)?;
        Some((k, if back { self.words(k).len() } else { 0 }))
    }

    /// The line (as last drawn) byte `i` of block `b` is on.
    fn line_of(&self, b: usize, i: usize) -> Option<(usize, Range<usize>, usize)> {
        self.spots.borrow().get(&b)?.1.line_of(i)
    }

    pub(super) fn cut(&mut self, cx: &mut Context<Self>) {
        let Some((b, r)) = self.one_block(cx) else {
            return;
        };
        if r.is_empty() {
            return;
        }
        self.copy(cx);
        self.put(b, r, "", None, cx);
    }

    pub(super) fn paste(&mut self, cx: &mut Context<Self>) {
        let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) else {
            return;
        };
        if let Some((b, r)) = self.one_block(cx) {
            self.put(b, r, &text, None, cx);
        }
    }

    /// ⌘Z: the chapter as it was before the last burst of typing.
    pub(super) fn undo_typing(&mut self, cx: &mut Context<Self>) {
        let Some((path, src)) = self.typing_state.undo.pop() else {
            return;
        };
        self.typing_state.last = None;
        self.typing_state.marked = None;
        let Some(book) = self.book.clone() else {
            return;
        };
        if let Err(e) = book.borrow_mut().set_source(&path, &src) {
            self.note = Some((e.to_string(), true));
            cx.notify();
            return;
        }
        if let Some(i) = self.chapters.iter().position(|c| c.path == path) {
            self.show(i, cx);
        }
        if self.find.is_some() {
            self.search_soon(cx);
        }
        cx.notify();
    }

    /// Esc: no caret.
    pub(super) fn stop_typing(&mut self, cx: &mut Context<Self>) {
        self.sel = None;
        self.typing_state.marked = None;
        cx.notify();
    }

    /// Where bytes `r` of block `b` are on screen, as last drawn.
    fn bounds_of(&self, b: usize, r: Range<usize>) -> Option<Bounds<Pixels>> {
        let spots = self.spots.borrow();
        let (_, layout) = spots.get(&b)?;
        let a = layout.caret_at(r.start)?;
        let e = layout.caret_at(r.end).filter(|e| e.top() == a.top());
        Some(match e {
            Some(e) => Bounds::from_corners(a.origin, e.bottom_right()),
            None => a,
        })
    }

    fn utf16_in(&self, b: usize, at: usize) -> usize {
        self.text
            .get(b)
            .map_or(0, |t| utf16_len(&t.1[..at.min(t.1.len())]))
    }

    fn bytes_in(&self, b: usize, r: &Range<usize>) -> Range<usize> {
        let words = self.text.get(b).map_or("", |t| t.1.as_ref());
        byte_of_utf16(words, r.start)..byte_of_utf16(words, r.end)
    }
}

/// The input method sees the caret's block as the text being edited.
impl EntityInputHandler for BookView {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        actual: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let (b, _) = self.typing_at()?;
        let r = self.bytes_in(b, &range);
        actual.replace(self.utf16_in(b, r.start)..self.utf16_in(b, r.end));
        Some(self.text[b].1[r].to_string())
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let s = self.sel?;
        let (b, r) = self.typing_at()?;
        Some(UTF16Selection {
            range: self.utf16_in(b, r.start)..self.utf16_in(b, r.end),
            reversed: s.focus < s.anchor,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        let (b, _) = self.typing_at()?;
        let m = self.typing_state.marked.as_ref()?;
        Some(self.utf16_in(b, m.start)..self.utf16_in(b, m.end))
    }

    fn unmark_text(&mut self, _: &mut Window, _: &mut Context<Self>) {
        self.typing_state.marked = None;
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((b, sel)) = self.one_block(cx) else {
            return;
        };
        let r = range
            .map(|r| self.bytes_in(b, &r))
            .or(self.typing_state.marked.clone())
            .unwrap_or(sel);
        self.put(b, r, text, None, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        new_selected: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((b, sel)) = self.one_block(cx) else {
            return;
        };
        let r = range
            .map(|r| self.bytes_in(b, &r))
            .or(self.typing_state.marked.clone())
            .unwrap_or(sel);
        self.put(b, r, text, Some(new_selected), cx);
    }

    fn bounds_for_range(
        &mut self,
        range: Range<usize>,
        _: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let (b, _) = self.typing_at()?;
        let r = self.bytes_in(b, &range);
        self.bounds_of(b, r)
    }

    fn character_index_for_point(
        &mut self,
        p: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        let (b, _) = self.typing_at()?;
        let spots = self.spots.borrow();
        let (_, layout) = spots.get(&b)?;
        let i = match layout.index_for_position(p) {
            Ok(i) | Err(i) => i,
        };
        drop(spots);
        Some(self.utf16_in(b, i))
    }
}
