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
    }
}

/// Words with their spaces collapsed, as the chapter's blocks are compared.
fn collapsed(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn utf16_len(s: &str) -> usize {
    s.chars().map(char::len_utf16).sum()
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
        let want = collapsed(&old);
        let same: Vec<usize> = self
            .text
            .iter()
            .enumerate()
            .filter(|(_, (k, w))| *k != PICTURE && collapsed(w) == want)
            .map(|(i, _)| i)
            .collect();
        let nth = same.iter().position(|&i| i == b).unwrap_or(0);
        let now = Instant::now();
        let new_burst = self
            .typing_state
            .last
            .is_none_or(|(lb, t)| lb != b || now - t > BURST);
        let before = new_burst
            .then(|| book.borrow().text(&ch.path).ok())
            .flatten();
        let done = book
            .borrow_mut()
            .edit_words(&ch.path, &old, (nth, same.len()), &new);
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
        self.typing_state.marked = None;
        let to = if !s.is_empty() {
            let (a, f) = (s.anchor, s.focus);
            if back == (a <= f) {
                a
            } else {
                f
            }
        } else {
            let (b, i) = s.focus;
            let words = self.text.get(b).map_or("", |t| t.1.as_ref());
            let j = step(words, i.min(words.len()), back);
            if j != i {
                (b, j)
            } else {
                // Past the edge: the next block of words that way.
                let next = if back {
                    (0..b).rev().find(|&k| self.text[k].0 != PICTURE)
                } else {
                    (b + 1..self.text.len()).find(|&k| self.text[k].0 != PICTURE)
                };
                match next {
                    Some(k) => (k, if back { self.text[k].1.len() } else { 0 }),
                    None => (b, i),
                }
            }
        };
        self.sel = Some(Sel {
            anchor: to,
            focus: to,
        });
        cx.notify();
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
