//! Pictures read before they're asked for: the few last kept in memory, so the next one, or the
//! one before, shows at once.

/// How many pictures are kept.
pub(super) const KEPT: usize = 3;

/// A small cache that drops the one used longest ago when it's full.
pub(super) struct Kept<K, V> {
    items: Vec<(K, V)>,
    cap: usize,
}

impl<K: PartialEq, V: Clone> Kept<K, V> {
    pub fn new(cap: usize) -> Self {
        Kept {
            items: Vec::new(),
            cap,
        }
    }

    pub fn has(&self, k: &K) -> bool {
        self.items.iter().any(|(x, _)| x == k)
    }

    /// Whether any value kept is one `is` says it is.
    pub fn holds(&self, is: impl Fn(&V) -> bool) -> bool {
        self.items.iter().any(|(_, v)| is(v))
    }

    /// The value kept for `k`, now the most recently used.
    pub fn get(&mut self, k: &K) -> Option<V> {
        let at = self.items.iter().position(|(x, _)| x == k)?;
        let item = self.items.remove(at);
        let v = item.1.clone();
        self.items.push(item);
        Some(v)
    }

    /// Gives every value kept, keeping none.
    pub fn drain(&mut self) -> Vec<V> {
        self.items.drain(..).map(|(_, v)| v).collect()
    }

    /// Keeps `v` for `k`; gives what was dropped to make room.
    pub fn put(&mut self, k: K, v: V) -> Vec<V> {
        let mut out = vec![];
        if let Some(at) = self.items.iter().position(|(x, _)| *x == k) {
            out.push(self.items.remove(at).1);
        }
        self.items.push((k, v));
        while self.items.len() > self.cap {
            out.push(self.items.remove(0).1);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_one_used_longest_ago_goes() {
        let mut c = Kept::new(3);
        for i in 1..=3 {
            assert!(c.put(i, i * 10).is_empty());
        }
        // 1 used again: 2 is now the oldest.
        assert_eq!(c.get(&1), Some(10));
        assert_eq!(c.put(4, 40), vec![20]);
        assert!(!c.has(&2));
        assert!(c.has(&1) && c.has(&3) && c.has(&4));
        assert_eq!(c.get(&2), None);
    }

    #[test]
    fn holds_what_is_kept_and_not_what_went() {
        let mut c = Kept::new(2);
        c.put(1, 10);
        c.put(2, 20);
        assert!(c.holds(|v| *v == 10));
        assert_eq!(c.put(3, 30), vec![10]);
        assert!(!c.holds(|v| *v == 10));
        assert!(c.holds(|v| *v == 30));
    }

    #[test]
    fn putting_again_replaces() {
        let mut c = Kept::new(2);
        c.put("a", 1);
        c.put("b", 2);
        assert_eq!(c.put("a", 3), vec![1]);
        assert_eq!(c.get(&"a"), Some(3));
        assert!(c.has(&"a") && c.has(&"b"));
    }

    #[test]
    fn drain_gives_all_and_keeps_none() {
        let mut c = Kept::new(3);
        c.put(1, 'a');
        c.put(2, 'b');
        assert_eq!(c.drain(), vec!['a', 'b']);
        assert!(!c.has(&1) && !c.has(&2));
    }
}
