use super::*;
use std::path::Path;
use tempfile::TempDir;

fn make_store(dir: &TempDir) -> Arc<FileStore> {
    use crate::store::memory_store::MemoryStore;
    let data = dir.path().join("store");
    std::fs::create_dir_all(&data).unwrap();
    Arc::new(FileStore::new(MemoryStore::new(&data).unwrap()))
}

fn make_tantivy(_dir: &TempDir) -> Arc<TantivyStore> {
    Arc::new(TantivyStore::new(Path::new(":memory:")).unwrap())
}

fn make_config(watch: &Path) -> Arc<RwLock<Config>> {
    use crate::config::*;
    Arc::new(RwLock::new(Config {
        watch_paths: vec![watch.to_path_buf()],
        data_dir: watch.join("data"),
        log_dir: watch.join("logs"),
        extensions_dir: None,
        source_path: None,
        exclusions: ExclusionConfig::default(),
        content: ContentConfig {
            extension_limits: [("txt".to_string(), 65536)].into(),
        },
        api: ApiConfig::default(),
        search: SearchConfig::default(),
        indexer: IndexerConfig::default(),
        archive_index: ArchiveIndexConfig::default(),
        macros: MacroConfig::default(),
        archive_service: ArchiveServiceConfig::default(),
        store: StoreConfig::default(),
        file_lists: Default::default(),
        watcher: Default::default(),
        disks: Default::default(),
        code: Default::default(),
        watch: Vec::new(),
    }))
}

#[tokio::test]
async fn full_crawl_indexes_all_files() {
    let dir = TempDir::new().unwrap();
    for i in 0..5 {
        std::fs::write(dir.path().join(format!("{i}.txt")), b"hello").unwrap();
    }
    let store = make_store(&dir);
    let tantivy = make_tantivy(&dir);
    let metrics = IndexMetrics::new();
    let config = make_config(dir.path());
    let token = CancellationToken::new();

    let registry = Arc::new(ArchiveRegistry::disabled());
    full_crawl(config, store.clone(), tantivy, metrics, registry, token)
        .await
        .unwrap();

    let total = store.total_files().unwrap();
    assert!(total >= 5, "expected ≥5 files, got {total}");
}

/// The date created, not Unix's ctime: a change of mode moves only that one.
/// An index with the old dates is crawled whole once.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn a_crawl_keeps_the_date_created() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let dir = TempDir::new().unwrap();
    let root = dir.path().canonicalize().unwrap().join("r");
    std::fs::create_dir_all(&root).unwrap();
    let file = root.join("a.txt");
    let made = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000);
    let f = std::fs::File::create(&file).unwrap();
    // A Mac moves the date created back to an earlier date modified.
    f.set_modified(made).unwrap();
    f.set_modified(made + std::time::Duration::from_secs(500))
        .unwrap();
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
    assert!(file.metadata().unwrap().ctime() > 1_600_000_000);

    let store = make_store(&dir);
    assert!(!has_wrong_created_dates(&store), "nothing indexed yet");
    // As an older fsd left it.
    let mut old = build_file_record(&file, &file.metadata().unwrap(), false, 1);
    old.ctime = 1_700_000_000;
    store.upsert_file(&old).unwrap();
    store.set_meta("last_crawl_time", "123").unwrap();
    assert!(has_wrong_created_dates(&store));
    full_crawl(
        make_config(&root),
        store.clone(),
        make_tantivy(&dir),
        IndexMetrics::new(),
        Arc::new(ArchiveRegistry::disabled()),
        CancellationToken::new(),
    )
    .await
    .unwrap();
    assert!(!has_wrong_created_dates(&store));
    let r = store.get_by_path(&file.to_string_lossy()).unwrap().unwrap();
    assert_eq!((r.ctime, r.mtime), (1_000_000_000, 1_000_000_500));
}

/// A crawl stopped by shutdown leaves the rows it did not reach, and is not
/// recorded as finished, so the next start crawls again.
#[tokio::test]
async fn a_crawl_stopped_for_shutdown_removes_nothing() {
    let dir = TempDir::new().unwrap();
    let root = crate::config::without_verbatim(dir.path().canonicalize().unwrap()).join("r");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("known.txt"), b"x").unwrap();
    let store = make_store(&dir);
    let crawl = |shutdown: CancellationToken| {
        crawl_roots(
            make_config(&root),
            Scope::default(),
            store.clone(),
            make_tantivy(&dir),
            IndexMetrics::new(),
            Arc::new(ArchiveRegistry::disabled()),
            shutdown,
        )
    };
    crawl(CancellationToken::new()).await.unwrap();
    let finished = store.get_meta("last_crawl_time").unwrap();
    assert!(finished.is_some());

    std::fs::write(root.join("unseen.txt"), b"x").unwrap();
    let stopped = CancellationToken::new();
    stopped.cancel();
    crawl(stopped).await.unwrap();
    let has = |p: &Path| store.get_by_path(&p.to_string_lossy()).unwrap().is_some();
    assert!(has(&root.join("known.txt")), "not swept");
    assert!(!has(&root.join("unseen.txt")), "not walked");
    assert_eq!(store.get_meta("last_crawl_time").unwrap(), finished);
}

