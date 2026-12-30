use std::sync::Arc;

use tokio::sync::RwLock;

use crate::config::Config;
use crate::error::{AppError, Result};
use crate::store::{Condition, FileRecord, FileStore, Sort, tantivy_store::TantivyStore};

use super::postfilter::{FuzzyPrefilter, apply_post_filters, asks_store, filter_match, fuzzy_rank};
use super::types::{EvalStrategy, PostFilter, QueryPlan, QueryResult};

// ---------------------------------------------------------------------------
// Execute the QueryPlan against the stores
// ---------------------------------------------------------------------------

pub async fn execute_plan(
    plan: QueryPlan,
    store: Arc<FileStore>,
    tantivy: Arc<TantivyStore>,
    config: Arc<RwLock<Config>>,
) -> Result<QueryResult> {
    let start = std::time::Instant::now();
    let cfg = config.read().await;

    let limit = plan
        .limit
        .unwrap_or(cfg.search.default_limit)
        .min(cfg.search.max_limit);
    let offset = plan.offset;
    let sort = plan.sort;

    let mut post_filters = plan.post_filters;
    let mut capped = false;
    let records = match &plan.strategy {
        EvalStrategy::IndexOnly => {
            let conds = plan.sql_conditions.clone();
            let want = limit + offset;
            let cap = cfg.search.max_filter_candidates;
            let filters = std::mem::take(&mut post_filters);
            let store2 = Arc::clone(&store);
            tokio::task::spawn_blocking(move || {
                fetch_filtered(&store2, &conds, sort, &filters, want, cap)
            })
            .await
            .map_err(|e| AppError::Query(e.to_string()))??
        }

        EvalStrategy::ContentThenIndex => {
            let query = plan.tantivy_query.clone().unwrap_or_default();
            // The page is cut from these below, so they run to its end.
            let want = limit + offset;
            let cap = cfg.search.max_filter_candidates;
            let conds = plan.sql_conditions.clone();
            // Checked along with the conditions: checked after, they would leave
            // the page short of matches further down.
            let filters = std::mem::take(&mut post_filters);
            let (store2, tv) = (Arc::clone(&store), Arc::clone(&tantivy));
            let (rows, cut) = tokio::task::spawn_blocking(move || {
                fetch_content(&store2, &tv, &query, &conds, &filters, want, cap)
            })
            .await
            .map_err(|e| AppError::Query(e.to_string()))??;
            capped = cut;
            rows
        }

        EvalStrategy::DupeSearch(kind) => {
            let kind2 = *kind;
            let conds = plan.sql_conditions.clone();
            let store2 = Arc::clone(&store);
            // The page is cut from these below, so they run to its end.
            let want = limit + offset;
            tokio::task::spawn_blocking(move || store2.find_dupes(kind2, &conds, want))
                .await
                .map_err(|e| AppError::Query(e.to_string()))??
        }

        EvalStrategy::FuzzyFilter(term) => {
            let conds = plan.sql_conditions.clone();
            let max_cands = cfg.search.max_fuzzy_candidates;
            let threshold = cfg.search.fuzzy_threshold;
            let term_clone = term.clone();
            let store2 = Arc::clone(&store);
            let prefilter = FuzzyPrefilter::new(term, threshold);

            tokio::task::spawn_blocking(move || {
                store2.fuzzy_search(
                    &conds,
                    if max_cands > 0 { max_cands } else { 50_000 },
                    &|name: &str| prefilter.could_match(name),
                    &|names: &[&str]| fuzzy_rank(names, &term_clone, threshold, limit),
                )
            })
            .await
            .map_err(|e| AppError::Query(e.to_string()))??
        }
    };

    drop(cfg);

    // Apply post-filters
    let store_ref = Arc::clone(&store);
    let filters = post_filters;
    let filtered =
        tokio::task::spawn_blocking(move || apply_post_filters(records, &filters, &store_ref))
            .await
            .map_err(|e| AppError::Query(e.to_string()))?;

    // The other strategies pick their rows by relevance or grouping, so only
    // the rows they chose can be ordered.
    let mut filtered = filtered;
    if let (Some(sort), false) = (sort, matches!(plan.strategy, EvalStrategy::IndexOnly)) {
        filtered.sort_by(|a, b| sort.compare(a, b));
    }

    let total = filtered.len();
    let hits = filtered.into_iter().skip(offset).take(limit).collect();
    let took_ms = start.elapsed().as_millis() as u64;

    Ok(QueryResult {
        hits,
        total,
        took_ms,
        mode_used: plan.strategy,
        capped,
    })
}

