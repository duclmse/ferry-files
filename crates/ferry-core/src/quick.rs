//! Quick open's search: the best of the files listed so far (`walk`) for what's typed, looked
//! through on every core. A longer text looks only through what the last one found, and the
//! files listed since. Matching and scoring are `ferry_logic::quick`'s.

use crate::walk::Batch;
pub use ferry_logic::quick::{Matcher, Query};
use rayon::prelude::*;
use std::cell::RefCell;
use std::cmp::Ordering;
use std::sync::Arc;
use std::sync::atomic::{self, AtomicBool};

/// How many results there are at most.
pub const BEST: usize = 200;
/// How many paths a thread looks through at a time, and between looks at `stop`.
const CHUNK: usize = 4_096;
const LOOK: usize = 256;

/// The files listed, each by a number in the order they came. Cheap to clone: the batches are
/// shared.
#[derive(Clone, Default)]
pub struct Paths {
    batches: Vec<Arc<Batch>>,
    /// The first number of each batch.
    starts: Vec<u32>,
    len: u32,
}

impl Paths {
    pub fn push(&mut self, batch: Batch) {
        if !batch.is_empty() {
            self.starts.push(self.len);
            self.len += batch.len() as u32;
            self.batches.push(Arc::new(batch));
        }
    }

    pub fn len(&self) -> u32 {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// The path numbered `id`; panics when there's none.
    pub fn get(&self, id: u32) -> &str {
        let batch = self.starts.partition_point(|&s| s <= id) - 1;
        self.batches[batch].get((id - self.starts[batch]) as usize)
    }

    /// The order of results: the better score, then the shorter path, then by name, so it's the
    /// same however the files came.
    fn order(&self, a: &Hit, b: &Hit) -> Ordering {
        b.score.cmp(&a.score).then_with(|| {
            let (a, b) = (self.get(a.id), self.get(b.id));
            (a.len(), a).cmp(&(b.len(), b))
        })
    }

    /// Leaves the best `BEST` of `hits`, in no order.
    fn keep_best(&self, hits: &mut Vec<Hit>) {
        if hits.len() > BEST {
            hits.select_nth_unstable_by(BEST - 1, |a, b| self.order(a, b));
            hits.truncate(BEST);
        }
    }
}

/// A file found.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hit {
    pub id: u32,
    pub score: u32,
}

/// What a search found, and what the next one can start from.
pub struct Found {
    query: Query,
    /// How many files there were.
    seen: u32,
    /// The files found, in order of number; None when nothing is typed, which finds them all.
    matched: Option<Vec<u32>>,
    /// The best, best first.
    pub best: Vec<Hit>,
}

impl Found {
    pub fn query(&self) -> &Query {
        &self.query
    }

    pub fn seen(&self) -> u32 {
        self.seen
    }

    /// How many files were found.
    pub fn count(&self) -> usize {
        self.matched
            .as_ref()
            .map_or(self.seen as usize, |m| m.len())
    }

    /// Whether the file numbered `id` was found.
    pub fn finds(&self, id: u32) -> bool {
        match &self.matched {
            Some(m) => m.binary_search(&id).is_ok(),
            None => id < self.seen,
        }
    }
}