/// What is in a folder that can't be opened isn't known to be gone.
#[cfg(unix)]
#[tokio::test]
async fn a_folder_that_cannot_be_opened_keeps_its_rows() {
    use std::os::unix::fs::PermissionsExt;
    let dir = TempDir::new().unwrap();
    let root = dir.path().canonicalize().unwrap().join("r");
    let closed = root.join("closed");
    std::fs::create_dir_all(&closed).unwrap();
    std::fs::write(closed.join("a.txt"), b"x").unwrap();
    std::fs::write(root.join("gone.txt"), b"x").unwrap();
    let store = make_store(&dir);
    let crawl = || {
        crawl_roots(
            make_config(&root),
            Scope::default(),
            store.clone(),
            make_tantivy(&dir),
            IndexMetrics::new(),
            Arc::new(ArchiveRegistry::disabled()),
            CancellationToken::new(),
        )
    };
    let has = |p: PathBuf| store.get_by_path(&p.to_string_lossy()).unwrap().is_some();
    crawl().await.unwrap();
    std::fs::remove_file(root.join("gone.txt")).unwrap();
    let mode = |m| std::fs::set_permissions(&closed, std::fs::Permissions::from_mode(m)).unwrap();
    mode(0o000);
    // Root opens it anyway, and finds the same.
    crawl().await.unwrap();
    mode(0o755);
    assert!(has(closed.join("a.txt")));
    assert!(!has(root.join("gone.txt")));
}

/// A folder macOS keeps fsd out of isn't read, and what was indexed there
/// stays. Once fsd is let in, its watch path is to be crawled.
#[tokio::test]
async fn a_folder_kept_out_keeps_its_rows_until_fsd_is_let_in() {
    use crate::indexer::exclusions::tests::KEPT_OUT;
    let dir = TempDir::new().unwrap();
    let root = crate::config::without_verbatim(dir.path().canonicalize().unwrap()).join("r");
    let private = root.join("private");
    std::fs::create_dir_all(&private).unwrap();
    std::fs::write(private.join("known.txt"), b"x").unwrap();
    std::fs::write(root.join("open.txt"), b"x").unwrap();
    let store = make_store(&dir);
    let crawl = || {
        crawl_roots(
            make_config(&root),
            Scope::default(),
            store.clone(),
            make_tantivy(&dir),
            IndexMetrics::new(),
            Arc::new(ArchiveRegistry::disabled()),
            CancellationToken::new(),
        )
    };
    let has = |p: &Path| store.get_by_path(&p.to_string_lossy()).unwrap().is_some();
    let let_in = |root: &Path| {
        let cfg = make_config(root);
        let excl = ExclusionEngine::for_config(&cfg.try_read().unwrap()).unwrap();
        let_in_since(&store, &excl, root)
    };
    crawl().await.unwrap();
    assert!(!let_in(&root), "nothing was left out");

    KEPT_OUT.set(vec![private.clone()]);
    std::fs::write(private.join("new.txt"), b"x").unwrap();
    std::fs::remove_file(root.join("open.txt")).unwrap();
    crawl().await.unwrap();
    assert!(has(&private.join("known.txt")), "not swept");
    assert!(!has(&private.join("new.txt")), "not walked");
    assert!(!has(&root.join("open.txt")));
    assert!(!let_in(&root), "still kept out");

    // The watch path itself.
    KEPT_OUT.set(vec![root.clone()]);
    crawl().await.unwrap();
    assert!(has(&private.join("known.txt")), "not swept");
    assert!(!has(&private.join("new.txt")), "not walked");

    KEPT_OUT.take();
    assert!(let_in(&root));
    crawl().await.unwrap();
    assert!(has(&private.join("new.txt")));
    assert!(!let_in(&root), "crawled");
}

/// A kept folder (a watch path the crawled root took in) is not walked
/// again: its rows survive the sweep as they were, in both stores.
#[tokio::test]
async fn a_kept_folder_is_tagged_not_walked() {
    use crate::store::memory_store::MemoryStore;
    let dir = TempDir::new().unwrap();
    let root = crate::config::without_verbatim(dir.path().canonicalize().unwrap()).join("r");
    let child = root.join("child");
    std::fs::create_dir_all(&child).unwrap();
    std::fs::write(child.join("known.txt"), b"x").unwrap();
    let data = dir.path().join("mem");
    std::fs::create_dir(&data).unwrap();
    let stores = [
        make_store(&dir),
        Arc::new(FileStore::new(MemoryStore::new(&data).unwrap())),
    ];
    for store in stores {
        let crawl = |scope: Scope| {
            crawl_roots(
                make_config(&root),
                scope,
                store.clone(),
                make_tantivy(&dir),
                IndexMetrics::new(),
                Arc::new(ArchiveRegistry::disabled()),
                CancellationToken::new(),
            )
        };
        crawl(Scope::default()).await.unwrap();
        std::fs::write(child.join("unseen.txt"), b"x").unwrap();
        std::fs::write(root.join("beside.txt"), b"x").unwrap();
        crawl(Scope {
            roots: Some(vec![root.clone()]),
            keep: vec![child.clone()],
        })
        .await
        .unwrap();
        let has = |p: &Path| store.get_by_path(&p.to_string_lossy()).unwrap().is_some();
        assert!(has(&child.join("known.txt")), "kept through the sweep");
        assert!(!has(&child.join("unseen.txt")), "not walked");
        assert!(has(&root.join("beside.txt")), "the rest is walked");
        std::fs::remove_file(child.join("unseen.txt")).unwrap();
        std::fs::remove_file(root.join("beside.txt")).unwrap();
    }
}

/// The daemon's own folders under a watch path stay out of the index: its
/// writes there would otherwise come back as events forever.
#[tokio::test]
async fn the_data_and_log_folders_are_not_crawled() {
    let dir = TempDir::new().unwrap();
    let root = crate::config::without_verbatim(dir.path().canonicalize().unwrap());
    std::fs::create_dir_all(root.join("data")).unwrap();
    std::fs::create_dir_all(root.join("logs")).unwrap();
    std::fs::write(root.join("data").join("index.fsid"), b"x").unwrap();
    std::fs::write(root.join("logs").join("fs.log"), b"x").unwrap();
    std::fs::write(root.join("kept.txt"), b"x").unwrap();
    let store = make_store(&dir);
    let registry = Arc::new(ArchiveRegistry::disabled());
    full_crawl(
        make_config(&root),
        store.clone(),
        make_tantivy(&dir),
        IndexMetrics::new(),
        registry,
        CancellationToken::new(),
    )
    .await
    .unwrap();
    let has = |p: &Path| store.get_by_path(&p.to_string_lossy()).unwrap().is_some();
    assert!(has(&root.join("kept.txt")));
    assert!(!has(&root.join("data")));
    assert!(!has(&root.join("data").join("index.fsid")));
    assert!(!has(&root.join("logs").join("fs.log")));
}