/// Fetches rows and applies `filters`, growing the fetch until `want` rows
/// survive, the store runs out, or `cap` rows (0 = no cap) have been read.
///
/// Filters that run in Rust can reject most fetched rows (`!regex:x` on a
/// large index), so fetching exactly `want` would return short pages.
/// IPC's `Rows`: up to `limit` entries `plan` matches, in entry order from
/// entry `from` on, and where the next page starts. Only a plan the store
/// answers alone, in its own order, can be read so.
pub fn rows_from(
    plan: &QueryPlan,
    store: &FileStore,
    from: u32,
    limit: usize,
) -> Result<(Vec<FileRecord>, Option<u32>)> {
    let refuse = |what: &str| {
        Err(AppError::Query(format!(
            "{what} can't be read a page at a time in the index's order"
        )))
    };
    match plan.strategy {
        EvalStrategy::IndexOnly => {}
        EvalStrategy::ContentThenIndex => return refuse("`content:`"),
        EvalStrategy::DupeSearch(_) => return refuse("`dupe:`"),
        EvalStrategy::FuzzyFilter(_) => return refuse("`fuzzy:`"),
    }
    if plan.sort.is_some() {
        return refuse("`sort:`");
    }
    if plan.limit.is_some() {
        return refuse("`count:`");
    }
    // `keep` runs under the store's read lock, where `child:` can't ask it.
    if plan.post_filters.iter().any(asks_store) {
        return refuse("`child:`");
    }
    let keep = |r: &FileRecord| filter_match(&plan.post_filters, r, store);
    store.rows_from(&plan.sql_conditions, from, limit, &keep)
}

pub(super) fn fetch_filtered(
    store: &FileStore,
    conds: &[Condition],
    sort: Option<Sort>,
    filters: &[PostFilter],
    want: usize,
    cap: usize,
) -> Result<Vec<FileRecord>> {
    let fetch_rows = |n: usize| match sort {
        Some(sort) => store.search_sorted(conds, sort, n),
        None => store.search_conditions(conds, n),
    };
    if filters.is_empty() {
        return fetch_rows(want);
    }
    // Checking the filters as the store reads looks at every row, so a rare
    // match past `cap` rows is still found. `child:` asks the store, so it
    // can't run inside its read.
    if !filters.iter().any(asks_store) {
        let keep = |r: &FileRecord| filter_match(filters, r, store);
        return store.search_where(conds, sort, want, &keep);
    }
    let cap = if cap == 0 { usize::MAX } else { cap.max(want) };
    let mut fetch = want.max(FIRST_FILTERED_FETCH).min(cap);
    loop {
        let rows = fetch_rows(fetch)?;
        let exhausted = rows.len() < fetch;
        let kept = apply_post_filters(rows, filters, store);
        if kept.len() >= want || exhausted || fetch >= cap {
            return Ok(kept);
        }
        // Each round refetches from the start; growing 4x keeps the total
        // work within ~1.33x of the final fetch.
        fetch = fetch.saturating_mul(4).min(cap);
    }
}

const FIRST_FILTERED_FETCH: usize = 256;

