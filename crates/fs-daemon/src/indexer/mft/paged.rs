//! The file table's arrays in pages a walk can free as it goes.
//!
//! A whole volume's table is about as large as the index it fills, and was
//! held whole until the walk ended, so the crawl peaked at both together.
//! Kept in pages, with a count of the uses the walk will make of each, a page
//! goes back to the system once the walk has used it for the last time.

use std::sync::Arc;

/// Above the 512 KB from which Windows' heap takes a block straight from
/// VirtualAlloc, so freeing a page returns it to the system.
const PAGE_BYTES: usize = 1 << 20;

/// A growable array in pages of [`PAGE_BYTES`].
pub(super) struct Paged<T> {
    pages: Vec<Option<Box<[T]>>>,
    len: usize,
    /// Uses left per page, during a walk that frees ([`Paged::count`]).
    uses: Vec<u32>,
}

impl<T> Default for Paged<T> {
    fn default() -> Self {
        Self {
            pages: Vec::new(),
            len: 0,
            uses: Vec::new(),
        }
    }
}

impl<T: Copy> Paged<T> {
    const PER: usize = PAGE_BYTES / size_of::<T>();

    pub(super) fn filled(len: usize, value: T) -> Self {
        let mut p = Self::default();
        p.resize(len, value);
        p
    }

    pub(super) fn len(&self) -> usize {
        self.len
    }

    pub(super) fn push(&mut self, value: T) {
        if self.len == self.pages.len() * Self::PER {
            self.pages
                .push(Some(vec![value; Self::PER].into_boxed_slice()));
        }
        let i = self.len;
        self.len += 1;
        self[i] = value;
    }

    /// Grows to `len` with `value`; never shrinks.
    pub(super) fn resize(&mut self, len: usize, value: T) {
        while self.len < len {
            self.push(value);
        }
    }

    pub(super) fn get(&self, i: usize) -> Option<&T> {
        (i < self.len).then(|| &self[i])
    }

    pub(super) fn heap_bytes(&self) -> usize {
        self.pages.iter().flatten().count() * Self::PER * size_of::<T>()
    }

    /// Notes a use the walk will make of item `i`.
    pub(super) fn count(&mut self, i: usize) {
        if self.uses.len() < self.pages.len() {
            self.uses.resize(self.pages.len(), 0);
        }
        self.uses[i / Self::PER] += 1;
    }

    /// Frees the pages no use was counted for.
    pub(super) fn release_unused(&mut self) {
        self.uses.resize(self.pages.len(), 0);
        for (page, uses) in self.pages.iter_mut().zip(&self.uses) {
            if *uses == 0 {
                *page = None;
            }
        }
    }

    /// Item `i`, for one of its counted uses; its page is freed after the
    /// last.
    pub(super) fn take(&mut self, i: usize) -> T {
        let value = self[i];
        let p = i / Self::PER;
        self.uses[p] -= 1;
        if self.uses[p] == 0 {
            self.pages[p] = None;
        }
        value
    }
}

impl<T: Copy> std::ops::Index<usize> for Paged<T> {
    type Output = T;

    fn index(&self, i: usize) -> &T {
        assert!(i < self.len, "file table item {i} of {}", self.len);
        let page = self.pages[i / Self::PER].as_deref();
        &page.expect("file table page used after its last counted use")[i % Self::PER]
    }
}

impl<T: Copy> std::ops::IndexMut<usize> for Paged<T> {
    fn index_mut(&mut self, i: usize) -> &mut T {
        assert!(i < self.len, "file table item {i} of {}", self.len);
        let page = self.pages[i / Self::PER].as_deref_mut();
        &mut page.expect("file table page used after its last counted use")[i % Self::PER]
    }
}

/// Names, each after a path separator so it is also a path's tail as the
/// memory store keeps it, in pages of [`PAGE_BYTES`]. A name's offset is
/// that of its first byte after the separator; no name crosses a page.
#[derive(Default)]
pub(super) struct Names {
    pages: Vec<Option<Arc<str>>>,
    open: String,
    uses: Vec<u32>,
    bytes: usize,
}

impl Names {
    /// The offset `name` is stored at, `None` past 4 GB.
    pub(super) fn push(&mut self, name: &str) -> Option<u32> {
        let need = name.len() + 1;
        if self.open.len() + need > PAGE_BYTES {
            self.seal();
        }
        if self.open.capacity() == 0 {
            self.open.reserve_exact(PAGE_BYTES.max(need));
        }
        let off = self.pages.len() * PAGE_BYTES + self.open.len() + 1;
        self.open.push(std::path::MAIN_SEPARATOR);
        self.open.push_str(name);
        self.bytes += name.len();
        u32::try_from(off).ok()
    }

    /// Stores the page being filled, at its exact size.
    pub(super) fn seal(&mut self) {
        if !self.open.is_empty() {
            self.pages
                .push(Some(Arc::from(std::mem::take(&mut self.open))));
        }
    }

    pub(super) fn get(&self, off: u32, len: u32) -> &str {
        let (page, at) = (off as usize / PAGE_BYTES, off as usize % PAGE_BYTES);
        let text = match self.pages.get(page) {
            Some(p) => p
                .as_deref()
                .expect("name page used after its last counted use"),
            None => &self.open,
        };
        &text[at..at + len as usize]
    }

    pub(super) fn heap_bytes(&self) -> usize {
        self.pages.iter().flatten().map(|p| p.len()).sum::<usize>() + self.open.capacity()
    }

    pub(super) fn count(&mut self, off: u32) {
        let p = off as usize / PAGE_BYTES;
        if self.uses.len() <= p {
            self.uses.resize(p + 1, 0);
        }
        self.uses[p] += 1;
    }

    pub(super) fn release_unused(&mut self) {
        self.uses.resize(self.pages.len(), 0);
        for (page, uses) in self.pages.iter_mut().zip(&self.uses) {
            if *uses == 0 {
                *page = None;
            }
        }
    }

    pub(super) fn release(&mut self, off: u32) {
        let p = off as usize / PAGE_BYTES;
        self.uses[p] -= 1;
        if self.uses[p] == 0 {
            self.pages[p] = None;
        }
    }
}