#[tokio::test]
async fn excluded_pattern_not_indexed() {
    let dir = TempDir::new().unwrap();
    std::fs::write(dir.path().join("skip.log"), b"should be excluded").unwrap();
    std::fs::write(dir.path().join("keep.txt"), b"should be indexed").unwrap();

    use crate::config::*;
    let config = Arc::new(RwLock::new(Config {
        watch_paths: vec![dir.path().to_path_buf()],
        data_dir: dir.path().join("data"),
        log_dir: dir.path().join("logs"),
        extensions_dir: None,
        source_path: None,
        exclusions: ExclusionConfig {
            path_patterns: vec!["**/*.log".into()],
            exclude_hidden: false,
            max_content_size_bytes: 0,
            skip_network_content: false,
        },
        content: ContentConfig {
            extension_limits: Default::default(),
        },
        api: ApiConfig::default(),
        search: SearchConfig::default(),
        indexer: IndexerConfig::default(),
        archive_index: ArchiveIndexConfig::default(),
        macros: MacroConfig::default(),
        archive_service: ArchiveServiceConfig::default(),
        store: StoreConfig::default(),
        file_lists: Default::default(),
        watcher: Default::default(),
        disks: Default::default(),
        code: Default::default(),
        watch: Vec::new(),
    }));

    let tmpdir2 = TempDir::new().unwrap();
    let store = make_store(&tmpdir2);
    let tantivy = make_tantivy(&tmpdir2);
    let metrics = IndexMetrics::new();
    let registry = Arc::new(ArchiveRegistry::disabled());
    let token = CancellationToken::new();

    full_crawl(config, store.clone(), tantivy, metrics, registry, token)
        .await
        .unwrap();

    let skip_path = dir.path().join("skip.log").to_string_lossy().into_owned();
    assert!(
        store.get_by_path(&skip_path).unwrap().is_none(),
        "excluded file should not be indexed"
    );
}

#[tokio::test]
async fn delete_event_removes_record() {
    let dir = TempDir::new().unwrap();
    let file = dir.path().join("victim.txt");
    std::fs::write(&file, b"bye").unwrap();

    let tmpdir2 = TempDir::new().unwrap();
    let store = make_store(&tmpdir2);
    let tantivy = make_tantivy(&tmpdir2);
    let metrics = IndexMetrics::new();
    let config = make_config(dir.path());

    // Insert the record manually
    let meta = std::fs::metadata(&file).unwrap();
    let record = build_file_record(&file, &meta, false, unix_now());
    store.upsert_file(&record).unwrap();

    // Now fire Delete event
    let registry = Arc::new(ArchiveRegistry::disabled());
    process_event(
        IndexEvent::Deleted(file.clone()),
        config,
        store.clone(),
        tantivy,
        metrics,
        registry,
    )
    .await;

    let path_str = file.to_string_lossy().into_owned();
    assert!(store.get_by_path(&path_str).unwrap().is_none());
}

fn stores(dir: &TempDir) -> Stores {
    Stores {
        store: make_store(dir),
        tantivy: make_tantivy(dir),
        metrics: Arc::new(IndexMetrics::default()),
        registry: Arc::new(ArchiveRegistry::disabled()),
    }
}

#[tokio::test]
async fn a_batch_keeps_each_paths_last_event() {
    let data = TempDir::new().unwrap();
    let watch = TempDir::new().unwrap();
    let cfg = make_config(watch.path()).read().await.clone();
    let stores = stores(&data);
    let kept = watch.path().join("kept.txt");
    let gone = watch.path().join("gone.txt");
    std::fs::write(&kept, b"x").unwrap();

    // gone.txt was created and then deleted; kept.txt deleted, then back.
    std::fs::write(&gone, b"x").unwrap();
    let mut events = vec![IndexEvent::Created(gone.clone())];
    std::fs::remove_file(&gone).unwrap();
    events.extend([
        IndexEvent::Deleted(gone.clone()),
        IndexEvent::Deleted(kept.clone()),
        IndexEvent::Created(kept.clone()),
    ]);
    apply_file_events(events, &cfg, &stores);

    let path = |p: &Path| p.to_string_lossy().into_owned();
    assert!(stores.store.get_by_path(&path(&kept)).unwrap().is_some());
    assert!(stores.store.get_by_path(&path(&gone)).unwrap().is_none());
    assert_eq!(stores.metrics.events_processed.load(Ordering::Relaxed), 4);
}

#[tokio::test]
async fn a_deleted_folder_takes_its_subtree_and_later_events_still_apply() {
    let data = TempDir::new().unwrap();
    let watch = TempDir::new().unwrap();
    let cfg = make_config(watch.path()).read().await.clone();
    let stores = stores(&data);
    let folder = watch.path().join("f");
    std::fs::create_dir(&folder).unwrap();
    std::fs::write(folder.join("a.txt"), b"x").unwrap();
    // Unseen folder: its contents come from a walk.
    apply_file_events(vec![IndexEvent::Created(folder.clone())], &cfg, &stores);
    let child = folder.join("a.txt").to_string_lossy().into_owned();
    assert!(stores.store.get_by_path(&child).unwrap().is_some());

    std::fs::remove_dir_all(&folder).unwrap();
    let other = watch.path().join("other.txt");
    std::fs::write(&other, b"x").unwrap();
    apply_file_events(
        vec![
            IndexEvent::Deleted(folder.clone()),
            IndexEvent::Created(other.clone()),
        ],
        &cfg,
        &stores,
    );
    assert!(stores.store.get_by_path(&child).unwrap().is_none());
    let other = other.to_string_lossy().into_owned();
    assert!(stores.store.get_by_path(&other).unwrap().is_some());
}

