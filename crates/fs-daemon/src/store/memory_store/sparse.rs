/// Entries a page covers.
const PAGE: usize = 4096;
const WORDS: usize = PAGE / 64;

#[derive(Clone)]
struct Page {
    /// Which of the page's entries have a value.
    has: [u64; WORDS],
    /// How many have one before each word of `has`.
    before: [u16; WORDS],
    /// Their values, in entry order.
    values: Vec<u32>,
}

impl Page {
    const EMPTY: Page = Page {
        has: [0; WORDS],
        before: [0; WORDS],
        values: Vec::new(),
    };

    /// Where entry `k`'s value is, or would go.
    fn place(&self, k: usize) -> (usize, bool) {
        let (word, bit) = (self.has[k / 64], k % 64);
        let below = (word & ((1 << bit) - 1)).count_ones() as usize;
        (
            usize::from(self.before[k / 64]) + below,
            word >> bit & 1 == 1,
        )
    }
}

/// A number for some of the entries, by entry number: a bit for every entry
/// and four bytes for each with a value. A hash table takes 9 to 18 bytes a
/// value, so one for a value half the entries have would take more than a
/// field in all of them; this never takes much more than the field.
#[derive(Clone, Default)]
pub(super) struct Sparse {
    pages: Vec<Page>,
}

impl Sparse {
    pub(super) fn get(&self, i: u32) -> Option<u32> {
        let i = i as usize;
        let page = self.pages.get(i / PAGE)?;
        let (at, there) = page.place(i % PAGE);
        there.then(|| page.values[at])
    }

    pub(super) fn set(&mut self, i: u32, value: Option<u32>) {
        let (p, k) = (i as usize / PAGE, i as usize % PAGE);
        if p >= self.pages.len() {
            if value.is_none() {
                return;
            }
            self.pages.resize(p + 1, Page::EMPTY);
        }
        let page = &mut self.pages[p];
        let (at, there) = page.place(k);
        match (value, there) {
            (Some(v), true) => page.values[at] = v,
            (Some(v), false) => {
                if page.values.len() == page.values.capacity() {
                    let more = (page.values.len() / 4).max(16);
                    page.values.reserve_exact(more);
                }
                page.values.insert(at, v);
                page.has[k / 64] |= 1 << (k % 64);
                page.before[k / 64 + 1..].iter_mut().for_each(|b| *b += 1);
            }
            (None, true) => {
                page.values.remove(at);
                page.has[k / 64] &= !(1 << (k % 64));
                page.before[k / 64 + 1..].iter_mut().for_each(|b| *b -= 1);
            }
            (None, false) => {}
        }
    }

    pub(super) fn trim(&mut self) {
        self.pages.shrink_to_fit();
        for p in &mut self.pages {
            p.values.shrink_to_fit();
        }
    }

    /// Bytes used and held.
    pub(super) fn bytes(&self) -> (usize, usize) {
        let page = std::mem::size_of::<Page>();
        let values = |f: fn(&Vec<u32>) -> usize| -> usize {
            self.pages.iter().map(|p| f(&p.values) * 4).sum()
        };
        (
            self.pages.len() * page + values(Vec::len),
            self.pages.capacity() * page + values(Vec::capacity),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_as_a_map_does() {
        let mut map = std::collections::HashMap::new();
        let mut sparse = Sparse::default();
        // A fixed multiplier: the same numbers each run.
        let mut n = 1u64;
        for _ in 0..60_000 {
            n = n.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            let i = (n >> 33) as u32 % (3 * PAGE as u32 + 5);
            let value = (n >> 20 & 3 != 0).then_some((n >> 40) as u32);
            sparse.set(i, value);
            match value {
                Some(v) => map.insert(i, v),
                None => map.remove(&i),
            };
        }
        sparse.trim();
        for i in 0..4 * PAGE as u32 {
            assert_eq!(sparse.get(i), map.get(&i).copied(), "entry {i}");
        }
    }
}
