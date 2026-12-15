//! The reading place a book's views hand on: the preview to the book opened from it and back, and
//! the reading page to Raw content and back. Kept for the run, by the book's path
//! (`ferry_core::books::place` finds the words again in the other view).

use super::{BookView, Mode};
use ferry_core::books::place::{find, key, xhtml_words};
use gpui::{px, App, Context, ListOffset, SharedString};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;

/// A chapter (its path in the book), the run of words at the top of the view, and how far
/// through the chapter's words that is (0 to 1).
#[derive(Clone, Debug, PartialEq)]
pub struct Place {
    pub chapter: String,
    pub key: Vec<String>,
    pub frac: f32,
}

thread_local! {
    static PLACES: RefCell<HashMap<String, (u64, Place)>> = RefCell::new(HashMap::new());
    static COUNT: Cell<u64> = const { Cell::new(0) };
}

/// Keeps `place` as the latest in the book at `book`, and returns its number.
pub fn keep(book: &str, place: Place) -> u64 {
    let n = COUNT.with(|c| {
        c.set(c.get() + 1);
        c.get()
    });
    PLACES.with(|p| p.borrow_mut().insert(book.to_string(), (n, place)));
    n
}

/// The latest place kept in the book at `book`, and its number.
pub fn latest(book: &str) -> Option<(u64, Place)> {
    PLACES.with(|p| p.borrow().get(book).cloned())
}

/// The place where `words` (tagged with anything) are read from the `from`th on.
pub fn place_in<T>(chapter: &str, words: &[(T, String)], from: usize) -> Place {
    Place {
        chapter: chapter.to_string(),
        key: key(words, from),
        frac: from as f32 / words.len().max(1) as f32,
    }
}

/// Which of `words` `place` is at: its words where they are (nearest its fraction), else its
/// fraction. None when there are no words.
pub fn word_of<T>(words: &[(T, String)], place: &Place) -> Option<usize> {
    let last = words.len().checked_sub(1)?;
    let near = ((place.frac * words.len() as f32) as usize).min(last);
    Some(find(words, &place.key, near).unwrap_or(near))
}

/// A chapter's blocks' words, each tagged with its block (pictures have none).
pub fn block_words<'a>(blocks: impl Iterator<Item = Option<&'a str>>) -> Vec<(usize, String)> {
    blocks
        .enumerate()
        .flat_map(|(b, t)| {
            ferry_core::books::place::words(t.unwrap_or(""))
                .into_iter()
                .map(move |(_, w)| (b, w))
        })
        .collect()
}

impl BookView {
    /// The book's path on its device.
    pub fn path(&self) -> &str {
        &self.path
    }

    fn reading_words(&self) -> Vec<(usize, String)> {
        block_words(
            self.text.iter().map(|(h, w): &(u8, SharedString)| {
                (*h != super::text::PICTURE).then_some(w.as_ref())
            }),
        )
    }

    /// Where the book is read now: the top of the reading page, or of Raw content.
    pub fn place(&self, cx: &App) -> Option<Place> {
        let chapter = &self.chapters.get(self.at)?.path;
        if self.mode == Mode::Source {
            let ed = self.editor.as_ref()?.0.read(cx);
            let text = ed.current_text();
            let start: usize = text
                .split('\n')
                .take(ed.top_line())
                .map(|l| l.len() + 1)
                .sum();
            let words = xhtml_words(&text);
            let from = words
                .iter()
                .position(|(b, _)| *b >= start)
                .unwrap_or(words.len());
            return Some(place_in(chapter, &words, from));
        }
        let top = self.list.logical_scroll_top().item_ix;
        let words = self.reading_words();
        let from = words
            .iter()
            .position(|(b, _)| *b >= top)
            .unwrap_or(words.len());
        Some(place_in(chapter, &words, from))
    }

    /// Scrolls the reading page to `place`, when it's in the chapter shown.
    pub(super) fn land_at(&mut self, place: &Place) {
        if self.chapters.get(self.at).map(|c| &c.path) != Some(&place.chapter) {
            return;
        }
        let words = self.reading_words();
        if let Some(i) = word_of(&words, place) {
            self.list.scroll_to(ListOffset {
                item_ix: words[i].0,
                offset_in_item: px(0.),
            });
        }
    }

    /// Scrolls Raw content to `place`, when it's the chapter there.
    pub(super) fn source_at(&mut self, place: &Place, cx: &mut Context<Self>) {
        if self.chapters.get(self.at).map(|c| &c.path) != Some(&place.chapter) {
            return;
        }
        let Some(ed) = self.editor.as_ref().map(|e| e.0.clone()) else {
            return;
        };
        ed.update(cx, |ed, cx| {
            let text = ed.current_text();
            let words = xhtml_words(&text);
            if let Some(i) = word_of(&words, place) {
                let line = text[..words[i].0].matches('\n').count();
                ed.show_line(line, cx);
            }
        });
    }

    /// The chapter `place` is in, to open the book at (0 when it isn't in the book).
    pub(super) fn chapter_of(&self, place: &Place) -> usize {
        self.chapters
            .iter()
            .position(|c| c.path == place.chapter)
            .unwrap_or(0)
    }
}