#[tokio::test]
async fn a_crawl_records_how_many_entries_each_root_had() {
    let data = TempDir::new().unwrap();
    let watch = TempDir::new().unwrap();
    for i in 0..3 {
        std::fs::write(watch.path().join(format!("{i}.txt")), b"x").unwrap();
    }
    let store = make_store(&data);
    let config = make_config(watch.path());
    let root = config.read().await.watch_paths[0]
        .to_string_lossy()
        .into_owned();
    assert_eq!(last_entries(&store, &root), 0);
    full_crawl(
        config,
        store.clone(),
        make_tantivy(&data),
        IndexMetrics::new(),
        Arc::new(ArchiveRegistry::disabled()),
        CancellationToken::new(),
    )
    .await
    .unwrap();
    // The root folder and its three files.
    assert_eq!(last_entries(&store, &root), 4);
}

#[test]
fn excluded_paths_drop_out_of_watcher_events() {
    use crate::config::ExclusionConfig;
    let excl = ExclusionEngine::new(&ExclusionConfig {
        path_patterns: vec!["**/data/**".into()],
        ..Default::default()
    })
    .unwrap();
    let p = |s: &str| std::path::PathBuf::from(s);
    let events = without_excluded(
        vec![
            IndexEvent::Modified(p("/w/data/files.db-wal")),
            IndexEvent::Created(p("/w/a.txt")),
            IndexEvent::Renamed {
                from: p("/w/b.txt"),
                to: p("/w/data/b.txt"),
            },
            IndexEvent::Renamed {
                from: p("/w/data/c.txt"),
                to: p("/w/c.txt"),
            },
            IndexEvent::Deleted(p("/w/data/seg.idx")),
            IndexEvent::Created(p("/elsewhere/d.txt")),
            // A watch path renamed away: it is offline, not gone.
            IndexEvent::Deleted(p("/w")),
        ],
        &excl,
        &[p("/w")],
    );
    let shown: Vec<String> = events.iter().map(|e| format!("{e:?}")).collect();
    assert_eq!(
        shown,
        [
            r#"Created("/w/a.txt")"#,
            r#"Deleted("/w/b.txt")"#,
            r#"Created("/w/c.txt")"#
        ]
    );
}

#[tokio::test]
async fn an_unseen_folder_under_an_unindexed_parent_is_not_walked() {
    let data = TempDir::new().unwrap();
    let watch = TempDir::new().unwrap();
    let cfg = make_config(watch.path()).read().await.clone();
    let stores = stores(&data);
    // An alias of an indexed folder looks like this: its parent is unknown.
    let deep = watch.path().join("unknown").join("alias");
    std::fs::create_dir_all(&deep).unwrap();
    std::fs::write(deep.join("f.txt"), b"x").unwrap();
    apply_file_events(vec![IndexEvent::Created(deep.clone())], &cfg, &stores);
    let child = deep.join("f.txt").to_string_lossy().into_owned();
    assert!(stores.store.get_by_path(&child).unwrap().is_none());
}

/// A folder of eleven entries, more than `WALK_CHUNK`, and their paths.
fn eleven_under(dir: &std::path::Path) -> Vec<String> {
    let mut paths = Vec::new();
    for d in ["a", "b"] {
        let sub = dir.join(d);
        std::fs::create_dir_all(&sub).unwrap();
        paths.push(sub.to_string_lossy().into_owned());
        for i in 0..4 {
            let f = sub.join(format!("{i}.txt"));
            std::fs::write(&f, b"x").unwrap();
            paths.push(f.to_string_lossy().into_owned());
        }
    }
    let f = dir.join("top.txt");
    std::fs::write(&f, b"x").unwrap();
    paths.push(f.to_string_lossy().into_owned());
    paths
}

#[tokio::test]
async fn an_unseen_folder_bigger_than_a_chunk_is_stored_whole() {
    let data = TempDir::new().unwrap();
    let watch = TempDir::new().unwrap();
    let cfg = make_config(watch.path()).read().await.clone();
    let stores = stores(&data);
    let new = watch.path().join("new");
    let paths = eleven_under(&new);
    apply_file_events(vec![IndexEvent::Created(new.clone())], &cfg, &stores);
    for p in paths.iter().chain([&new.to_string_lossy().into_owned()]) {
        assert!(stores.store.get_by_path(p).unwrap().is_some(), "{p}");
    }
}

#[tokio::test]
async fn a_moved_folder_bigger_than_a_chunk_is_stored_whole() {
    let data = TempDir::new().unwrap();
    let watch = TempDir::new().unwrap();
    let config = make_config(watch.path());
    let store = make_store(&data);
    let from = watch.path().join("from");
    let to = watch.path().join("to");
    eleven_under(&from);
    std::fs::rename(&from, &to).unwrap();
    process_event(
        IndexEvent::Renamed {
            from: from.clone(),
            to: to.clone(),
        },
        config,
        store.clone(),
        make_tantivy(&data),
        IndexMetrics::new(),
        Arc::new(ArchiveRegistry::disabled()),
    )
    .await;
    for p in eleven_under(&to)
        .iter()
        .chain([&to.to_string_lossy().into_owned()])
    {
        assert!(store.get_by_path(p).unwrap().is_some(), "{p}");
    }
}

#[cfg(not(target_os = "macos"))]
#[test]
fn a_folder_marked_swept_is_not_swept_again_soon() {
    let parent = "/mark-swept-test/a";
    mark_swept([parent]);
    let due = |p: &str| !sweeps::due([p.to_owned()].into()).is_empty();
    assert!(!due(parent));
    assert!(due("/mark-swept-test/b"));
}