/// Up to `want` rows whose text matches `query` and that pass `conds` and
/// `filters`, best first. The matches are gone through in that order until there
/// are enough, however far down the whole index's they lie, or until `cap` of
/// them (0 = no cap) have been looked at: the second value says so.
fn fetch_content(
    store: &FileStore,
    tantivy: &TantivyStore,
    query: &str,
    conds: &[Condition],
    filters: &[PostFilter],
    want: usize,
    cap: usize,
) -> Result<(Vec<FileRecord>, bool)> {
    let mut rows = Vec::new();
    if want == 0 {
        return Ok((rows, false));
    }
    let cap = if cap == 0 { 0 } else { cap.max(want) };
    let first = want.saturating_mul(4).max(FIRST_FILTERED_FETCH);
    let mut failed = None;
    let capped = tantivy.matching_paths(query, first, cap, &mut |paths| {
        match store.search_by_paths(paths, conds, paths.len()) {
            Ok(found) => rows.extend(apply_post_filters(found, filters, store)),
            Err(e) => failed = Some(e),
        }
        failed.is_some() || rows.len() >= want
    })?;
    if let Some(e) = failed {
        return Err(e);
    }
    rows.truncate(want);
    Ok((rows, capped))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::query::{evaluator, parser};
    use crate::store::memory_store::MemoryStore;
    use std::path::Path;

    /// An index of `others` files outside `/wanted` whose text says the word
    /// more often than the three inside it.
    fn stores(others: usize) -> (Arc<FileStore>, Arc<TantivyStore>) {
        let data = tempfile::tempdir().unwrap();
        let store = Arc::new(FileStore(Arc::new(MemoryStore::new(data.path()).unwrap())));
        let tantivy = Arc::new(TantivyStore::new(Path::new(":memory:")).unwrap());
        let others = (0..others).map(|i| (format!("/other/{i}.txt"), "word word word word"));
        let wanted = [
            ("/wanted/a.txt", "word among some other things"),
            ("/wanted/b.md", "word among some other things"),
            ("/wanted/c.txt", "word among some other things, and longer"),
        ]
        .map(|(p, t)| (p.to_string(), t));
        for (path, text) in others.chain(wanted) {
            let record = FileRecord {
                id: None,
                name: path.rsplit('/').next().unwrap().to_string(),
                extension: path.rsplit('.').next().map(str::to_string),
                // Those inside are the small ones.
                size_bytes: if path.starts_with("/other") {
                    1000
                } else {
                    text.len() as u64
                },
                mtime: 0,
                ctime: 0,
                is_dir: false,
                is_hidden: false,
                is_symlink: false,
                attrib_bitmask: 0,
                content_indexed: true,
                tantivy_id: None,
                indexed_at: 0,
                archive_path: None,
                path,
            };
            store.upsert_files(std::slice::from_ref(&record)).unwrap();
            tantivy.upsert(&record, Some(text)).unwrap();
        }
        tantivy.commit().unwrap();
        tantivy.reload_reader().unwrap();
        (store, tantivy)
    }

    fn config() -> Config {
        let here = tempfile::tempdir().unwrap();
        let dir = here.path().display();
        // TOML literal strings, so Windows' backslashes stay.
        let text = format!("watch_paths = ['{dir}']\ndata_dir = '{dir}'\nlog_dir = '{dir}'");
        crate::config::from_text(&text, &here.path().join("config.toml")).unwrap()
    }

    async fn run(
        stores: &(Arc<FileStore>, Arc<TantivyStore>),
        query: &str,
        cfg: Config,
        offset: usize,
        limit: usize,
    ) -> QueryResult {
        let expr = parser::parse(query, &Default::default()).unwrap();
        let mut plan = evaluator::plan(&expr, &Default::default()).unwrap();
        plan.limit = Some(limit);
        plan.offset = offset;
        let (store, tantivy) = stores.clone();
        execute_plan(plan, store, tantivy, Arc::new(RwLock::new(cfg)))
            .await
            .unwrap()
    }

    fn names(result: &QueryResult) -> Vec<&str> {
        let mut names: Vec<&str> = result.hits.iter().map(|r| r.name.as_str()).collect();
        names.sort_unstable();
        names
    }

    #[tokio::test]
    async fn content_in_a_folder_is_not_lost_to_better_matches_elsewhere() {
        let s = stores(600);
        let all = ["a.txt", "b.md", "c.txt"];
        for (query, want) in [
            ("content:word /wanted/", &all[..]),
            ("content:word ext:md", &["b.md"][..]),
            ("content:word size:<40", &["a.txt", "b.md"][..]),
            ("content:word !/other/", &all[..]),
            ("content:word <ext:md | /wanted/>", &all[..]),
            // Checked after the rows are read, not by the store.
            ("content:word regex:^[abc]\\.", &all[..]),
        ] {
            let r = run(&s, query, config(), 0, 5).await;
            assert_eq!(names(&r), want, "{query}");
            assert_eq!(r.total, want.len(), "{query}");
        }
        // Pages of one cover the three.
        let mut paged = Vec::new();
        for offset in 0..3 {
            let r = run(&s, "content:word /wanted/", config(), offset, 1).await;
            paged.extend(r.hits.into_iter().map(|h| h.name));
        }
        paged.sort_unstable();
        assert_eq!(paged, all);
    }

    /// `search.max_filter_candidates` bounds how far down the matches are read.
    #[tokio::test]
    async fn a_content_search_says_when_its_limit_cut_it_short() {
        let s = stores(600);
        let limited = |n| {
            let mut c = config();
            c.search.max_filter_candidates = n;
            c
        };
        let r = run(&s, "content:word /wanted/", limited(100), 0, 5).await;
        assert!(r.hits.is_empty() && r.capped);
        // Enough found, or all of them looked at.
        let r = run(&s, "content:word", limited(100), 0, 5).await;
        assert!(r.hits.len() == 5 && !r.capped);
        for n in [603, 0] {
            let r = run(&s, "content:word /wanted/", limited(n), 0, 5).await;
            assert!(r.hits.len() == 3 && !r.capped, "{n}");
        }
    }
}
