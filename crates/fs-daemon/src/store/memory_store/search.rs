use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};

use rayon::prelude::*;

use super::matching::{
    Compiled, Like, PathMemo, compile, dupe_number, dupe_text, meta_filter_matches, never,
};
use super::name_filter::{FILTER_BLOCK, Need};
use super::sort::sort_numbers;
use super::state::{EntryRef, IndexState, Reach};
use super::{
    Condition, DupeKind, FileRecord, FuzzyKeep, FuzzyRank, MemoryStore, MetaFilters, RecordView,
    RowKeep, Sort,
};
use crate::error::Result;

fn all_match(conds: &[Compiled<'_>], e: &EntryRef<'_>, memo: &mut PathMemo) -> bool {
    conds.iter().all(|c| c.matches(e, memo))
}

/// Entries per scan unit: small enough that a query satisfied early does
/// little extra work.
const SCAN_BLOCK: usize = 1 << 15;
const _: () = assert!(
    SCAN_BLOCK.is_multiple_of(FILTER_BLOCK),
    "filter blocks split scan blocks"
);

/// Scans run on their own pool. A scan holds the store's read lock while it
/// waits for its blocks, so sharing workers with jobs that take that lock
/// (post-filters on the global pool) could deadlock behind a waiting writer.
pub(super) fn scan_pool() -> Option<&'static rayon::ThreadPool> {
    static POOL: OnceLock<Option<rayon::ThreadPool>> = OnceLock::new();
    POOL.get_or_init(|| {
        rayon::ThreadPoolBuilder::new()
            .thread_name(|i| format!("memory-scan-{i}"))
            .build()
            .map_err(|e| tracing::warn!("memory store: scanning on one thread: {e}"))
            .ok()
    })
    .as_ref()
}

/// Runs `scan` over `0..total` in blocks and returns the first `limit` hits
/// in position order. Blocks are joined in order, which is what makes
/// `offset` paging stable, and the number of blocks per round grows so early
/// matches stay cheap.
pub(super) fn scan_in_blocks(
    total: usize,
    limit: usize,
    scan: impl Fn(std::ops::Range<usize>) -> Vec<u32> + Sync,
) -> Vec<u32> {
    let block = |first: usize| scan(first..(first + SCAN_BLOCK).min(total));
    let max_blocks = scan_pool().map_or(1, |p| p.current_num_threads() * 4);
    let mut hits: Vec<u32> = Vec::new();
    let mut next = 0;
    let mut blocks = 1;
    while next < total && hits.len() < limit {
        let starts: Vec<usize> = (next..total).step_by(SCAN_BLOCK).take(blocks).collect();
        next += blocks * SCAN_BLOCK;
        hits.extend(scan_round(&starts, &block).into_iter().flatten());
        blocks = (blocks * 2).min(max_blocks);
    }
    hits.truncate(limit);
    hits
}

/// Scan pool workers no scan has borrowed.
fn idle_workers() -> &'static AtomicUsize {
    static IDLE: OnceLock<AtomicUsize> = OnceLock::new();
    IDLE.get_or_init(|| AtomicUsize::new(scan_pool().map_or(0, |p| p.current_num_threads())))
}

/// Up to `want` idle workers, taken from the count.
fn borrow_workers(want: usize) -> usize {
    let idle = idle_workers();
    let mut n = idle.load(Ordering::Acquire);
    loop {
        let taken = n.min(want);
        match idle.compare_exchange_weak(n, n - taken, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => return taken,
            Err(now) => n = now,
        }
    }
}

/// Gives a borrowed worker back when its helper ends, panicking or not.
struct Borrowed;

impl Drop for Borrowed {
    fn drop(&mut self) {
        idle_workers().fetch_add(1, Ordering::AcqRel);
    }
}