// A live event for one entry sweeps its vanished siblings. A vanished
// directory must take its subtree with it: catch-up compares a directory's
// children with the index, so an orphaned row under a missing parent row is
// never found again.
#[tokio::test]
async fn sibling_sweep_removes_a_vanished_directory_with_its_contents() {
    let dir = TempDir::new().unwrap();
    let gone = dir.path().join("gone");
    std::fs::create_dir(&gone).unwrap();
    let child = gone.join("child.txt");
    std::fs::write(&child, b"x").unwrap();
    let fresh = dir.path().join("fresh.txt");
    std::fs::write(&fresh, b"y").unwrap();

    let tmpdir2 = TempDir::new().unwrap();
    let store = make_store(&tmpdir2);
    for p in [&gone, &child] {
        let meta = std::fs::metadata(p).unwrap();
        store
            .upsert_file(&build_file_record(p, &meta, false, unix_now()))
            .unwrap();
    }
    std::fs::remove_dir_all(&gone).unwrap();

    process_event(
        IndexEvent::Modified(fresh.clone()),
        make_config(dir.path()),
        store.clone(),
        make_tantivy(&tmpdir2),
        IndexMetrics::new(),
        Arc::new(ArchiveRegistry::disabled()),
    )
    .await;

    assert!(
        store
            .get_by_path(&fresh.to_string_lossy())
            .unwrap()
            .is_some()
    );
    assert!(
        store
            .get_by_path(&gone.to_string_lossy())
            .unwrap()
            .is_none()
    );
    assert!(
        store
            .get_by_path(&child.to_string_lossy())
            .unwrap()
            .is_none(),
        "the vanished directory's child was left behind"
    );
}

/// A pattern added to the skip list takes what the index already holds out
/// of both stores, from either kind of store; the rest stays.
#[tokio::test]
async fn a_pattern_added_sweeps_what_it_now_skips() {
    use crate::store::memory_store::MemoryStore;
    let dir = TempDir::new().unwrap();
    let root = crate::config::without_verbatim(dir.path().canonicalize().unwrap()).join("r");
    std::fs::create_dir_all(root.join("keep")).unwrap();
    std::fs::create_dir_all(root.join("cache").join("deep")).unwrap();
    std::fs::write(root.join("keep").join("a.txt"), b"keepzebra").unwrap();
    std::fs::write(root.join("cache").join("b.txt"), b"skipzebra").unwrap();
    std::fs::write(root.join("cache").join("deep").join("c.txt"), b"x").unwrap();
    let data = dir.path().join("mem");
    std::fs::create_dir(&data).unwrap();
    let stores = [
        make_store(&dir),
        Arc::new(FileStore::new(MemoryStore::new(&data).unwrap())),
    ];
    for store in stores {
        let cfg = make_config(&root);
        let tantivy = make_tantivy(&dir);
        crawl_roots(
            Arc::clone(&cfg),
            Scope::default(),
            store.clone(),
            Arc::clone(&tantivy),
            IndexMetrics::new(),
            Arc::new(ArchiveRegistry::disabled()),
            CancellationToken::new(),
        )
        .await
        .unwrap();
        let has = |p: &Path| store.get_by_path(&p.to_string_lossy()).unwrap().is_some();
        let found = |word: &str| {
            tantivy.commit().unwrap();
            tantivy.reload_reader().unwrap();
            tantivy.paths_matching(word, 10).len()
        };
        assert!(has(&root.join("cache").join("b.txt")));
        assert_eq!(found("skipzebra"), 1);

        // Nothing skipped yet: nothing goes.
        let excl = ExclusionEngine::for_config(&*cfg.read().await).unwrap();
        assert_eq!(sweep_skipped(&excl, &store, &tantivy).unwrap(), 0);

        cfg.write().await.exclusions.path_patterns = vec!["**/cache".into(), "**/cache/**".into()];
        let excl = ExclusionEngine::for_config(&*cfg.read().await).unwrap();
        // The folder, counted once with what's in it.
        assert_eq!(sweep_skipped(&excl, &store, &tantivy).unwrap(), 1);
        assert!(!has(&root.join("cache")));
        assert!(!has(&root.join("cache").join("b.txt")));
        assert!(!has(&root.join("cache").join("deep").join("c.txt")));
        assert!(has(&root.join("keep").join("a.txt")));
        assert_eq!(found("skipzebra"), 0);
        assert_eq!(found("keepzebra"), 1);
    }
}

