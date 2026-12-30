//! Quick open's search: the best of the files listed so far (`walk`) for what's typed, looked
//! through on every core. A longer text looks only through what the last one found, and the
//! files listed since. Matching and scoring are `ferry_logic::quick`'s.

use crate::walk::Batch;
use ferry_logic::quick::letters;
pub use ferry_logic::quick::{Matcher, Query};
use rayon::prelude::*;
use std::cell::RefCell;
use std::cmp::Ordering;
use std::ops::Range;
use std::sync::Arc;
use std::sync::atomic::{self, AtomicBool, AtomicU64};

/// How many results there are at most.
pub const BEST: usize = 200;
/// How many paths a thread looks through at a time, and between looks at `stop`.
const CHUNK: usize = 4_096;
const LOOK: usize = 256;

/// Files listed together, and the `letters` of each.
struct Listed {
    paths: Batch,
    letters: Vec<u64>,
}

/// The files listed, each by a number in the order they came. Cheap to clone: the batches are
/// shared.
#[derive(Clone, Default)]
pub struct Paths {
    batches: Vec<Arc<Listed>>,
    /// The first number of each batch.
    starts: Vec<u32>,
    len: u32,
}

impl Paths {
    pub fn push(&mut self, batch: Batch) {
        if !batch.is_empty() {
            self.starts.push(self.len);
            self.len += batch.len() as u32;
            let letters = (0..batch.len()).map(|i| letters(batch.get(i))).collect();
            self.batches.push(Arc::new(Listed {
                paths: batch,
                letters,
            }));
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
        self.batches[batch]
            .paths
            .get((id - self.starts[batch]) as usize)
    }

    /// Reads paths by number, each number past the last one read.
    fn ahead(&self) -> Ahead<'_> {
        Ahead {
            paths: self,
            batch: 0,
            ids: 0..0,
        }
    }

    /// The order of results: the better score, then the shorter path, then by name, so it's the
    /// same however the files came.
    fn order(&self, a: &Ranked, b: &Ranked) -> Ordering {
        a.rank
            .cmp(&b.rank)
            .then_with(|| self.get(a.id).cmp(self.get(b.id)))
    }

    /// Leaves the best `BEST` of `hits`, in no order. The rank of the worst of them, when there
    /// are that many: a file of a higher rank isn't among the best.
    fn keep_best(&self, hits: &mut Vec<Ranked>) -> Option<u64> {
        if hits.len() < BEST {
            return None;
        }
        let (_, worst, _) = hits.select_nth_unstable_by(BEST - 1, |a, b| self.order(a, b));
        let worst = worst.rank;
        hits.truncate(BEST);
        Some(worst)
    }
}

/// Reads paths in order of number, without looking for the batch of each.
struct Ahead<'a> {
    paths: &'a Paths,
    batch: usize,
    /// The numbers in that batch.
    ids: Range<u32>,
}

impl<'a> Ahead<'a> {
    /// The path numbered `id`, when it has all of `letters`.
    fn get(&mut self, id: u32, letters: u64) -> Option<&'a str> {
        if !self.ids.contains(&id) {
            let starts = &self.paths.starts;
            self.batch = starts.partition_point(|&s| s <= id) - 1;
            let end = starts.get(self.batch + 1).copied();
            self.ids = starts[self.batch]..end.unwrap_or(self.paths.len);
        }
        let (batch, i) = (
            &self.paths.batches[self.batch],
            (id - self.ids.start) as usize,
        );
        (batch.letters[i] & letters == letters).then(|| batch.paths.get(i))
    }
}

/// A file found, with what decides its place: the lower the rank the better, and by name where
/// that's the same.
#[derive(Clone, Copy)]
struct Ranked {
    rank: u64,
    id: u32,
}

impl Ranked {
    fn new(id: u32, score: u32, path: &str) -> Ranked {
        let len = u32::try_from(path.len()).unwrap_or(u32::MAX);
        Ranked {
            rank: u64::from(!score) << 32 | u64::from(len),
            id,
        }
    }

    fn hit(&self) -> Hit {
        Hit {
            id: self.id,
            score: !((self.rank >> 32) as u32),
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
    let every = query.is_empty();
    let typed = query.letters();
    let last = last.filter(|l| l.seen <= paths.len);
    // What to look through: `old`'s files, then those from `new` on. And what's found already.
    let (mut matched, old, new, had): (Vec<u32>, &[u32], u32, &[Hit]) = match last {
        Some(l) if l.query == *query => {
            (l.matched.clone().unwrap_or_default(), &[], l.seen, &l.best)
        }
        Some(l) if query.narrows(&l.query) => match &l.matched {
            Some(m) => (vec![], m, l.seen, &[]),
            None => (vec![], &[], 0, &[]),
        },
        _ => (vec![], &[], 0, &[]),
    };
    let mut best: Vec<Ranked> = had
        .iter()
        .map(|h| Ranked::new(h.id, h.score, paths.get(h.id)))
        .collect();
    // The highest rank that can still be among the best, as far as any thread knows.
    let highest = AtomicU64::new(paths.keep_best(&mut best).unwrap_or(u64::MAX));
    let total = old.len() + (paths.len - new) as usize;
    thread_local!(static MATCHER: RefCell<Matcher> = RefCell::default());
    let chunks: Option<Vec<_>> = (0..total.div_ceil(CHUNK))
        .into_par_iter()
        .map(|chunk| {
            MATCHER.with_borrow_mut(|matcher| {
                let (mut ids, mut hits) = (vec![], vec![]);
                let mut ahead = paths.ahead();
                let mut most = u64::MAX;
                let start = chunk * CHUNK;
                for i in start..total.min(start + CHUNK) {
                    if (i - start).is_multiple_of(LOOK) {
                        if stop.load(atomic::Ordering::Relaxed) {
                            return None;
                        }
                        most = highest.load(atomic::Ordering::Relaxed);
                    }
                    let id = match old.get(i) {
                        Some(&id) => id,
                        None => new + (i - old.len()) as u32,
                    };
                    if let Some(path) = ahead.get(id, typed)
                        && let Some(score) = matcher.score(query, path)
                    {
                        if !every {
                            ids.push(id);
                        }
                        let hit = Ranked::new(id, score, path);
                        if hit.rank <= most {
                            hits.push(hit);
                        }
                    }
                }
                if let Some(worst) = paths.keep_best(&mut hits) {
                    highest.fetch_min(worst, atomic::Ordering::Relaxed);
                }
                Some((ids, hits))
            })
        })
        .collect();
    for (ids, hits) in chunks? {
        matched.extend(ids);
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
        best: best.iter().map(Ranked::hit).collect(),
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
