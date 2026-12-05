//! What the thumbnail view keeps: the pictures made so far (the least recently drawn ones let go
//! of past a limit) and the list of tiles waiting for one. Nothing here touches GPUI, so it's
//! tested on its own; `T` is the decoded picture.

use std::collections::HashMap;

/// A file's thumbnail: being made, made, or none to be had.
pub(super) enum Slot<T> {
    Asked,
    Got { img: T, used: u64 },
    None,
}

/// A thumbnail asked for and not started yet.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Req {
    pub path: String,
    pub size: u64,
    pub mtime: i64,
    /// The last frame its tile was drawn in.
    seen: u64,
}

pub(super) struct Cache<T> {
    slots: HashMap<String, Slot<T>>,
    queue: Vec<Req>,
    /// Counts the frames the tiles are drawn in.
    tick: u64,
    /// Thumbnails being made now.
    pub active: usize,
    /// Changes when the cache is emptied, so what was being made for the old one is let go.
    pub generation: u64,
    cap: usize,
}

impl<T> Cache<T> {
    pub fn new(cap: usize) -> Self {
        Cache {
            slots: HashMap::new(),
            queue: vec![],
            tick: 0,
            active: 0,
            generation: 0,
            cap,
        }
    }

    /// The tiles are drawn again: what was asked for and isn't asked again by the tiles now in
    /// view has scrolled away.
    pub fn new_frame(&mut self) {
        self.tick += 1;
    }

    pub fn contains(&self, path: &str) -> bool {
        self.slots.contains_key(path)
    }

    /// Notes that the tile for `path` is drawn: a waiting request stays wanted, and a picture
    /// made counts as used. Gives the picture.
    pub fn touch(&mut self, path: &str) -> Option<&T> {
        let tick = self.tick;
        match self.slots.get_mut(path)? {
            Slot::Got { img, used } => {
                *used = tick;
                Some(&*img)
            }
            Slot::Asked => {
                if let Some(r) = self.queue.iter_mut().find(|r| r.path == path) {
                    r.seen = tick;
                }
                None
            }
            Slot::None => None,
        }
    }

    /// The picture made for `path`, without noting that its tile is drawn (a tile may be drawn
    /// only to be measured; the ones in view are touched once the frame is drawn).
    pub fn peek(&self, path: &str) -> Option<&T> {
        match self.slots.get(path)? {
            Slot::Got { img, .. } => Some(img),
            _ => None,
        }
    }

    /// Asks for a thumbnail (once for each path).
    pub fn ask(&mut self, path: String, size: u64, mtime: i64) {
        self.slots.insert(path.clone(), Slot::Asked);
        self.queue.push(Req {
            path,
            size,
            mtime,
            seen: self.tick,
        });
    }

    /// The next request whose tile is still in view. Those scrolled away are forgotten, so a
    /// tile that comes back asks again.
    pub fn next(&mut self) -> Option<Req> {
        let tick = self.tick;
        let slots = &mut self.slots;
        self.queue.retain(|r| {
            let wanted = r.seen == tick;
            if !wanted {
                slots.remove(&r.path);
            }
            wanted
        });
        (!self.queue.is_empty()).then(|| self.queue.remove(0))
    }

    /// Keeps what was made for `path` (None: it has no thumbnail). Gives the pictures let go of
    /// to keep within the limit, to be freed.
    pub fn put(&mut self, path: String, img: Option<T>) -> Vec<T> {
        let slot = match img {
            Some(img) => Slot::Got {
                img,
                used: self.tick,
            },
            None => Slot::None,
        };
        self.slots.insert(path, slot);
        let mut out = vec![];
        while self.pictures() > self.cap {
            let oldest = self
                .slots
                .iter()
                .filter_map(|(p, s)| match s {
                    Slot::Got { used, .. } => Some((*used, p)),
                    _ => None,
                })
                .min()
                .map(|(_, p)| p.clone());
            let Some(Slot::Got { img, .. }) = oldest.and_then(|p| self.slots.remove(&p)) else {
                break;
            };
            out.push(img);
        }
        // The small notes for files with none, kept to a few: asked again if they come back.
        if self.slots.len() > self.cap * 50 {
            // Work in flight (`Asked`) stays, or it would be done again.
            self.slots
                .retain(|_, s| matches!(s, Slot::Got { .. } | Slot::Asked));
        }
        out
    }

    fn pictures(&self) -> usize {
        self.slots
            .values()
            .filter(|s| matches!(s, Slot::Got { .. }))
            .count()
    }

    /// Empties it (another folder or device); gives the pictures, to be freed.
    pub fn clear(&mut self) -> Vec<T> {
        self.generation += 1;
        self.queue.clear();
        self.slots
            .drain()
            .filter_map(|(_, s)| match s {
                Slot::Got { img, .. } => Some(img),
                _ => None,
            })
            .collect()
    }

    /// How many pictures are kept.
    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.pictures()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_least_recently_drawn_go_first() {
        let mut c: Cache<u32> = Cache::new(2);
        c.new_frame();
        c.put("a".into(), Some(1));
        c.new_frame();
        c.put("b".into(), Some(2));
        c.new_frame();
        // a is drawn again, so b is the oldest.
        assert_eq!(c.touch("a"), Some(&1));
        let out = c.put("c".into(), Some(3));
        assert_eq!(out, vec![2]);
        assert!(c.contains("a") && c.contains("c") && !c.contains("b"));
        assert_eq!(c.len(), 2);
    }

    #[test]
    fn only_tiles_still_in_view_are_made() {
        let mut c: Cache<u32> = Cache::new(10);
        c.new_frame();
        c.ask("a".into(), 1, 1);
        c.ask("b".into(), 1, 1);
        c.ask("c".into(), 1, 1);
        // Scrolled: only b is still in view.
        c.new_frame();
        c.touch("b");
        assert_eq!(c.next().map(|r| r.path), Some("b".to_string()));
        assert_eq!(c.next(), None);
        // a and c were forgotten, so they're asked for when their tiles return.
        assert!(!c.contains("a") && !c.contains("c"));
    }

    #[test]
    fn notes_trimmed_past_the_limit_keep_work_in_flight() {
        let mut c: Cache<u32> = Cache::new(1);
        c.ask("asked".into(), 1, 1);
        // Taken to be made: its slot stays Asked meanwhile.
        c.new_frame();
        assert!(c.next().is_none());
        c.ask("again".into(), 1, 1);
        c.touch("again");
        assert!(c.next().is_some());
        for i in 0..60 {
            c.put(format!("none{i}"), None);
        }
        assert!(c.contains("again"));
    }

    #[test]
    fn clearing_gives_the_pictures_and_a_new_generation() {
        let mut c: Cache<u32> = Cache::new(10);
        c.put("a".into(), Some(1));
        c.put("n".into(), None);
        c.ask("q".into(), 1, 1);
        let g = c.generation;
        let mut out = c.clear();
        out.sort();
        assert_eq!(out, vec![1]);
        assert_ne!(g, c.generation);
        assert!(!c.contains("a") && c.next().is_none());
    }
}
