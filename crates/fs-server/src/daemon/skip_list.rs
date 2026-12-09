//! Following the skip list. Entries a pattern added to it now takes leave
//! the index, as they would have stayed out of a crawl; what a pattern
//! dropped from it let in comes in, as if it had just been created.

use crate::indexer::exclusions::SkipList;

use super::*;

/// Follows the skip list from the one last applied to the index (kept in
/// its meta, so a change made while fsd was stopped is followed at start),
/// and again whenever a config change rebuilds it. `ExclusionEngine::shared`
/// rebuilds the engine only when the patterns, the hidden setting, a watch
/// path's own patterns or fsd's own folders change; an unchanged list costs
/// nothing.
pub(super) async fn follow_skip_list(
    crawler: Crawler,
    tx: mpsc::Sender<IndexEvent>,
    shutdown: CancellationToken,
) {
    let mut applied: Option<(Arc<ExclusionEngine>, SkipList)> = None;
    loop {
        let (now, list, roots) = {
            let c = crawler.cfg.read().await;
            (
                ExclusionEngine::shared(&c),
                SkipList::of(&c),
                c.watch_paths.clone(),
            )
        };
        match now {
            Ok(now) if applied.as_ref().is_none_or(|(a, _)| !Arc::ptr_eq(a, &now)) => {
                let before = match &applied {
                    Some((_, l)) => Some(l.clone()),
                    None => saved(&crawler.sqlite),
                };
                if before.as_ref() != Some(&list) {
                    follow(&crawler, &tx, before, &list, &now, roots).await;
                    keep(&crawler.sqlite, &list);
                }
                applied = Some((now, list));
            }
            Ok(_) => {}
            // Kept until it's fixed: the watcher and crawls refuse it too.
            Err(e) if applied.is_some() => tracing::debug!("skip list: {e}"),
            Err(e) => tracing::warn!("skip list: {e}"),
        }
        tokio::select! {
            _ = shutdown.cancelled() => return,
            _ = tokio::time::sleep(WATCH_PATHS_POLL) => {}
        }
    }
}

/// Goes from `before` (unknown for an index older than this) to `list`.
async fn follow(
    crawler: &Crawler,
    tx: &mpsc::Sender<IndexEvent>,
    before: Option<SkipList>,
    list: &SkipList,
    now: &Arc<ExclusionEngine>,
    roots: Vec<PathBuf>,
) {
    let sweep = before.as_ref().is_none_or(|b| list.lets_in(b));
    let let_in = match before
        .as_ref()
        .filter(|b| b.lets_in(list))
        .map(SkipList::engine)
    {
        Some(Ok(e)) => Some(e),
        Some(Err(e)) => {
            tracing::warn!("skip list before: {e}");
            None
        }
        None => None,
    };
    let (excl, sqlite, tantivy) = (
        Arc::clone(now),
        Arc::clone(&crawler.sqlite),
        Arc::clone(&crawler.tantivy),
    );
    let started = std::time::Instant::now();
    let done = tokio::task::spawn_blocking(move || -> crate::error::Result<_> {
        let removed = if sweep {
            crate::indexer::crawler::sweep_skipped(&excl, &sqlite, &tantivy)?
        } else {
            0
        };
        let back = match let_in {
            Some(before) => {
                crate::indexer::crawler::newly_allowed(&before, &excl, &sqlite, &roots)?
            }
            None => Vec::new(),
        };
        Ok((removed, back))
    })
    .await;
    let back = match done {
        Ok(Ok((removed, back))) => {
            tracing::info!(
                "skip list changed: {removed} entries removed, {} let in, in {:.1}s",
                back.len(),
                started.elapsed().as_secs_f64()
            );
            back
        }
        Ok(Err(e)) => return tracing::warn!("skip list: {e}"),
        Err(e) => return tracing::warn!("skip list panicked: {e}"),
    };
    // As created: a folder is walked with the list now in force.
    for path in back {
        if tx.send(IndexEvent::Created(path)).await.is_err() {
            return;
        }
    }
}

fn saved(store: &FileStore) -> Option<SkipList> {
    let text = store.get_meta(SkipList::META).ok().flatten()?;
    serde_json::from_str(&text).ok()
}

fn keep(store: &FileStore, list: &SkipList) {
    match serde_json::to_string(list) {
        Ok(text) => {
            if let Err(e) = store.set_meta(SkipList::META, &text) {
                tracing::warn!("skip list not kept: {e}");
            }
        }
        Err(e) => tracing::warn!("skip list not kept: {e}"),
    }
}