/// The best of `paths` for `query`, starting from `last` (a search of the same files, fewer of
/// them then, or for another text) where that saves work. None once `stop` is set.
pub fn search(
    paths: &Paths,
    query: &Query,
    last: Option<&Found>,
    stop: &AtomicBool,
) -> Option<Found> {
    let all = Query::default();
    let last = last.filter(|l| l.seen <= paths.len);
    // What to look through: `old`'s files, then those from `new` on. And what's found already.
    let (mut matched, old, new, mut best): (Vec<u32>, &[u32], u32, Vec<Hit>) = match last {
        Some(l) if l.query == *query => (
            l.matched.clone().unwrap_or_default(),
            &[],
            l.seen,
            l.best.clone(),
        ),
        Some(l) if query.narrows(&l.query) => match &l.matched {
            Some(m) => (vec![], m, l.seen, vec![]),
            None => (vec![], &[], 0, vec![]),
        },
        _ => (vec![], &[], 0, vec![]),
    };
    let total = old.len() + (paths.len - new) as usize;
    thread_local!(static MATCHER: RefCell<Matcher> = RefCell::default());
    let chunks: Option<Vec<_>> = (0..total.div_ceil(CHUNK))
        .into_par_iter()
        .map(|chunk| {
            MATCHER.with_borrow_mut(|matcher| {
                let (mut ids, mut hits) = (vec![], vec![]);
                let start = chunk * CHUNK;
                for i in start..total.min(start + CHUNK) {
                    if (i - start).is_multiple_of(LOOK) && stop.load(atomic::Ordering::Relaxed) {
                        return None;
                    }
                    let id = match old.get(i) {
                        Some(&id) => id,
                        None => new + (i - old.len()) as u32,
                    };
                    if let Some(score) = matcher.score(query, paths.get(id)) {
                        ids.push(id);
                        hits.push(Hit { id, score });
                    }
                }
                paths.keep_best(&mut hits);
                Some((ids, hits))
            })
        })
        .collect();
    let every = *query == all;
    for (ids, hits) in chunks? {
        if !every {
            matched.extend(ids);
        }
        best.extend(hits);
    }
    if stop.load(atomic::Ordering::Relaxed) {
        return None;
    }
    paths.keep_best(&mut best);
    best.sort_unstable_by(|a, b| paths.order(a, b));
    Some(Found {
        query: query.clone(),
        seen: paths.len,
        matched: (!every).then_some(matched),
        best,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    const WORDS: [&str; 16] = [
        "src",
        "main",
        "app",
        "Ferry",
        "test",
        "pane",
        "view",
        "file_list",
        "README",
        "é t",
        "日本",
        "mod",
        "quick-open",
        "docs",
        "a",
        "Settings",
    ];

    /// `count` paths, no two the same, from a few words.
    fn made_up(count: usize) -> Vec<String> {
        let mut seed = 7u64;
        let mut next = move |below: usize| {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
            (seed >> 33) as usize % below
        };
        (0..count)
            .map(|i| {
                let mut p = String::new();
                for _ in 0..next(5) {
                    p += WORDS[next(WORDS.len())];
                    p.push('/');
                }
                p += WORDS[next(WORDS.len())];
                p += WORDS[next(WORDS.len())];
                p + &format!("{i}.{}", ["rs", "md", "txt", "json"][next(4)])
            })
            .collect()
    }

    fn listed(paths: &[String], batch: usize) -> Paths {
        let mut out = Paths::default();
        for some in paths.chunks(batch) {
            let mut b = Batch::default();
            some.iter().for_each(|p| b.push(p));
            out.push(b);
        }
        out
    }

    fn go(paths: &Paths, typed: &str, last: Option<&Found>) -> Found {
        search(
            paths,
            &Query::new(typed, false),
            last,
            &AtomicBool::new(false),
        )
        .unwrap()
    }

    fn names<'a>(paths: &'a Paths, found: &Found) -> Vec<&'a str> {
        found.best.iter().map(|h| paths.get(h.id)).collect()
    }

    /// Texts typed one after another, some narrowing the last and some not.
    const TYPED: [&str; 22] = [
        "",
        "m",
        "ma",
        "mai",
        "main",
        "main ",
        "main r",
        "main rs",
        "main rs x",
        "main r",
        "nain",
        "",
        "é",
        "é t",
        "e",
        "et",
        "日",
        "日本",
        "src/ma",
        "FL",
        "zzzzzz",
        "zzzzzzz",
    ];

    #[test]
    fn a_longer_text_finds_what_a_new_search_does() {
        let all = made_up(12_000);
        let paths = listed(&all, 700);
        let mut last: Option<Found> = None;
        for typed in TYPED {
            let found = go(&paths, typed, last.as_ref());
            let fresh = go(&paths, typed, None);
            assert_eq!(found.best, fresh.best, "{typed:?}");
            assert_eq!(found.matched, fresh.matched, "{typed:?}");
            assert_eq!(found.count(), fresh.count());
            // And it is what scoring each path gives.
            let query = Query::new(typed, false);
            let mut matcher = Matcher::default();
            let each = all
                .iter()
                .filter(|p| matcher.score(&query, p).is_some())
                .count();
            assert_eq!(found.count(), each, "{typed:?}");
            assert_eq!(found.best.len(), each.min(BEST));
            last = Some(found);
        }
    }

    #[test]
    fn files_listed_since_are_searched_too() {
        let all = made_up(9_000);
        let (mut paths, mut last) = (Paths::default(), None);
        for (i, some) in all.chunks(900).enumerate() {
            let mut b = Batch::default();
            some.iter().for_each(|p| b.push(p));
            paths.push(b);
            // The same text, a longer one, and another.
            let typed = ["ma", "ma", "mai", "main", "v", "vi", "vi", "", "a", "ap"][i];
            let found = go(&paths, typed, last.as_ref());
            let fresh = go(&paths, typed, None);
            assert_eq!(found.best, fresh.best, "{typed:?} after {i}");
            assert_eq!(found.matched, fresh.matched, "{typed:?} after {i}");
            assert!(found.best.iter().all(|h| found.finds(h.id)));
            last = Some(found);
        }
    }

    #[test]
    fn the_order_does_not_hang_on_how_the_files_came() {
        let mut all = made_up(10_000);
        let a = listed(&all, 10_000);
        all.reverse();
        let b = listed(&all, 33);
        for typed in TYPED {
            let (x, y) = (go(&a, typed, None), go(&b, typed, None));
            assert_eq!(names(&a, &x), names(&b, &y), "{typed:?}");
        }
    }

    #[test]
    fn a_stopped_search_gives_nothing() {
        let paths = listed(&made_up(10_000), 100);
        let stop = AtomicBool::new(true);
        assert!(search(&paths, &Query::new("ma", false), None, &stop).is_none());
        assert!(search(&Paths::default(), &Query::new("ma", false), None, &stop).is_none());
        assert!(go(&Paths::default(), "ma", None).best.is_empty());
    }

    /// `cargo test -p ferry-core quick::tests::time_a_key -- --ignored --nocapture`
    #[test]
    #[ignore = "a timing, not a check"]
    fn time_a_key() {
        for count in [20_000, 500_000] {
            let paths = listed(&made_up(count), 4_096);
            for typed in ["mainrs", "fe pane 12", "é日"] {
                let mut last: Option<Found> = None;
                let mut line = format!("{count} paths, {typed:?}:");
                for (end, c) in std::iter::once((0, ' ')).chain(typed.char_indices()) {
                    let text = if last.is_none() {
                        ""
                    } else {
                        &typed[..end + c.len_utf8()]
                    };
                    let start = Instant::now();
                    let found = go(&paths, text, last.as_ref());
                    let took = start.elapsed().as_secs_f64() * 1000.;
                    line += &format!(" {text:?} {took:.1} ms ({})", found.count());
                    last = Some(found);
                }
                println!("{line}");
            }
            // A key that can't start from the last: every path is looked through.
            let start = Instant::now();
            go(&paths, "settings view", None);
            println!(
                "{count} paths, afresh: {:.1} ms",
                start.elapsed().as_secs_f64() * 1000.
            );
        }
    }

    /// The walk of a folder of yours, only read:
    /// `FERRY_TEST_FOLDER=/folder cargo test -p ferry-core quick::tests::time_the_walk -- --ignored --nocapture`
    #[test]
    #[ignore = "needs FERRY_TEST_FOLDER"]
    fn time_the_walk() {
        let Ok(folder) = std::env::var("FERRY_TEST_FOLDER") else {
            println!("set FERRY_TEST_FOLDER");
            return;
        };
        let root = crate::platform::app_path(std::path::Path::new(&folder));
        for hidden in [false, true] {
            let start = Instant::now();
            let got = std::sync::Mutex::new((Paths::default(), None));
            let end = crate::walk::on_disk(
                &root,
                crate::walk::Options::quick(hidden),
                &AtomicBool::new(false),
                &|batch| {
                    let mut got = got.lock().unwrap();
                    got.0.push(batch);
                    got.1.get_or_insert_with(|| start.elapsed());
                },
            )
            .unwrap();
            let took = start.elapsed();
            let (paths, first) = got.into_inner().unwrap();
            println!(
                "hidden {hidden}: {} files in {took:.1?}, the first after {first:.1?}, limited {}",
                paths.len(),
                end.limited
            );
        }
    }
}