/// Runs `block` on each of `starts`, results in the same order. The calling
/// thread scans too, and pool workers join only if idle. Handing a round to
/// the pool queued it behind every block other queries had split there
/// first, so under load a 2 ms query waited out other queries' full scans
/// (p99 69 ms with 8 clients). Now a busy pool only means fewer hands.
fn scan_round(starts: &[usize], block: &(impl Fn(usize) -> Vec<u32> + Sync)) -> Vec<Vec<u32>> {
    let found: Vec<OnceLock<Vec<u32>>> = starts.iter().map(|_| OnceLock::new()).collect();
    let cursor = AtomicUsize::new(0);
    let work = || loop {
        let k = cursor.fetch_add(1, Ordering::Relaxed);
        let Some(&first) = starts.get(k) else { break };
        let _ = found[k].set(block(first));
    };
    let helpers = match scan_pool() {
        Some(pool) if starts.len() > 1 => {
            let n = borrow_workers(starts.len() - 1);
            (n > 0).then_some((pool, n))
        }
        _ => None,
    };
    match helpers {
        Some((pool, n)) => pool.in_place_scope(|scope| {
            for _ in 0..n {
                let borrowed = Borrowed;
                let work = &work;
                scope.spawn(move |_| {
                    let _back = borrowed;
                    work();
                });
            }
            work();
        }),
        None => work(),
    }
    found
        .into_iter()
        .map(|f| f.into_inner().unwrap_or_default())
        .collect()
}

/// Above this share of the index (1/8), a folder's subtree is read as part
/// of a scan of every entry: following its links visits entries out of
/// memory order.
const SUBTREE_SHARE: usize = 8;

/// The only entries `conds` can match when one of them confines the query
/// to a folder (`parent:`, a `path:` prefix, a hidden home folder's
/// `ParentPath`), in entry order; `None` for a scan of every entry.
fn scope(conds: &[Condition], state: &IndexState) -> Option<Vec<u32>> {
    match scope_within(conds, state, state.slots() / SUBTREE_SHARE) {
        Scope::Entries(within) => Some(within),
        Scope::Big | Scope::Everything => None,
    }
}

enum Scope {
    Entries(Vec<u32>),
    /// Confined to a folder, but more than the cap would be read.
    Big,
    Everything,
}

fn scope_within(conds: &[Condition], state: &IndexState, cap: usize) -> Scope {
    let mut big = false;
    let mut subtree = |dir: &str, reach: Reach<'_>| {
        let dir = crate::store::without_slash(dir);
        // Archive members hang off their archive's entry, not a folder's.
        if dir.is_empty() || dir.contains('!') {
            return None;
        }
        let found = state.subtree(dir, reach, cap);
        big |= found.is_none();
        found
    };
    let found = conds.iter().find_map(|c| match c {
        Condition::ParentIs(dir) => subtree(dir, Reach::Children),
        Condition::ParentPath(dir) => subtree(dir, Reach::Descendants),
        Condition::PathLike(p) => {
            let Like::Prefix(literal) = Like::new(p) else {
                return None;
            };
            let literal = std::str::from_utf8(&literal).ok()?;
            let cut = literal.rfind(['/', '\\'])?;
            // What follows the last separator only starts a name, which ends
            // at a `!` where an archive's members begin.
            let start = literal[cut + 1..].split('!').next().unwrap_or_default();
            subtree(&literal[..cut], Reach::Named(start))
        }
        _ => None,
    });
    match found {
        Some(within) => Scope::Entries(within),
        None if big => Scope::Big,
        None => Scope::Everything,
    }
}