/// What a dropped pattern left out is found among the indexed folders'
/// names, and comes in as created, its folder walked and its text indexed.
#[tokio::test]
async fn a_pattern_dropped_lets_in_what_it_skipped() {
    use crate::indexer::exclusions::SkipList;
    use crate::store::memory_store::MemoryStore;
    let dir = TempDir::new().unwrap();
    let root = crate::config::without_verbatim(dir.path().canonicalize().unwrap()).join("r");
    std::fs::create_dir_all(root.join("keep").join("cache").join("deep")).unwrap();
    std::fs::write(root.join("keep").join("a.txt"), b"x").unwrap();
    std::fs::write(root.join("keep").join("cache").join("b.txt"), b"backzebra").unwrap();
    std::fs::write(
        root.join("keep").join("cache").join("deep").join("c.txt"),
        b"x",
    )
    .unwrap();
    std::fs::write(root.join("keep").join("d.log"), b"x").unwrap();
    let data = dir.path().join("mem");
    std::fs::create_dir(&data).unwrap();
    let stores = [
        make_store(&dir),
        Arc::new(FileStore::new(MemoryStore::new(&data).unwrap())),
    ];
    for store in stores {
        let cfg = make_config(&root);
        cfg.write().await.exclusions.path_patterns =
            vec!["**/cache".into(), "**/*.log".into(), "**/*.tmp".into()];
        let tantivy = make_tantivy(&dir);
        crawl_roots(
            Arc::clone(&cfg),
            Scope::default(),
            store.clone(),
            Arc::clone(&tantivy),
            IndexMetrics::new(),
            Arc::new(ArchiveRegistry::disabled()),
            CancellationToken::new(),
        )
        .await
        .unwrap();
        let has = |p: &Path| store.get_by_path(&p.to_string_lossy()).unwrap().is_some();
        let cache = root.join("keep").join("cache");
        assert!(!has(&cache));
        assert!(!has(&root.join("keep").join("d.log")));

        let before = SkipList::of(&*cfg.read().await).engine().unwrap();
        // Dropped: the folder pattern and the logs; the .tmp one stays.
        cfg.write().await.exclusions.path_patterns = vec!["**/*.tmp".into()];
        let now = ExclusionEngine::for_config(&*cfg.read().await).unwrap();
        let back = newly_allowed(&before, &now, &store, std::slice::from_ref(&root)).unwrap();
        assert_eq!(back, vec![cache.clone(), root.join("keep").join("d.log")]);

        process_events(
            back.into_iter().map(IndexEvent::Created).collect(),
            Arc::clone(&cfg),
            store.clone(),
            Arc::clone(&tantivy),
            IndexMetrics::new(),
            Arc::new(ArchiveRegistry::disabled()),
        )
        .await;
        assert!(has(&cache));
        assert!(has(&cache.join("deep").join("c.txt")));
        assert!(has(&root.join("keep").join("d.log")));
        tantivy.commit().unwrap();
        tantivy.reload_reader().unwrap();
        let hits = tantivy.paths_matching("backzebra", 10);
        assert_eq!(hits.len(), 1);
    }
}

/// Crawls `root` with `patterns` and `hidden`, applies a change to each of
/// `changed`, and returns which of them the index then holds.
async fn indexed_after_changes(
    dir: &TempDir,
    root: &Path,
    patterns: &[&str],
    hidden: bool,
    changed: &[PathBuf],
) -> Vec<bool> {
    let cfg = make_config(root);
    {
        let mut c = cfg.write().await;
        c.exclusions.path_patterns = patterns.iter().map(|p| p.to_string()).collect();
        c.exclusions.exclude_hidden = hidden;
    }
    let store = make_store(dir);
    let tantivy = make_tantivy(dir);
    let registry = Arc::new(ArchiveRegistry::disabled());
    // Refused for a list with a bad pattern, which one test is about.
    let _ = full_crawl(
        Arc::clone(&cfg),
        store.clone(),
        Arc::clone(&tantivy),
        IndexMetrics::new(),
        Arc::clone(&registry),
        CancellationToken::new(),
    )
    .await;
    process_events(
        changed.iter().cloned().map(IndexEvent::Modified).collect(),
        cfg,
        store.clone(),
        tantivy,
        IndexMetrics::new(),
        registry,
    )
    .await;
    changed
        .iter()
        .map(|p| store.get_by_path(&p.to_string_lossy()).unwrap().is_some())
        .collect()
}

#[tokio::test]
async fn a_change_inside_a_folder_left_out_stays_out() {
    // The watch path is itself in a hidden folder, which doesn't count.
    for (folder, patterns, hidden) in [
        ("cache", &["**/cache"][..], false),
        (".cache", &[][..], true),
    ] {
        let dir = TempDir::new().unwrap();
        let root = crate::config::without_verbatim(dir.path().canonicalize().unwrap())
            .join(".top")
            .join("r");
        let deep = root.join(folder).join("deep");
        std::fs::create_dir_all(&deep).unwrap();
        let files = [
            root.join(folder).join("a.txt"),
            deep.join("b.txt"),
            root.join("kept.txt"),
        ];
        for f in &files {
            std::fs::write(f, b"x").unwrap();
        }
        assert_eq!(
            indexed_after_changes(&dir, &root, patterns, hidden, &files).await,
            [false, false, true],
            "{folder}"
        );
    }
}

#[tokio::test]
async fn changes_are_dropped_while_a_pattern_is_bad() {
    let dir = TempDir::new().unwrap();
    let root = crate::config::without_verbatim(dir.path().canonicalize().unwrap()).join("r");
    std::fs::create_dir_all(root.join("data")).unwrap();
    let own = root.join("data").join("own.txt");
    std::fs::write(&own, b"x").unwrap();
    assert_eq!(
        indexed_after_changes(&dir, &root, &["**/[cache/**"], false, &[own]).await,
        [false]
    );
}

#[tokio::test]
async fn ignore_files_leave_nothing_out_of_a_crawl() {
    let dir = TempDir::new().unwrap();
    let top = crate::config::without_verbatim(dir.path().canonicalize().unwrap()).join("top");
    let root = top.join("r");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(top.join(".ignore"), b"above.txt\n").unwrap();
    std::fs::write(root.join(".ignore"), b"here.txt\n").unwrap();
    for f in ["above.txt", "here.txt"] {
        std::fs::write(root.join(f), b"x").unwrap();
    }
    let store = make_store(&dir);
    full_crawl(
        make_config(&root),
        store.clone(),
        make_tantivy(&dir),
        IndexMetrics::new(),
        Arc::new(ArchiveRegistry::disabled()),
        CancellationToken::new(),
    )
    .await
    .unwrap();
    for f in ["above.txt", "here.txt"] {
        let path = root.join(f);
        assert!(
            store
                .get_by_path(&path.to_string_lossy())
                .unwrap()
                .is_some(),
            "{f}"
        );
    }
}

