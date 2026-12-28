use std::collections::HashMap;

use super::state::Entry;

/// In an entry's `tail_len`: its length is in [`Tails::long`].
pub(super) const LONG: u16 = u16::MAX;

/// Every entry's tail, one after another.
#[derive(Clone, Default)]
pub(super) struct Tails {
    text: String,
    /// The lengths of tails of 65,535 bytes and more, by where they start:
    /// only an archive's member can have one.
    long: HashMap<u64, u32>,
}

impl Tails {
    pub(super) fn with_capacity(bytes: usize) -> Self {
        Self {
            text: String::with_capacity(bytes),
            long: HashMap::new(),
        }
    }

    /// `text` holds the tails of entries that note their long ones after.
    pub(super) fn of_text(text: String) -> Self {
        Self {
            text,
            long: HashMap::new(),
        }
    }

    #[cfg(test)]
    pub(super) fn text(&self) -> &str {
        &self.text
    }

    pub(super) fn len(&self) -> usize {
        self.text.len()
    }

    pub(super) fn capacity(&self) -> usize {
        self.text.capacity()
    }

    pub(super) fn reserve_exact(&mut self, more: usize) {
        self.text.reserve_exact(more);
    }

    pub(super) fn shrink_to(&mut self, bytes: usize) {
        self.text.shrink_to(bytes);
    }

    /// Adds a tail; where it starts.
    pub(super) fn push(&mut self, tail: &str) -> u64 {
        let at = self.text.len() as u64;
        self.text.push_str(tail);
        self.note(at, tail.len());
        at
    }

    /// Keeps the length of the tail at `at` if an entry can't.
    pub(super) fn note(&mut self, at: u64, len: usize) {
        if narrow(len) == LONG {
            self.long.insert(at, len as u32);
        }
    }

    pub(super) fn len_of(&self, e: &Entry) -> usize {
        match e.tail_len() {
            LONG => self.long.get(&e.tail_off()).map_or(0, |&n| n as usize),
            n => usize::from(n),
        }
    }

    pub(super) fn get(&self, e: &Entry) -> Option<&str> {
        let at = usize::try_from(e.tail_off()).ok()?;
        self.text.get(at..at.checked_add(self.len_of(e))?)
    }

    pub(super) fn of(&self, e: &Entry) -> &str {
        let at = e.tail_off() as usize;
        &self.text[at..at + self.len_of(e)]
    }
}

/// `len` as an entry keeps it.
pub(super) fn narrow(len: usize) -> u16 {
    u16::try_from(len).unwrap_or(LONG)
}