/// The first `limit` matches of `conds` in entry order, as
/// [`matching_entries`] finds them in what [`scope`] gives. A folder of more
/// than a block's entries is gathered only when the index's first block
/// doesn't fill the limit: gathering 100,000 entries to list 100 took 4.8 ms
/// where that block takes 0.08.
fn first_matches(
    state: &IndexState,
    conds: &[Condition],
    limit: usize,
    need: Option<&Need>,
    pred: impl Fn(&EntryRef<'_>, &mut PathMemo) -> bool + Sync,
) -> Vec<u32> {
    let within = match scope_within(conds, state, FILTER_BLOCK) {
        Scope::Entries(within) => Some(within),
        Scope::Everything => None,
        Scope::Big => {
            let first = 0..FILTER_BLOCK.min(state.slots());
            let hits = matches_in(state, first, limit, need, &pred);
            if hits.len() >= limit {
                return hits;
            }
            scope(conds, state)
        }
    };
    matching_entries(state, within.as_deref(), limit, need, pred)
}

/// The first `limit` matches among entries `range`, which starts a filter
/// block.
fn matches_in(
    state: &IndexState,
    range: std::ops::Range<usize>,
    limit: usize,
    need: Option<&Need>,
    pred: impl Fn(&EntryRef<'_>, &mut PathMemo) -> bool,
) -> Vec<u32> {
    let mut memo = PathMemo::new();
    let mut hits = Vec::new();
    for start in range.clone().step_by(FILTER_BLOCK) {
        if need.is_some_and(|n| !state.block_may_match(start / FILTER_BLOCK, n)) {
            continue;
        }
        let end = (start + FILTER_BLOCK).min(range.end);
        hits.extend(
            state
                .iter_range(start..end)
                .filter(|e| pred(e, &mut memo))
                .take(limit - hits.len())
                .map(|e| e.index()),
        );
        if hits.len() >= limit {
            break;
        }
    }
    hits
}

/// The first `limit` matching entry numbers, in entry order. `need` is what
/// `pred` requires of a name, if anything, so blocks that cannot meet it are
/// not read. With `within`, only those entries are read.
fn matching_entries(
    state: &IndexState,
    within: Option<&[u32]>,
    limit: usize,
    need: Option<&Need>,
    pred: impl Fn(&EntryRef<'_>, &mut PathMemo) -> bool + Sync,
) -> Vec<u32> {
    if let Some(within) = within {
        return scan_in_blocks(within.len(), limit, |range| {
            let mut memo = PathMemo::new();
            within[range]
                .iter()
                .map(|&i| state.view(i))
                .filter(|e| pred(e, &mut memo))
                .take(limit)
                .map(|e| e.index())
                .collect()
        });
    }
    scan_in_blocks(state.slots(), limit, |range| {
        matches_in(state, range, limit, need, &pred)
    })
}

/// At most this many matches are sorted directly instead of using an order.
const DIRECT_SORT_MAX: usize = 4096;

/// The first `limit` matching entry numbers in `sort` order.
///
/// A scan comes first because walking an order visits entries in effectively
/// random memory order, which for a rare term is several times slower than
/// the scan, and the first use would also build the order. Common terms
/// reach the bound within the first blocks, so the scan costs them little.
fn sorted_entries(
    state: &IndexState,
    within: Option<&[u32]>,
    sort: Sort,
    limit: usize,
    need: Option<&Need>,
    pred: impl Fn(&EntryRef<'_>, &mut PathMemo) -> bool + Sync,
) -> Vec<u32> {
    let bound = match within {
        // Every match is in hand, so the order is walked for them alone.
        Some(_) => usize::MAX,
        None => DIRECT_SORT_MAX + 1,
    };
    let mut few = matching_entries(state, within, bound, need, &pred);
    if few.len() <= DIRECT_SORT_MAX {
        sort_numbers(state, sort.key, &mut few);
        if sort.descending {
            few.reverse();
        }
        few.truncate(limit);
        return few;
    }
    let order = state.sorted_order(sort.key);
    if within.is_some() {
        let mut hit = vec![false; state.slots()];
        for &i in &few {
            hit[i as usize] = true;
        }
        let walk = |o: &mut dyn Iterator<Item = &u32>| -> Vec<u32> {
            o.copied()
                .filter(|&i| hit[i as usize])
                .take(limit)
                .collect()
        };
        return if sort.descending {
            walk(&mut order.iter().rev())
        } else {
            walk(&mut order.iter())
        };
    }
    let at = |p: usize| {
        if sort.descending {
            order[order.len() - 1 - p]
        } else {
            order[p]
        }
    };
    scan_in_blocks(order.len(), limit, |range| {
        let mut memo = PathMemo::new();
        range
            .map(|p| state.view(at(p)))
            .filter(|e| pred(e, &mut memo))
            .take(limit)
            .map(|e| e.index())
            .collect()
    })
}

/// Filter blocks built per read lock while warming: ~1M names, tens of ms,
/// so a writer waits for one round rather than the whole build.
const WARM_ROUND: usize = 256;

impl MemoryStore {
    /// Builds the name filters ahead of the first search, which would
    /// otherwise build them all itself: 0.3-0.5 s at 10M names.
    pub fn warm_name_filters(&self) {
        let start = std::time::Instant::now();
        let mut next = 0;
        loop {
            let state = self.read_state();
            let total = state.filter_blocks();
            if next >= total {
                break;
            }
            let end = (next + WARM_ROUND).min(total);
            let build = || {
                (next..end).into_par_iter().for_each(|b| {
                    state.name_filter(b);
                });
            };
            match scan_pool() {
                Some(pool) => pool.install(build),
                None => build(),
            }
            next = end;
        }
        tracing::info!(
            "memory store: name filters ready in {} ms",
            start.elapsed().as_millis()
        );
    }

    /// Scan under one read lock; only matching entries become `FileRecord`s.
    fn collect_where(
        &self,
        limit: usize,
        need: Option<&Need>,
        pred: impl Fn(&EntryRef<'_>, &mut PathMemo) -> bool + Sync,
    ) -> Vec<FileRecord> {
        let state = self.read_state();
        matching_entries(&state, None, limit, need, pred)
            .into_iter()
            .map(|i| state.view(i).to_record())
            .collect()
    }

    pub fn has_child(&self, parent_path: &str, name_pattern: &str) -> Result<bool> {
        let state = self.read_state();
        let like = Like::new(name_pattern);
        let found = state
            .children(parent_path)
            .into_iter()
            .any(|i| like.matches(state.view(i).name_str()));
        Ok(found)
    }

    /// The direct (non-recursive) real-file children of `parent_path`.
    pub fn children_of(&self, parent_path: &str) -> Result<Vec<String>> {
        let state = self.read_state();
        Ok(state
            .children(parent_path)
            .into_iter()
            .map(|i| state.view(i))
            .filter(|e| !e.is_archive())
            .map(|e| e.path_string())
            .collect())
    }

    /// `children_of` for each of `dirs`. Each is found from its folder's
    /// links, not by a pass over every entry, which with the index paged
    /// out under memory pressure took seconds.
    pub fn children_of_many(
        &self,
        dirs: &[String],
    ) -> std::collections::HashMap<String, Vec<String>> {
        let state = self.read_state();
        dirs.iter()
            .map(|d| {
                let kids = state
                    .children(d)
                    .into_iter()
                    .map(|i| state.view(i))
                    .filter(|e| !e.is_archive())
                    .map(|e| e.path_string())
                    .collect();
                (d.clone(), kids)
            })
            .collect()
    }

    pub fn list_archive_paths(&self) -> Result<Vec<String>> {
        let state = self.read_state();
        Ok(state
            .iter()
            .filter(|e| !e.is_archive() && !e.is_dir() && e.ext_str() == Some("zip"))
            .map(|e| e.path_string())
            .collect())
    }

    pub fn search_meta(&self, filters: &MetaFilters, limit: usize) -> Result<Vec<FileRecord>> {
        Ok(self.collect_where(limit, None, |e, _| meta_filter_matches(e, filters)))
    }

    /// Entries whose name matches the `LIKE` pattern `name` and `filters`.
    pub fn search_name(
        &self,
        name: &str,
        filters: &MetaFilters,
        limit: usize,
    ) -> Result<Vec<FileRecord>> {
        let like = Like::new(name);
        let need = Need::of(std::slice::from_ref(&Compiled::NameLike(Like::new(name))));
        Ok(self.collect_where(limit, need.as_ref(), |e, _| {
            like.matches(e.name_str()) && meta_filter_matches(e, filters)
        }))
    }

    /// Entries with exactly the extension `ext` that match `filters`.
    pub fn search_extension(
        &self,
        ext: &str,
        filters: &MetaFilters,
        limit: usize,
    ) -> Result<Vec<FileRecord>> {
        Ok(self.collect_where(limit, None, |e, _| {
            e.ext_str() == Some(ext) && meta_filter_matches(e, filters)
        }))
    }

    /// All paths recursively under `dir`.
    pub fn paths_under(&self, dir: &str) -> Result<Vec<String>> {
        let state = self.read_state();
        Ok(state
            .descendants(dir)
            .into_iter()
            .map(|i| state.view(i).path_string())
            .collect())
    }

    /// Paths of real files and folders (archive entries left out) that
    /// `take` takes, given each path, whether it's hidden and whether it's a
    /// folder. Scanned in parallel: writers wait while it runs.
    pub fn paths_where(&self, take: &(dyn Fn(&str, bool, bool) -> bool + Sync)) -> Vec<String> {
        let state = self.read_state();
        let hits = scan_in_blocks(state.slots(), usize::MAX, |range| {
            state
                .iter_range(range)
                .filter(|e| !e.is_archive() && e.with_path(|p| take(p, e.is_hidden(), e.is_dir())))
                .map(|e| e.index())
                .collect()
        });
        hits.into_iter()
            .map(|i| state.view(i).path_string())
            .collect()
    }

    /// The topmost real files and folders `take` takes, given each path,
    /// whether it's hidden and whether it's a folder: nothing under one taken
    /// is looked at, or listed. Walked down the folders' links from the top,
    /// so a pattern that leaves out three quarters of the index costs a look
    /// at the rest, not a string for every path it leaves out (which peaked
    /// at a gigabyte for 2.9 million).
    pub fn topmost_where(&self, take: &(dyn Fn(&str, bool, bool) -> bool + Sync)) -> Vec<String> {
        let mut found: Vec<String> = {
            let state = self.read_state();
            state
                .topmost(|e| !e.is_archive() && e.with_path(|p| take(p, e.is_hidden(), e.is_dir())))
                .into_iter()
                .map(|i| state.view(i).path_string())
                .collect()
        };
        // An entry added before its folder is a top of its own: dropped when
        // its folder was taken.
        found.sort_unstable();
        let mut top: Vec<String> = Vec::new();
        for p in found {
            if top.last().is_some_and(|d| crate::store::is_under(&p, d)) {
                continue;
            }
            top.push(p);
        }
        top
    }

    /// The archives that inner entries name, whether the archive itself is
    /// in the index or not.
    pub fn archives_with_entries(&self) -> Vec<String> {
        let state = self.read_state();
        let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
        for e in state.iter().filter(|e| e.is_archive()) {
            e.with_archive_path(|a| {
                if let Some(a) = a
                    && !seen.contains(a)
                {
                    seen.insert(a.to_owned());
                }
            });
        }
        seen.into_iter().collect()
    }

    pub fn paths_in_archive(&self, archive_path: &str) -> Vec<String> {
        let state = self.read_state();
        state
            .archive_members(archive_path)
            .into_iter()
            .map(|i| state.view(i).path_string())
            .collect()
    }

    pub fn search_conditions(&self, conds: &[Condition], limit: usize) -> Result<Vec<FileRecord>> {
        let state = self.read_state();
        let compiled = compile(conds, &state);
        if never(&compiled) {
            return Ok(Vec::new());
        }
        let need = Need::of(&compiled);
        Ok(
            first_matches(&state, conds, limit, need.as_ref(), |e, memo| {
                all_match(&compiled, e, memo)
            })
            .into_iter()
            .map(|i| state.view(i).to_record())
            .collect(),
        )
    }

    /// Up to `limit` entries that match `conds` and that `keep` passes, in
    /// entry order from entry number `from` on, and the entry to go on from
    /// when there may be more: a page that costs the same wherever it starts,
    /// where an offset would read every earlier match again.
    pub fn rows_from(
        &self,
        conds: &[Condition],
        from: u32,
        limit: usize,
        keep: &RowKeep<'_>,
    ) -> Result<(Vec<FileRecord>, Option<u32>)> {
        let state = self.read_state();
        let compiled = compile(conds, &state);
        if limit == 0 || never(&compiled) {
            return Ok((Vec::new(), None));
        }
        let need = Need::of(&compiled);
        let mut memo = PathMemo::new();
        let fits = |e: &EntryRef<'_>, memo: &mut PathMemo| {
            if !all_match(&compiled, e, memo) {
                return None;
            }
            let r = e.to_record();
            keep(&r).then_some(r)
        };
        let mut out = Vec::new();
        if let Some(within) = scope(conds, &state) {
            let start = within.partition_point(|&i| i < from);
            for &i in &within[start..] {
                if out.len() == limit {
                    return Ok((out, Some(i)));
                }
                out.extend(fits(&state.view(i), &mut memo));
            }
            return Ok((out, None));
        }
        let slots = state.slots();
        let mut start = from as usize;
        while start < slots {
            let block = start / FILTER_BLOCK;
            let end = ((block + 1) * FILTER_BLOCK).min(slots);
            if need
                .as_ref()
                .is_none_or(|n| state.block_may_match(block, n))
            {
                for e in state.iter_range(start..end) {
                    if out.len() == limit {
                        return Ok((out, Some(e.index())));
                    }
                    out.extend(fits(&e, &mut memo));
                }
            }
            start = end;
        }
        Ok((out, None))
    }

    pub fn search_sorted(
        &self,
        conds: &[Condition],
        sort: Sort,
        limit: usize,
    ) -> Result<Vec<FileRecord>> {
        let state = self.read_state();
        let compiled = compile(conds, &state);
        if never(&compiled) {
            return Ok(Vec::new());
        }
        let need = Need::of(&compiled);
        let within = scope(conds, &state);
        Ok(sorted_entries(
            &state,
            within.as_deref(),
            sort,
            limit,
            need.as_ref(),
            |e, memo| all_match(&compiled, e, memo),
        )
        .into_iter()
        .map(|i| state.view(i).to_record())
        .collect())
    }

    /// `search_conditions` or `search_sorted` with `keep` checked on each
    /// entry that meets `conds`, as it is read: every entry is looked at, not
    /// only a first batch.
    pub fn search_where(
        &self,
        conds: &[Condition],
        sort: Option<Sort>,
        limit: usize,
        keep: &RowKeep<'_>,
    ) -> Result<Vec<FileRecord>> {
        let state = self.read_state();
        let compiled = compile(conds, &state);
        if never(&compiled) {
            return Ok(Vec::new());
        }
        let need = Need::of(&compiled);
        let pred = |e: &EntryRef<'_>, memo: &mut PathMemo| {
            all_match(&compiled, e, memo) && keep(&e.to_record())
        };
        let hits = match sort {
            Some(sort) => {
                let within = scope(conds, &state);
                sorted_entries(&state, within.as_deref(), sort, limit, need.as_ref(), pred)
            }
            None => first_matches(&state, conds, limit, need.as_ref(), pred),
        };
        Ok(hits
            .into_iter()
            .map(|i| state.view(i).to_record())
            .collect())
    }

    /// Ranks borrowed names under the read lock; only the winners are copied
    /// out.
    pub fn fuzzy_search(
        &self,
        conds: &[Condition],
        cap: usize,
        keep: &FuzzyKeep<'_>,
        rank: &FuzzyRank<'_>,
    ) -> Result<Vec<FileRecord>> {
        let state = self.read_state();
        let compiled = compile(conds, &state);
        if never(&compiled) {
            return Ok(Vec::new());
        }
        let need = Need::of(&compiled);
        let candidates: Vec<EntryRef<'_>> =
            first_matches(&state, conds, cap, need.as_ref(), |e, memo| {
                keep(e.name_str()) && all_match(&compiled, e, memo)
            })
            .into_iter()
            .map(|i| state.view(i))
            .collect();
        let names: Vec<&str> = candidates.iter().map(|e| e.name_str()).collect();
        Ok(rank(&names)
            .into_iter()
            .map(|i| candidates[i].to_record())
            .collect())
    }

    pub fn search_by_paths(
        &self,
        paths: &[String],
        conds: &[Condition],
        limit: usize,
    ) -> Result<Vec<FileRecord>> {
        let state = self.read_state();
        let compiled = compile(conds, &state);
        let mut memo = PathMemo::new();
        let mut results = Vec::new();
        for path in paths.iter().take(limit * 4) {
            if let Some(i) = state.find(path) {
                let e = state.view(i);
                if all_match(&compiled, &e, &mut memo) {
                    results.push(e.to_record());
                }
            }
            if results.len() >= limit {
                break;
            }
        }
        Ok(results)
    }

    pub fn find_dupes(
        &self,
        kind: DupeKind,
        conds: &[Condition],
        limit: usize,
    ) -> Result<Vec<FileRecord>> {
        let state = self.read_state();
        let compiled = compile(conds, &state);
        if never(&compiled) {
            return Ok(Vec::new());
        }
        Ok(match kind {
            DupeKind::Name | DupeKind::NamePart => {
                dupe_groups(&state, &compiled, |e| dupe_text(e, kind), limit)
            }
            _ => dupe_groups(&state, &compiled, |e| dupe_number(e, kind), limit),
        })
    }
}

/// The first `limit` entries of groups that share a key, group by group.
fn dupe_groups<'s, K: Ord + Send>(
    state: &'s IndexState,
    compiled: &[Compiled],
    key: impl Fn(&EntryRef<'s>) -> K,
    limit: usize,
) -> Vec<FileRecord> {
    let mut memo = PathMemo::new();
    // Reserved once: growing by doubling held the old and new buffers at
    // the same time, at 10M entries hundreds of MB more.
    let mut keyed: Vec<(K, u32)> = Vec::with_capacity(state.len());
    keyed.extend(
        state
            .iter()
            .filter(|e| !e.is_archive() && all_match(compiled, e, &mut memo))
            .map(|e| (key(&e), e.index())),
    );
    match scan_pool() {
        Some(pool) => pool.install(|| keyed.par_sort_unstable()),
        None => keyed.sort_unstable(),
    }

    let mut result = Vec::new();
    for group in keyed.chunk_by(|a, b| a.0 == b.0) {
        if group.len() <= 1 {
            continue;
        }
        for (_, i) in group {
            if result.len() >= limit {
                return result;
            }
            result.push(state.view(*i).to_record());
        }
    }
    result
}