/// A folder a client opens: what the index holds of it is compared with the
/// disk, and the differences applied as the watcher's would be.
#[tokio::test]
async fn a_folder_checked_is_brought_up_to_date() {
    let dir = TempDir::new().unwrap();
    let top = crate::config::without_verbatim(dir.path().canonicalize().unwrap());
    let root = top.join("r");
    let a = root.join("a");
    std::fs::create_dir_all(a.join("old").join("deep")).unwrap();
    for f in ["kept.txt", "grown.txt", "gone.txt", "old/deep/x.txt"] {
        std::fs::write(a.join(f), b"x").unwrap();
    }
    let cfg = make_config(&root);
    {
        let mut c = cfg.write().await;
        c.data_dir = top.join("data");
        c.log_dir = top.join("logs");
        c.exclusions.path_patterns = vec!["**/*.tmp".into(), "**/cache".into()];
    }
    let (store, tantivy) = (make_store(&dir), make_tantivy(&dir));
    let registry = Arc::new(ArchiveRegistry::disabled());
    full_crawl(
        Arc::clone(&cfg),
        store.clone(),
        Arc::clone(&tantivy),
        IndexMetrics::new(),
        Arc::clone(&registry),
        CancellationToken::new(),
    )
    .await
    .unwrap();
    let config = cfg.read().await.clone();
    let differ = |d: &Path| folder_differences(d, &config, &store).unwrap();
    assert_eq!(differ(&a), vec![]);
    assert_eq!(differ(&root), vec![]);

    std::fs::write(a.join("grown.txt"), b"longer").unwrap();
    std::fs::remove_file(a.join("gone.txt")).unwrap();
    std::fs::remove_dir_all(a.join("old")).unwrap();
    std::fs::create_dir_all(a.join("new").join("in")).unwrap();
    std::fs::write(a.join("new").join("in").join("y.txt"), b"y").unwrap();
    std::fs::write(a.join("left.tmp"), b"t").unwrap();
    std::fs::create_dir_all(a.join("cache")).unwrap();

    let mut found = differ(&a);
    found.sort_by_key(|e| format!("{e:?}"));
    assert_eq!(
        found,
        vec![
            IndexEvent::Created(a.join("new")),
            IndexEvent::Deleted(a.join("gone.txt")),
            IndexEvent::Deleted(a.join("old")),
            IndexEvent::Modified(a.join("grown.txt")),
        ]
    );
    // A folder not indexed yet is walked from its topmost new folder.
    assert_eq!(
        differ(&a.join("new").join("in")),
        vec![IndexEvent::Created(a.join("new"))]
    );
    // Left out by a pattern, outside the watch path (by `..` too), or gone.
    for d in [
        a.join("cache"),
        top.clone(),
        root.join("..").join("data"),
        a.join("nowhere"),
    ] {
        assert_eq!(differ(&d), vec![], "{}", d.display());
    }

    process_events(
        found,
        Arc::clone(&cfg),
        store.clone(),
        tantivy,
        IndexMetrics::new(),
        registry,
    )
    .await;
    assert_eq!(differ(&a), vec![]);
    let row = |p: &str| store.get_by_path(&a.join(p).to_string_lossy()).unwrap();
    assert_eq!(row("grown.txt").unwrap().size_bytes, 6);
    assert!(row("new/in/y.txt").is_some());
    assert!(row("old/deep/x.txt").is_none() && row("gone.txt").is_none());

    // A watch path that is away keeps its entries.
    std::fs::rename(&root, top.join("away")).unwrap();
    assert_eq!(differ(&root), vec![]);
    assert_eq!(differ(&a), vec![]);
}

/// What is behind a link is indexed where it really is, and a link's own row
/// doesn't differ after each crawl.
#[cfg(unix)]
#[tokio::test]
async fn a_link_is_not_checked_through() {
    let dir = TempDir::new().unwrap();
    let root = dir.path().canonicalize().unwrap().join("r");
    std::fs::create_dir_all(root.join("real")).unwrap();
    std::fs::write(root.join("real/a.txt"), b"a").unwrap();
    std::os::unix::fs::symlink(root.join("real"), root.join("link")).unwrap();
    std::os::unix::fs::symlink(root.join("real/a.txt"), root.join("a")).unwrap();
    let cfg = make_config(&root);
    cfg.write().await.data_dir = dir.path().join("data");
    let store = make_store(&dir);
    full_crawl(
        Arc::clone(&cfg),
        store.clone(),
        make_tantivy(&dir),
        IndexMetrics::new(),
        Arc::new(ArchiveRegistry::disabled()),
        CancellationToken::new(),
    )
    .await
    .unwrap();
    let config = cfg.read().await.clone();
    let differ = |d: &Path| folder_differences(d, &config, &store).unwrap();
    assert_eq!(differ(&root), vec![]);
    std::fs::write(root.join("real/b.txt"), b"b").unwrap();
    assert_eq!(differ(&root.join("link")), vec![]);
    assert_eq!(differ(&root.join("real")).len(), 1);
}

/// An unplugged external disk inside a watch path keeps its entries through
/// crawls, its own ejection and the sweep of the folder it mounts in, while
/// other files that are gone lose theirs. Its folder in the test isn't a mount
/// point, so it's unplugged throughout.
#[tokio::test]
async fn an_unplugged_disk_keeps_its_entries_and_other_gone_files_do_not() {
    let dir = TempDir::new().unwrap();
    let root = crate::config::without_verbatim(dir.path().canonicalize().unwrap()).join("r");
    let mounts = root.join("mounts/me");
    let disk = mounts.join("Photos");
    let photo = disk.join("2024/a.jpg");
    std::fs::create_dir_all(photo.parent().unwrap()).unwrap();
    std::fs::write(&photo, b"x").unwrap();
    // The same name with more after it is another folder.
    let other = mounts.join("Photos 2/b.jpg");
    std::fs::create_dir_all(other.parent().unwrap()).unwrap();
    std::fs::write(&other, b"x").unwrap();
    for f in ["gone.txt", "swept.txt", "stays.txt"] {
        std::fs::write(mounts.join(f), b"x").unwrap();
    }
    let store = make_store(&dir);
    let tantivy = make_tantivy(&dir);
    let config = make_config(&root);
    let data = config.read().await.data_dir.clone();
    std::fs::create_dir_all(&data).unwrap();
    let crawl = || {
        crawl_roots(
            config.clone(),
            Scope::default(),
            store.clone(),
            tantivy.clone(),
            IndexMetrics::new(),
            Arc::new(ArchiveRegistry::disabled()),
            CancellationToken::new(),
        )
    };
    let events = |events: Vec<IndexEvent>| {
        process_events(
            events,
            config.clone(),
            store.clone(),
            tantivy.clone(),
            IndexMetrics::new(),
            Arc::new(ArchiveRegistry::disabled()),
        )
    };
    let has = |p: &Path| store.get_by_path(&p.to_string_lossy()).unwrap().is_some();
    crawl().await.unwrap();
    assert!(has(&photo) && has(&other));

    crate::disks_kept::keep_for_test(&data, &disk);
    std::fs::remove_dir_all(&disk).unwrap();
    std::fs::remove_dir_all(other.parent().unwrap()).unwrap();
    std::fs::remove_file(mounts.join("gone.txt")).unwrap();
    events(vec![
        IndexEvent::Deleted(photo.clone()),
        IndexEvent::Deleted(disk.clone()),
        IndexEvent::Modified(disk.clone()),
        IndexEvent::Deleted(mounts.clone()),
        IndexEvent::Deleted(other.parent().unwrap().to_path_buf()),
        IndexEvent::Deleted(mounts.join("gone.txt")),
    ])
    .await;
    assert!(has(&disk) && has(&photo), "ejected");
    assert!(!has(&other) && !has(&mounts.join("gone.txt")));

    std::fs::remove_file(mounts.join("swept.txt")).unwrap();
    let cfg = config.read().await.clone();
    let folder = [mounts.to_string_lossy().into_owned()];
    sweeps::sweep(&folder, &cfg, &store, &tantivy, false);
    assert!(has(&disk) && has(&photo), "swept around");
    assert!(!has(&mounts.join("swept.txt")));

    std::fs::remove_file(mounts.join("stays.txt")).unwrap();
    crawl().await.unwrap();
    assert!(has(&disk) && has(&photo), "crawled around");
    assert!(!has(&mounts.join("stays.txt")));

    config.write().await.disks.keep_unplugged = false;
    crawl().await.unwrap();
    assert!(!has(&disk) && !has(&photo), "the option is off");
}

/// A `[[watch]]` table inside a watch path sets content for its folder,
/// either way, in a crawl and for changes after it, archives' entries too.
#[tokio::test]
async fn a_folders_own_content_setting_holds_inside_a_watch_path() {
    use crate::config::RootConfig;
    let dir = TempDir::new().unwrap();
    let base = crate::config::without_verbatim(dir.path().canonicalize().unwrap());
    let (on, off) = (base.join("on"), base.join("off"));
    let folders = [
        on.clone(),
        on.join("private"),
        off.clone(),
        off.join("notes"),
    ];
    for f in &folders {
        std::fs::create_dir_all(f).unwrap();
    }
    let table = |path: &Path, content| RootConfig {
        path: path.to_path_buf(),
        mode: Default::default(),
        poll_secs: 900,
        content,
        exclude: Vec::new(),
    };
    let cfg = make_config(&on);
    {
        let mut c = cfg.write().await;
        c.watch_paths.push(off.clone());
        c.watch = vec![
            table(&folders[1], false),
            table(&off, false),
            table(&folders[3], true),
        ];
        c.archive_index.enabled = true;
        c.archive_index.formats = vec!["zip".into()];
        c.archive_index.inner_extension_limits = [("md".to_string(), 65536)].into();
    }
    let write = |word: &str| {
        for (i, f) in folders.iter().enumerate() {
            std::fs::write(f.join(format!("{word}.txt")), format!("{word}{i}")).unwrap();
            let zipped = format!("{word}zip{i}");
            let zip = ferry_zip::write([("in.md", zipped.as_bytes(), false)].into_iter()).unwrap();
            std::fs::write(f.join(format!("{word}.zip")), zip).unwrap();
        }
    };
    let store = make_store(&dir);
    let tantivy = make_tantivy(&dir);
    let registry = Arc::new(ArchiveRegistry::disabled());
    // Which of the four folders have their file's text, then their archive's.
    let with_text = |word: &str| {
        tantivy.commit().unwrap();
        tantivy.reload_reader().unwrap();
        let has = |w: String| !tantivy.paths_matching(&w, 10).is_empty();
        let files: Vec<bool> = (0..4).map(|i| has(format!("{word}{i}"))).collect();
        let zips: Vec<bool> = (0..4).map(|i| has(format!("{word}zip{i}"))).collect();
        (files, zips)
    };
    let want = vec![true, false, false, true];

    write("crawled");
    full_crawl(
        Arc::clone(&cfg),
        store.clone(),
        Arc::clone(&tantivy),
        IndexMetrics::new(),
        Arc::clone(&registry),
        CancellationToken::new(),
    )
    .await
    .unwrap();
    assert_eq!(with_text("crawled"), (want.clone(), want.clone()), "crawl");

    write("watched");
    let changed = folders
        .iter()
        .flat_map(|f| [f.join("watched.txt"), f.join("watched.zip")])
        .map(IndexEvent::Created)
        .collect();
    process_events(
        changed,
        cfg,
        store.clone(),
        Arc::clone(&tantivy),
        IndexMetrics::new(),
        registry,
    )
    .await;
    assert_eq!(with_text("watched"), (want.clone(), want), "changes");
}
