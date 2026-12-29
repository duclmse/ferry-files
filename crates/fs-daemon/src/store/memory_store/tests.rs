use super::matching::{glob_match, glob_nocase_match, like_match};
use super::state::Reach;
use super::*;
use tempfile::TempDir;

fn sample(path: &str) -> FileRecord {
    FileRecord {
        id: None,
        path: path.to_owned(),
        name: path.split('/').next_back().unwrap_or(path).to_owned(),
        extension: Some("rs".into()),
        size_bytes: 1024,
        mtime: 1_000_000,
        ctime: 1_000_000,
        is_dir: false,
        is_hidden: false,
        is_symlink: false,
        attrib_bitmask: 0,
        content_indexed: false,
        tantivy_id: None,
        indexed_at: 1_000_000,
        archive_path: None,
    }
}

fn make_store() -> MemoryStore {
    MemoryStore::new(std::path::Path::new(":memory-test:")).unwrap()
}

#[test]
fn upsert_and_get() {
    let store = make_store();
    store.upsert_file(&sample("/a/b.rs"));
    assert!(store.get_by_path("/a/b.rs").unwrap().is_some());
    assert!(store.get_by_path("/a/c.rs").unwrap().is_none());
}

#[test]
fn remove_updates_index() {
    let store = make_store();
    store.upsert_file(&sample("/a/b.rs"));
    store.upsert_file(&sample("/a/c.rs"));
    store.remove_file("/a/b.rs");
    assert!(store.get_by_path("/a/b.rs").unwrap().is_none());
    assert!(store.get_by_path("/a/c.rs").unwrap().is_some());
}

#[test]
fn total_files_excludes_archive_entries() {
    let store = make_store();
    store.upsert_file(&sample("/real.rs"));
    let mut inner = sample("/z.zip!/inner.rs");
    inner.archive_path = Some("/z.zip".into());
    store.upsert_file(&inner);
    assert_eq!(store.total_files(), 1);
    assert_eq!(store.total_archive_entries(), 1);
    store.upsert_file(&dir("/d"));
    assert_eq!(store.entry_counts(), (1, 1));
}

#[test]
fn search_conditions_name_like() {
    let store = make_store();
    store.upsert_file(&sample("/a/foo.rs"));
    store.upsert_file(&sample("/a/bar.toml"));
    let results = store
        .search_conditions(&[Condition::NameLike("%foo%".into())], 100)
        .unwrap();
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].path, "/a/foo.rs");
}

#[test]
fn crawl_generation_remove_stale() {
    let store = make_store();
    store.upsert_file(&sample("/w/keep.rs"));
    store.upsert_file(&sample("/w/stale.rs"));
    let generation = store.begin_crawl_generation();
    store.batch_upsert_crawl(&[(sample("/w/keep.rs"), "/w".into())], generation);
    let removed = store.remove_stale_for_root("/w", generation);
    assert_eq!(removed, 1);
    assert!(store.get_by_path("/w/keep.rs").unwrap().is_some());
    assert!(store.get_by_path("/w/stale.rs").unwrap().is_none());
}

/// A disk's own folder ends in the separator its files' paths go on from.
#[test]
fn a_crawl_of_a_whole_disk_removes_what_is_gone() {
    for (root, keep, gone, elsewhere) in [
        ("/", "/w/keep.rs", "/w/gone.rs", "C:\\x.rs"),
        ("C:\\", "C:\\w\\keep.rs", "C:\\gone.rs", "D:\\x.rs"),
    ] {
        let store = make_store();
        store.upsert_file(&dir(root));
        for p in [keep, gone, elsewhere] {
            store.upsert_file(&sample(p));
        }
        let generation = store.begin_crawl_generation();
        let rows = [dir(root), sample(keep)].map(|r| (r, root.to_owned()));
        store.batch_upsert_crawl(&rows, generation);
        assert_eq!(store.remove_stale_for_root(root, generation), 1);
        for (p, there) in [(root, true), (keep, true), (gone, false), (elsewhere, true)] {
            assert_eq!(store.get_by_path(p).unwrap().is_some(), there, "{p}");
        }
        assert!(!store.paths_under(root).unwrap().contains(&root.to_owned()));
    }
}

#[test]
fn flush_and_reload() {
    let dir = TempDir::new().unwrap();
    {
        let store = MemoryStore::new(dir.path()).unwrap();
        store.upsert_file(&sample("/a/b.rs"));
        store.flush_to_disk(dir.path()).unwrap();
    }
    let store2 = MemoryStore::new(dir.path()).unwrap();
    assert!(store2.get_by_path("/a/b.rs").unwrap().is_some());
}

#[test]
fn search_name_like() {
    let store = make_store();
    store.upsert_file(&sample("/a/foo.rs"));
    store.upsert_file(&sample("/a/bar.toml"));
    let results = store
        .search_name("%foo%", &MetaFilters::default(), 100)
        .unwrap();
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].name, "foo.rs");
    let all = store
        .search_name("%", &MetaFilters::default(), 100)
        .unwrap();
    assert_eq!(all.len(), 2);
}

#[test]
fn search_extension_exact() {
    let store = make_store();
    store.upsert_file(&sample("/a/foo.rs"));
    let mut toml = sample("/a/bar.toml");
    toml.extension = Some("toml".into());
    store.upsert_file(&toml);
    let rs = store
        .search_extension("rs", &MetaFilters::default(), 100)
        .unwrap();
    assert_eq!(rs.len(), 1);
    assert_eq!(rs[0].name, "foo.rs");
}

#[test]
fn paths_under_returns_subtree() {
    let store = make_store();
    store.upsert_file(&sample("/root/a/x.rs"));
    store.upsert_file(&sample("/root/a/b/y.rs"));
    store.upsert_file(&sample("/root/c/z.rs"));
    store.upsert_file(&sample("/other/w.rs"));
    let mut paths = store.paths_under("/root/a").unwrap();
    paths.sort();
    assert_eq!(paths, vec!["/root/a/b/y.rs", "/root/a/x.rs"]);
}

#[test]
fn folder_totals_sum_files_at_any_depth() {
    let store = make_store();
    let dir = |p: &str| FileRecord {
        is_dir: true,
        size_bytes: 0,
        extension: None,
        ..sample(p)
    };
    for d in ["/root", "/root/a", "/root/a/b", "/root/empty", "/root/c"] {
        store.upsert_file(&dir(d));
    }
    store.upsert_file(&sample("/root/a/x.rs"));
    store.upsert_file(&FileRecord {
        size_bytes: 5_000_000_000,
        ..sample("/root/a/b/big.rs")
    });
    store.upsert_file(&sample("/root/c/z.zip"));
    store.upsert_file(&FileRecord {
        archive_path: Some("/root/c/z.zip".into()),
        ..sample("/root/c/z.zip!/in.rs")
    });
    store.upsert_file(&sample("/other/w.rs"));
    let t = store.folder_totals("/ROOT/");
    assert_eq!((t.files, t.folders), (3, 4), "{t:?}");
    assert_eq!(
        t.bytes,
        5_000_000_000 + 2 * 1024,
        "wide sizes are read whole"
    );
    assert!(t.indexed);
    assert_eq!(t.bare, vec!["/root/empty".to_owned()]);
    let all = store.folder_totals("/");
    assert_eq!(all.files, 4);
    assert!(!store.folder_totals("/nowhere").indexed);
}

#[test]
fn like_match_wildcards() {
    assert!(like_match("hello world", "%world"));
    assert!(like_match("hello world", "hello%"));
    assert!(like_match("hello world", "%ello%"));
    assert!(!like_match("hello world", "%xyz%"));
    assert!(like_match("Hello", "hello")); // case-insensitive
}

#[test]
fn glob_match_wildcards() {
    assert!(glob_match("file.rs", "*.rs"));
    assert!(glob_match("file.rs", "file.*"));
    assert!(!glob_match("FILE.rs", "file.*")); // case-sensitive
    assert!(glob_match("file.rs", "????.rs"));
}

// ---------------------------------------------------------------------------
// Compact layout
// ---------------------------------------------------------------------------

/// `FileRecord` has no `PartialEq`; its `Debug` output covers every field.
/// The memory store does not keep `indexed_at`: it comes back 0.
fn assert_same(got: Option<FileRecord>, want: &FileRecord) {
    let want = FileRecord {
        indexed_at: 0,
        ..want.clone()
    };
    assert_eq!(format!("{got:?}"), format!("{:?}", Some(want)));
}

#[test]
fn ext_conditions_match_by_extension_number() {
    let store = make_store();
    let mut txt = sample("/e/notes.txt");
    txt.extension = Some("txt".into());
    let mut none = sample("/e/Makefile");
    none.extension = None;
    for r in [sample("/e/a.rs"), txt, none] {
        store.upsert_file(&r);
    }
    let paths = |conds: &[Condition]| -> Vec<String> {
        let mut v: Vec<String> = store
            .search_conditions(conds, 100)
            .unwrap()
            .into_iter()
            .map(|r| r.path)
            .collect();
        v.sort();
        v
    };
    let ext = |xs: &[&str]| Condition::ExtIn(xs.iter().map(|x| x.to_string()).collect());
    assert_eq!(paths(&[ext(&["rs"])]), ["/e/a.rs"]);
    assert_eq!(paths(&[ext(&["zzq", "txt"])]), ["/e/notes.txt"]);
    // Case matters.
    assert!(paths(&[ext(&["RS"])]).is_empty());
    assert!(paths(&[ext(&["zzq"])]).is_empty());
    assert_eq!(
        paths(&[Condition::Or(vec![
            vec![ext(&["zzq"])],
            vec![Condition::NameLike("Make%".into())],
        ])]),
        ["/e/Makefile"]
    );
    assert_eq!(
        paths(&[Condition::Not(vec![ext(&["zzq"])])]).len(),
        3,
        "an extension no entry has rules nothing out under not"
    );
}

#[test]
fn values_too_wide_for_an_entry_survive_search_and_reload() {
    // Each of these overflows one of the entry's narrow fields, so it is kept
    // in the entry's side row; a plain record next to them needs none.
    let dir = TempDir::new().unwrap();
    let long_dir = format!("/{}", "d".repeat(70_000));
    let mut deep = sample(&format!("{long_dir}/deep.rs"));
    deep.mtime = -86_400;
    let mut future = sample("/a/future.rs");
    future.mtime = i64::from(u32::MAX) + 10;
    future.ctime = i64::from(u32::MAX);
    future.indexed_at = i64::MAX;
    future.attrib_bitmask = 1 << 20 | fs_protocol::attrib::HIDDEN;
    let mut member = sample(&format!("{long_dir}.zip!/m.rs"));
    member.archive_path = Some(format!("{long_dir}.zip"));
    let records = [sample("/a/plain.rs"), deep, future, member];
    {
        let store = MemoryStore::new(dir.path()).unwrap();
        for r in &records {
            store.upsert_file(r);
        }
        for r in &records {
            assert_same(store.get_by_path(&r.path).unwrap(), r);
        }
        store.flush_to_disk(dir.path()).unwrap();
    }
    let store = MemoryStore::new(dir.path()).unwrap();
    for r in &records {
        assert_same(store.get_by_path(&r.path).unwrap(), r);
    }
    assert_eq!(
        store.read_state().extras(),
        3,
        "only the overflowing entries have a side row"
    );
}

#[test]
fn sizes_extensions_and_names_too_wide_for_an_entry_survive_reload() {
    // 4 GiB and up; an extension numbered past what the entry holds; a name
    // that does not start after the last separator.
    let dir = TempDir::new().unwrap();
    let mut big = sample("/a/big.iso");
    big.extension = Some("iso".into());
    big.size_bytes = 5 << 30;
    let mut slash = sample("/a/x\\y");
    slash.name = "x\\y".into();
    slash.extension = None;
    let mut late = sample("/a/late.zz-last");
    late.extension = Some("zz-last".into());
    let records = [big, slash, late];
    {
        let store = MemoryStore::new(dir.path()).unwrap();
        store.upsert_file(&sample("/a"));
        // Fill every extension number the entry holds.
        let fill: Vec<FileRecord> = (0..u16::MAX as usize)
            .map(|i| {
                let mut r = sample(&format!("/fill/f.e{i}"));
                r.extension = Some(format!("e{i}"));
                r
            })
            .collect();
        for r in &fill {
            store.upsert_file(r);
        }
        for r in &records {
            store.upsert_file(r);
            assert_same(store.get_by_path(&r.path).unwrap(), r);
        }
        let found = store
            .search_extension("zz-last", &MetaFilters::default(), 10)
            .unwrap();
        assert_eq!(found.len(), 1);
        store.flush_to_disk(dir.path()).unwrap();
    }
    let store = MemoryStore::new(dir.path()).unwrap();
    for r in &records {
        assert_same(store.get_by_path(&r.path).unwrap(), r);
    }
    let big = store
        .search_meta(
            &MetaFilters {
                min_size: Some(4 << 30),
                ..MetaFilters::default()
            },
            10,
        )
        .unwrap();
    assert_eq!(big.len(), 1);
    assert_eq!(big[0].size_bytes, 5 << 30);
}

#[test]
fn trimming_keeps_a_little_room_and_every_entry() {
    let dir = TempDir::new().unwrap();
    let store = MemoryStore::new(dir.path()).unwrap();
    store.reserve(200_000, 4_000_000);
    let records: Vec<FileRecord> = (0..50_000)
        .map(|i| sample(&format!("/t/f{i}.rs")))
        .collect();
    for r in &records {
        store.upsert_file(r);
    }
    store.trim();
    {
        let st = store.read_state();
        let (entries, tails, _) = st.capacities();
        assert!(entries <= 50_000 + 4096, "{entries}");
        assert!(tails < 4_000_000, "{tails}");
    }
    for r in records.iter().step_by(997) {
        assert_same(store.get_by_path(&r.path).unwrap(), r);
    }
}

#[test]
fn a_snapshot_keeps_meta_generation_and_odd_records() {
    let dir = TempDir::new().unwrap();
    let mut odd = sample("/a/odd.rs");
    odd.name = "renamed".into();
    odd.archive_path = Some("/elsewhere.zip".into());
    odd.id = Some(7);
    odd.tantivy_id = Some("t7".into());
    {
        let store = MemoryStore::new(dir.path()).unwrap();
        store.upsert_file(&sample("/a/b.rs"));
        store.upsert_file(&odd);
        store.set_meta("last_crawl_time", "123");
        store.set_usn_checkpoint(42);
        let generation = store.begin_crawl_generation();
        store.batch_upsert_crawl(&[(sample("/w/x.rs"), "/w".into())], generation);
        store.flush_to_disk(dir.path()).unwrap();
    }
    let store = MemoryStore::new(dir.path()).unwrap();
    assert_eq!(store.get_meta("last_crawl_time").as_deref(), Some("123"));
    assert_eq!(store.get_usn_checkpoint(), 42);
    assert_same(store.get_by_path("/a/odd.rs").unwrap(), &odd);
    // The crawl generation counter survived, so the tagged entry is current.
    let generation = store.begin_crawl_generation();
    assert_eq!(generation, 2i64);
    store.batch_upsert_crawl(&[(sample("/w/x.rs"), "/w".into())], generation);
    assert_eq!(store.remove_stale_for_root("/w", generation), 0);
}

#[test]
fn records_round_trip_exactly() {
    let store = make_store();
    let mut dir = sample("/a/dir");
    dir.is_dir = true;
    dir.extension = None;
    let mut inner = sample("/a/x.zip!/in/f.txt");
    inner.extension = Some("txt".into());
    inner.archive_path = Some("/a/x.zip".into());
    let mut flags = sample("/a/.h");
    flags.is_hidden = true;
    flags.is_symlink = true;
    flags.content_indexed = true;
    flags.attrib_bitmask = 0x22;
    flags.size_bytes = u64::MAX;
    flags.mtime = -5;
    let mut empty_name = sample("/a/e");
    empty_name.name = String::new();
    for r in [&dir, &inner, &flags, &empty_name] {
        store.upsert_file(r);
    }
    for r in [&dir, &inner, &flags, &empty_name] {
        assert_same(store.get_by_path(&r.path).unwrap(), r);
    }
    assert_eq!(store.total_archive_entries(), 1);
    assert_eq!(store.remove_archive_entries("/a/x.zip"), 1);
}

#[test]
fn replace_updates_fields_and_side_table() {
    let store = make_store();
    let mut r = sample("/a/b.rs");
    r.tantivy_id = Some("t".into());
    store.upsert_file(&r);
    r.tantivy_id = None;
    r.size_bytes = 5;
    store.upsert_file(&r);
    assert_same(store.get_by_path("/a/b.rs").unwrap(), &r);
    assert_eq!(store.total_files(), 1);
}

#[test]
fn many_removals_keep_index_consistent_and_compact() {
    let store = make_store();
    let paths: Vec<String> = (0..2000)
        .map(|i| format!("/d/{i:04}/file_{i}.rs"))
        .collect();
    for (i, p) in paths.iter().enumerate() {
        let mut r = sample(p);
        if i % 3 == 0 {
            r.id = Some(i as i64);
        }
        store.upsert_file(&r);
    }
    for p in paths.iter().step_by(2) {
        assert!(store.remove_file(p));
    }
    assert!(!store.remove_file(&paths[0]));
    for (i, p) in paths.iter().enumerate() {
        let got = store.get_by_path(p).unwrap();
        if i % 2 == 0 {
            assert!(got.is_none(), "{p} should be gone");
        } else {
            let got = got.unwrap();
            assert_eq!(&got.path, p);
            assert_eq!(got.id, (i % 3 == 0).then_some(i as i64));
        }
    }
    assert_eq!(store.total_files(), 1000);
    assert_eq!(store.remove_directory("/d"), 1000);
    assert_eq!(store.total_files(), 0);
}

#[test]
fn a_truncated_snapshot_is_rejected() {
    let dir = TempDir::new().unwrap();
    {
        let store = MemoryStore::new(dir.path()).unwrap();
        store.upsert_file(&sample("/a/b.rs"));
        store.flush_to_disk(dir.path()).unwrap();
    }
    let p = dir.path().join("index.fsid");
    let mut bytes = std::fs::read(&p).unwrap();
    bytes.truncate(bytes.len() - 3);
    std::fs::write(&p, bytes).unwrap();
    let store = MemoryStore::new(dir.path()).unwrap();
    assert_eq!(store.total_files(), 0);
}

#[test]
fn fuzzy_search_materializes_ranked_winners_only() {
    let store = make_store();
    for p in ["/a/main.rs", "/a/lib.rs", "/b/main.rs"] {
        store.upsert_file(&sample(p));
    }
    let conds = [Condition::ParentPath("/b".into())];
    let hits = store
        .fuzzy_search(&conds, 100, &|_| true, &|names: &[&str]| {
            names
                .iter()
                .enumerate()
                .filter(|(_, n)| n.starts_with('m'))
                .map(|(i, _)| i)
                .collect()
        })
        .unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].path, "/b/main.rs");
}

// ---------------------------------------------------------------------------
// Parent-pointer tree (phase 3 follow-up)
// ---------------------------------------------------------------------------

fn dir(path: &str) -> FileRecord {
    let mut r = sample(path);
    r.is_dir = true;
    r.extension = None;
    r
}

fn paths(records: Vec<FileRecord>) -> Vec<String> {
    let mut v: Vec<String> = records.into_iter().map(|r| r.path).collect();
    v.sort();
    v
}

#[test]
fn removed_parent_keeps_children_resolvable_and_revives() {
    let store = make_store();
    for r in [
        dir("/w"),
        dir("/w/src"),
        sample("/w/src/a.rs"),
        sample("/w/src/b.rs"),
    ] {
        store.upsert_file(&r);
    }
    assert!(store.remove_file("/w/src"));
    assert!(store.get_by_path("/w/src").unwrap().is_none());
    assert_same(
        store.get_by_path("/w/src/a.rs").unwrap(),
        &sample("/w/src/a.rs"),
    );
    let under = [Condition::ParentPath("/w/src".into())];
    assert_eq!(
        paths(store.search_conditions(&under, 10).unwrap()),
        ["/w/src/a.rs", "/w/src/b.rs"]
    );
    assert_eq!(store.children_of("/w/src").unwrap().len(), 2);
    assert!(store.children_of("/w").unwrap().is_empty());

    store.upsert_file(&dir("/w/src"));
    assert_same(store.get_by_path("/w/src").unwrap(), &dir("/w/src"));
    assert_eq!(store.children_of("/w").unwrap(), ["/w/src"]);
    assert_eq!(store.total_files(), 4);
    assert_eq!(store.remove_directory("/w"), 3);
    assert_eq!(store.total_files(), 1);
}

#[test]
fn prefix_predicates_match_whole_components_only() {
    let store = make_store();
    for r in [
        dir("/a"),
        sample("/a/x.rs"),
        dir("/ab"),
        sample("/ab/y.rs"),
        sample("/a/d/z.rs"),
    ] {
        store.upsert_file(&r);
    }
    assert_eq!(store.paths_under("/a").unwrap().len(), 2);
    assert_eq!(store.children_of("/a").unwrap(), ["/a/x.rs"]);
    assert!(store.has_child("/ab", "y%").unwrap());
    assert!(!store.has_child("/a", "z%").unwrap());
    assert_eq!(store.children_of("").unwrap().len(), 2);
    let depth = [Condition::DepthOp(CmpOp::Eq, 3)];
    assert_eq!(
        paths(store.search_conditions(&depth, 10).unwrap()),
        ["/a/d/z.rs"]
    );
    let like = [Condition::PathLike("%b/y%".into())];
    assert_eq!(
        paths(store.search_conditions(&like, 10).unwrap()),
        ["/ab/y.rs"]
    );
}

#[test]
fn children_of_finds_children_added_before_their_folder() {
    let store = make_store();
    for r in [
        sample(r"C:\w\early.rs"),
        dir(r"C:\w"),
        sample(r"C:\w\late.rs"),
        sample(r"C:\w\d\deep.rs"),
        sample(r"C:\wx\other.rs"),
    ] {
        store.upsert_file(&r);
    }
    let mut kids = store.children_of(r"C:\w").unwrap();
    kids.sort();
    assert_eq!(kids, [r"C:\w\early.rs", r"C:\w\late.rs"]);
}

#[test]
fn children_of_many_answers_as_children_of_does_for_each() {
    let store = make_store();
    for r in [
        sample("/w/early.rs"),
        dir("/w"),
        sample("/w/late.rs"),
        dir("/w/d"),
        sample("/w/d/deep.rs"),
        sample("/wx/other.rs"),
    ] {
        store.upsert_file(&r);
    }
    let dirs = ["/w", "/w/d", "/missing"].map(String::from);
    let all = store.children_of_many(&dirs);
    for d in &dirs {
        let mut many = all[d].clone();
        many.sort();
        let mut one = store.children_of(d).unwrap();
        one.sort();
        assert_eq!(many, one, "{d}");
    }
    assert!(store.children_of_many(&[]).is_empty());
}

#[test]
fn remove_tree_takes_a_folder_with_what_is_under_it_and_a_file_alone() {
    let store = make_store();
    for r in [
        dir("/w"),
        dir("/w/d"),
        sample("/w/d/deep.rs"),
        sample("/w/keep.rs"),
        sample("/wx/other.rs"),
    ] {
        store.upsert_file(&r);
    }
    assert_eq!(store.remove_tree("/w/d"), Some((2, true)));
    assert_eq!(store.remove_tree("/w/keep.rs"), Some((1, false)));
    assert_eq!(store.remove_tree("/nowhere"), None);
    assert!(store.get_by_path("/w").unwrap().is_some());
    assert!(store.get_by_path("/wx/other.rs").unwrap().is_some());
    assert!(store.get_by_path("/w/d/deep.rs").unwrap().is_none());
}

#[test]
fn archive_members_share_the_archive_entry() {
    let store = make_store();
    let mut zip = sample("/a/x.zip");
    zip.extension = Some("zip".into());
    let member = |p: &str| {
        let mut r = sample(p);
        r.archive_path = Some("/a/x.zip".into());
        r
    };
    store.upsert_file(&dir("/a"));
    store.upsert_file(&zip);
    for p in ["/a/x.zip!/top.rs", "/a/x.zip!/d", "/a/x.zip!/d/f.rs"] {
        store.upsert_file(&member(p));
    }
    for p in ["/a/x.zip!/top.rs", "/a/x.zip!/d/f.rs"] {
        assert_same(store.get_by_path(p).unwrap(), &member(p));
    }
    let of = [Condition::ArchiveOf("/a/x.zip".into())];
    assert_eq!(store.search_conditions(&of, 10).unwrap().len(), 3);
    assert_eq!(store.list_archive_paths().unwrap(), ["/a/x.zip"]);
    assert_eq!(store.children_of("/a").unwrap(), ["/a/x.zip"]);
    assert_eq!(store.remove_archive_entries("/a/x.zip"), 3);
    assert_eq!(store.total_files(), 2);
}

#[test]
fn an_archives_entries_are_found_however_they_were_added() {
    let store = make_store();
    let member = |zip: &str, p: &str| {
        let mut r = sample(&format!("{zip}!/{p}"));
        r.archive_path = Some(zip.into());
        r
    };
    let x = "/a/x.zip";
    // Before the archive itself, so with no parent, and after it; in folders
    // listed and not; and in an archive inside it.
    store.upsert_file(&member(x, "early.rs"));
    store.upsert_file(&member(x, "e/early.rs"));
    store.upsert_file(&dir("/a"));
    store.upsert_file(&sample(x));
    for p in [
        "late.rs",
        "d",
        "d/f.rs",
        "in.zip",
        "in.zip!/deep.rs",
        "q/r/s.rs",
    ] {
        store.upsert_file(&member(x, p));
    }
    // Others' entries, and real files with names like it.
    let others = [
        member("/a/x.zip2", "f.rs"),
        member("/a/y.zip", "f.rs"),
        member("/b/x.zip", "f.rs"),
        sample("/a/x.zip!"),
        sample("/a/x.zip!y/f.rs"),
        sample("/a/x.zip/f.rs"),
    ];
    for r in &others {
        store.upsert_file(r);
    }
    // Its parent is the file above, not the archive.
    store.upsert_file(&member(x, "last.rs"));

    let scan = || {
        let mut v = paths(
            store
                .search_conditions(&[Condition::ArchiveOf(x.into())], 100)
                .unwrap(),
        );
        v.sort();
        v
    };
    let mut found = store.paths_in_archive(x);
    found.sort();
    assert_eq!(found.len(), 9);
    assert_eq!(found, scan());

    assert_eq!(store.remove_archive_entries(x), 9);
    assert!(scan().is_empty() && store.paths_in_archive(x).is_empty());
    assert_eq!(store.remove_archive_entries(x), 0);
    assert!(store.get_by_path(x).unwrap().is_some());
    for r in &others {
        assert!(store.get_by_path(&r.path).unwrap().is_some(), "{}", r.path);
    }
    // Indexed again after the archive's own entry went.
    store.upsert_file(&member(x, "d/f.rs"));
    store.remove_file(x);
    assert_eq!(store.remove_archive_entries(x), 1);
}

#[test]
fn compaction_keeps_ghost_ancestors_and_snapshot_round_trips() {
    let dir_path = TempDir::new().unwrap();
    let store = MemoryStore::new(dir_path.path()).unwrap();
    store.upsert_file(&dir("/r"));
    for d in 0..100 {
        store.upsert_file(&dir(&format!("/r/{d}")));
        for f in 0..100 {
            store.upsert_file(&sample(&format!("/r/{d}/f{f}.rs")));
        }
    }
    // Directories go, one file in each stays: the directories become ghosts
    // and survive compaction; most files are dropped outright.
    for d in 0..100 {
        assert!(store.remove_file(&format!("/r/{d}")));
        for f in 1..100 {
            assert!(store.remove_file(&format!("/r/{d}/f{f}.rs")));
        }
    }
    assert_eq!(store.total_files(), 101);
    let check = |s: &MemoryStore| {
        for d in 0..100 {
            assert!(s.get_by_path(&format!("/r/{d}")).unwrap().is_none());
            assert!(s.get_by_path(&format!("/r/{d}/f1.rs")).unwrap().is_none());
            let f0 = format!("/r/{d}/f0.rs");
            assert_same(s.get_by_path(&f0).unwrap(), &sample(&f0));
        }
        assert_eq!(s.paths_under("/r").unwrap().len(), 100);
    };
    check(&store);
    store.flush_to_disk(dir_path.path()).unwrap();
    let back = MemoryStore::new(dir_path.path()).unwrap();
    assert_eq!(back.total_files(), 101);
    check(&back);
    back.upsert_file(&dir("/r/7"));
    assert_eq!(back.children_of("/r/7").unwrap(), ["/r/7/f0.rs"]);
}

// The matchers these replaced, kept as the definition of correct behaviour.
fn reference_like(text: &[u8], pattern: &[u8]) -> bool {
    match pattern {
        [] => text.is_empty(),
        [b'%', rest @ ..] => (0..=text.len()).any(|i| reference_like(&text[i..], rest)),
        [b'_', rest @ ..] => !text.is_empty() && reference_like(&text[1..], rest),
        [c, rest @ ..] => {
            !text.is_empty() && text[0].eq_ignore_ascii_case(c) && reference_like(&text[1..], rest)
        }
    }
}

fn reference_glob(text: &[u8], pattern: &[u8]) -> bool {
    match pattern {
        [] => text.is_empty(),
        [b'*', rest @ ..] => (0..=text.len()).any(|i| reference_glob(&text[i..], rest)),
        [b'?', rest @ ..] => !text.is_empty() && reference_glob(&text[1..], rest),
        [c, rest @ ..] => !text.is_empty() && text[0] == *c && reference_glob(&text[1..], rest),
    }
}

/// Every string of up to `max` bytes over `alphabet`.
fn all_strings(alphabet: &[u8], max: usize) -> Vec<String> {
    let mut out = vec![String::new()];
    let mut layer = out.clone();
    for _ in 0..max {
        layer = layer
            .iter()
            .flat_map(|s| {
                alphabet.iter().map(move |&c| {
                    let mut next = s.clone();
                    next.push(c as char);
                    next
                })
            })
            .collect();
        out.extend(layer.iter().cloned());
    }
    out
}

#[test]
fn like_agrees_with_the_reference_matcher() {
    let texts = all_strings(b"aB%_", 4);
    for pattern in all_strings(b"aAb%_", 4) {
        for text in &texts {
            assert_eq!(
                like_match(text, &pattern),
                reference_like(text.as_bytes(), pattern.as_bytes()),
                "text {text:?} pattern {pattern:?}"
            );
        }
    }
}

#[test]
fn glob_agrees_with_the_reference_matcher() {
    let texts = all_strings(b"aB*?", 4);
    for pattern in all_strings(b"aB*?", 5) {
        for text in &texts {
            assert_eq!(
                glob_match(text, &pattern),
                reference_glob(text.as_bytes(), pattern.as_bytes()),
                "text {text:?} pattern {pattern:?}"
            );
        }
    }
}

#[test]
fn glob_nocase_agrees_with_lowercasing_both_sides() {
    let texts = all_strings(b"aB*?", 4);
    for pattern in all_strings(b"aB*?", 5) {
        for text in &texts {
            assert_eq!(
                glob_nocase_match(text, &pattern),
                reference_glob(
                    text.to_ascii_lowercase().as_bytes(),
                    pattern.to_ascii_lowercase().as_bytes(),
                ),
                "text {text:?} pattern {pattern:?}"
            );
        }
    }
}

#[test]
fn many_wildcards_do_not_blow_up() {
    let text = "a".repeat(4096);
    assert!(!glob_match(&text, "*a*a*a*a*a*a*a*a*a*b"));
    assert!(!like_match(&text, "%a%a%a%a%a%a%a%a%a%b"));
}

#[test]
fn parallel_scan_returns_the_first_matches_in_entry_order() {
    let store = MemoryStore::new(tempfile::tempdir().unwrap().path()).unwrap();
    let total = 200_000;
    let expected: Vec<String> = (0..total)
        .step_by(7)
        .map(|i| format!("/s/needle{i}.txt"))
        .collect();
    for i in 0..total {
        let word = if i % 7 == 0 { "needle" } else { "other" };
        store.upsert_file(&sample(&format!("/s/{word}{i}.txt")));
    }
    let conds = [Condition::NameLike("%needle%".into())];
    for limit in [0, 1, 100, 20_000, usize::MAX] {
        let paths: Vec<String> = store
            .search_conditions(&conds, limit)
            .unwrap()
            .into_iter()
            .map(|r| r.path)
            .collect();
        assert_eq!(
            paths,
            expected[..limit.min(expected.len())],
            "limit {limit}"
        );
    }
}

// ---------------------------------------------------------------------------
// Per-directory path matching, sort indexes, dupe keys
// ---------------------------------------------------------------------------

fn names(records: Vec<FileRecord>) -> Vec<String> {
    records.into_iter().map(|r| r.name).collect()
}

#[test]
fn path_search_per_directory_agrees_with_matching_the_whole_path() {
    let store = make_store();
    let mut paths = vec!["/Ab".to_owned(), "/Ab/cD".to_owned(), "/x".to_owned()];
    for dir in ["/Ab", "/Ab/cD", "/x"] {
        for file in ["e.txt", "Cd.rs", "ab"] {
            paths.push(format!("{dir}/{file}"));
        }
    }
    // Parents first, so these entries extend their directories.
    for p in &paths {
        store.upsert_file(&sample(p));
    }
    // No parent entry, so its tail is the whole path.
    store.upsert_file(&sample("/orphan/dir/Ab.txt"));
    paths.push("/orphan/dir/Ab.txt".to_owned());

    for pattern in [
        "%b/c%",
        "%d/e%",
        "%ab%",
        "%CD%",
        "%/%",
        "%.txt%",
        "%x/a%",
        "/a%",
        "/ab/cd/%",
        "/Ab/cD/e%",
        "/x%",
        "/%",
        "/ab/cd/e.txt",
        "%.rs",
        "/_b%",
        "%orphan%",
    ] {
        let mut want: Vec<String> = paths
            .iter()
            .filter(|p| like_match(p, pattern))
            .cloned()
            .collect();
        let mut got: Vec<String> = store
            .search_conditions(&[Condition::PathLike(pattern.into())], 1000)
            .unwrap()
            .into_iter()
            .map(|r| r.path)
            .collect();
        want.sort();
        got.sort();
        assert_eq!(got, want, "pattern {pattern:?}");
    }
}

#[test]
fn two_path_conditions_keep_separate_verdicts() {
    let store = make_store();
    store.upsert_file(&sample("/keep"));
    store.upsert_file(&sample("/keep/a.txt"));
    let conds = [
        Condition::PathLike("%keep%".into()),
        Condition::Not(vec![Condition::PathLike("%zzz%".into())]),
    ];
    let got = store.search_conditions(&conds, 10).unwrap();
    assert_eq!(got.len(), 2);
}

fn sized(path: &str, size: u64) -> FileRecord {
    FileRecord {
        size_bytes: size,
        mtime: 1000 - size as i64,
        ..sample(path)
    }
}

const BY_NAME: Sort = Sort {
    key: SortKey::Name,
    descending: false,
};
const BY_SIZE_DESC: Sort = Sort {
    key: SortKey::Size,
    descending: true,
};

#[test]
fn sorted_search_orders_and_filters() {
    let store = make_store();
    for (p, s) in [("/b.rs", 5), ("/A.rs", 9), ("/c.txt", 100), ("/D.rs", 1)] {
        store.upsert_file(&sized(p, s));
    }
    let rs = [Condition::NameLike("%.rs".into())];
    assert_eq!(
        names(store.search_sorted(&rs, BY_NAME, 10).unwrap()),
        ["A.rs", "b.rs", "D.rs"],
        "names sort ignoring case"
    );
    assert_eq!(
        names(store.search_sorted(&rs, BY_SIZE_DESC, 2).unwrap()),
        ["A.rs", "b.rs"]
    );
    let oldest_first = Sort {
        key: SortKey::DateModified,
        descending: false,
    };
    assert_eq!(
        names(store.search_sorted(&[], oldest_first, 1).unwrap()),
        ["c.txt"]
    );
}

#[test]
fn sort_index_follows_changes_after_it_is_built() {
    let store = make_store();
    for (p, s) in [("/a", 1), ("/b", 2), ("/c", 3)] {
        store.upsert_file(&sized(p, s));
    }
    // Enough matches that the query uses the order rather than sorting them.
    for i in 0..5000 {
        store.upsert_file(&sized(&format!("/z{i:04}"), 0));
    }
    let all = |sort| {
        let mut got = names(store.search_sorted(&[], sort, 4).unwrap());
        got.retain(|n| !n.starts_with('z'));
        got
    };
    assert_eq!(all(BY_SIZE_DESC), ["c", "b", "a"]);

    store.upsert_file(&sized("/a", 50)); // changed
    store.upsert_file(&sized("/d", 2)); // added, ties with /b
    store.remove_file("/c");
    assert_eq!(all(BY_SIZE_DESC), ["a", "d", "b"]);
    store.upsert_file(&sized("/c", 25)); // revived from a ghost
    assert_eq!(all(BY_SIZE_DESC), ["a", "c", "d", "b"]);
    assert_eq!(all(BY_NAME), ["a", "b", "c", "d"]);
}

#[test]
fn sort_index_survives_compaction_and_large_change_sets() {
    let store = make_store();
    let count = 20_000u64;
    for i in 0..count {
        store.upsert_file(&sized(&format!("/f{i:05}"), i));
    }
    let top = |n| names(store.search_sorted(&[], BY_SIZE_DESC, n).unwrap());
    assert_eq!(top(1), ["f19999"]);
    // Enough removals to compact, which renumbers every entry.
    for i in (0..count).rev().take(10_000) {
        store.remove_file(&format!("/f{i:05}"));
    }
    assert_eq!(top(2), ["f09999", "f09998"]);
}

#[test]
fn dupes_group_numerically_and_keep_entry_order() {
    let store = make_store();
    for (p, s) in [("/a", 10), ("/b", 9), ("/c", 10), ("/d", 9), ("/e", 3)] {
        store.upsert_file(&sized(p, s));
    }
    assert_eq!(
        names(store.find_dupes(DupeKind::Size, &[], 10).unwrap()),
        ["b", "d", "a", "c"]
    );
    assert_eq!(
        names(store.find_dupes(DupeKind::Size, &[], 3).unwrap()).len(),
        3
    );
}

#[test]
fn dupes_by_name_ignore_unique_names() {
    let store = make_store();
    for p in ["/x/same.rs", "/y/same.rs", "/y/other.rs"] {
        store.upsert_file(&sample(p));
    }
    assert_eq!(
        names(store.find_dupes(DupeKind::Name, &[], 10).unwrap()),
        ["same.rs", "same.rs"]
    );
}

#[test]
fn changes_since_save_counts_entries_changed() {
    let dir = TempDir::new().unwrap();
    let store = MemoryStore::new(dir.path()).unwrap();
    assert_eq!(store.changes_since_save(), 0);
    for p in ["/a/1.rs", "/a/2.rs", "/a/3.rs"] {
        store.upsert_file(&sample(p));
    }
    // The folder /a is made for them too.
    assert!(store.changes_since_save() >= 3);
    let before = store.changes_since_save();
    store.set_meta("journal_position", "{}");
    assert_eq!(
        store.changes_since_save(),
        before,
        "metadata isn't a change"
    );
    store.flush_to_disk(dir.path()).unwrap();
    assert_eq!(store.changes_since_save(), 0);
    store.remove_file("/a/1.rs");
    assert!(store.changes_since_save() >= 1);
}

#[test]
fn flush_if_changed_saves_only_after_an_entry_changes() {
    let dir = TempDir::new().unwrap();
    let store = MemoryStore::new(dir.path()).unwrap();
    assert!(!store.flush_if_changed(dir.path()).unwrap(), "nothing yet");

    store.upsert_file(&sample("/a/b.rs"));
    assert!(store.flush_if_changed(dir.path()).unwrap());
    assert!(!store.flush_if_changed(dir.path()).unwrap(), "unchanged");

    store.set_meta("journal_position", "{}");
    assert!(
        !store.flush_if_changed(dir.path()).unwrap(),
        "metadata alone does not justify a save"
    );

    store.remove_file("/a/b.rs");
    assert!(store.flush_if_changed(dir.path()).unwrap());
    let reloaded = MemoryStore::new(dir.path()).unwrap();
    assert!(reloaded.get_by_path("/a/b.rs").unwrap().is_none());
    assert_eq!(reloaded.get_meta("journal_position").as_deref(), Some("{}"));
}

#[test]
fn few_and_many_matches_sort_identically() {
    let store = make_store();
    for i in 0..6000u64 {
        store.upsert_file(&sized(&format!("/f{i:04}"), i % 7));
    }
    let top = |conds: &[Condition], sort| names(store.search_sorted(conds, sort, 6000).unwrap());
    // Everything matches, so this comes from the order.
    let via_order = top(&[], BY_SIZE_DESC);
    // Under the bound, so these are sorted directly; ties must agree.
    let few = [Condition::NameLike("f00%".into())];
    let direct = top(&few, BY_SIZE_DESC);
    assert_eq!(direct.len(), 100);
    let filtered: Vec<String> = via_order
        .into_iter()
        .filter(|n| n.starts_with("f00"))
        .collect();
    assert_eq!(direct, filtered);
    assert_eq!(
        names(store.search_sorted(&few, BY_NAME, 2).unwrap()),
        ["f0000", "f0001"]
    );
}

#[test]
fn a_folder_with_many_matches_sorts_as_a_scan_does() {
    let store = make_store();
    for i in 0..6000u64 {
        store.upsert_file(&sized(&format!("/big/f{i:04}"), i % 7));
    }
    for i in 0..50_000u64 {
        store.upsert_file(&sized(&format!("/pad/g{i:05}"), i % 5));
    }
    assert!(
        store
            .read_state()
            .subtree("/big", Reach::Children, 56_000 / 8)
            .is_some()
    );
    let within = [Condition::ParentIs("/big".into())];
    let everything = names(store.search_sorted(&[], BY_SIZE_DESC, 56_000).unwrap());
    let want: Vec<String> = everything
        .into_iter()
        .filter(|n| n.starts_with('f'))
        .take(5000)
        .collect();
    assert_eq!(
        names(store.search_sorted(&within, BY_SIZE_DESC, 5000).unwrap()),
        want
    );
}

#[test]
fn a_big_folder_lists_its_first_entries_wherever_it_lies() {
    let store = make_store();
    // One folder at the start of the index and one past its first block,
    // each more than a block and less than an eighth.
    for i in 0..5000 {
        store.upsert_file(&sample(&format!("/top/early_{}/f{i:05}", i % 7)));
    }
    for i in 0..50_000 {
        store.upsert_file(&sample(&format!("/pad/g{i:05}")));
    }
    for i in 0..5000 {
        store.upsert_file(&sample(&format!("/top/late_{}/h{i:05}", i % 7)));
    }
    for (prefix, limit) in [
        ("/top/early", 3),
        ("/top/early", 4500),
        ("/top/early", 9000),
        ("/top/late", 3),
        ("/top/late", 9000),
        ("/top/", 9000),
        ("/pad/g", 100),
    ] {
        let want: Vec<String> = store
            .read_state()
            .iter()
            .map(|e| e.path_string())
            .filter(|p| p.starts_with(prefix))
            .take(limit)
            .collect();
        let conds = [Condition::PathLike(format!("{prefix}%"))];
        let paths =
            |found: Vec<FileRecord>| -> Vec<String> { found.into_iter().map(|r| r.path).collect() };
        assert_eq!(
            paths(store.search_conditions(&conds, limit).unwrap()),
            want,
            "{prefix} {limit}"
        );
        let kept = store.search_where(&conds, None, limit, &|_| true).unwrap();
        assert_eq!(paths(kept), want, "{prefix} {limit}");
    }
}

#[test]
fn path_contains_reaches_below_a_root_that_ends_in_a_separator() {
    let store = make_store();
    for p in ["/", "/usr", "/usr/lib", "/usr/lib/x.so", "/opt/y.txt"] {
        store.upsert_file(&sample(p));
    }
    let found = |needle: &str| {
        let mut got: Vec<String> = store
            .search_conditions(&[Condition::PathLike(format!("%{needle}%"))], 100)
            .unwrap()
            .into_iter()
            .map(|r| r.path)
            .collect();
        got.sort();
        got
    };
    assert_eq!(found("usr"), ["/usr", "/usr/lib", "/usr/lib/x.so"]);
    assert_eq!(found("LIB"), ["/usr/lib", "/usr/lib/x.so"]);
    assert_eq!(found("opt"), ["/opt/y.txt"]);
    assert_eq!(found("x.so"), ["/usr/lib/x.so"]);
    assert!(found("zzq").is_empty());
}

#[test]
fn parent_and_depth_scans_agree_with_the_per_record_check() {
    let store = make_store();
    let mut records = Vec::new();
    // Added before its parent, so its tail is the whole path.
    records.push(sample(r"C:\w\late\early.txt"));
    for p in [
        r"C:\w",
        r"C:\w\src",
        r"C:\w\src\a.rs",
        r"C:\w\src\deep",
        r"C:\w\src\deep\b.rs",
        r"C:\w\late",
        r"C:\w\gone",
        r"C:\w\gone\kept.txt",
        r"C:\w2\x.txt",
        r"C:\w\a.zip",
        r"C:\w\a.zip!/top.txt",
        "/u/a",
        "/u/a/b.txt",
        // Told apart by case alone, as a case-sensitive disk can.
        "/u/A",
        "/u/A/c.txt",
        "/u/ab.txt",
        // In a folder that isn't in the index.
        "/lost/in/bed.txt",
        "/lost/in/c.txt",
    ] {
        records.push(sample(p));
    }
    // Enough elsewhere that each folder is read on its own, not in a scan.
    for i in 0..400 {
        records.push(sample(&format!("/pad/f{i}.txt")));
    }
    for r in &records {
        store.upsert_file(r);
    }
    // A removed folder whose child stays: a ghost on the child's chain.
    store.remove_file(r"C:\w\gone");
    let live: Vec<&FileRecord> = records.iter().filter(|r| r.path != r"C:\w\gone").collect();

    let cases = [
        vec![Condition::ParentPath(r"C:\w".into())],
        vec![
            Condition::ParentPath(r"C:\w".into()),
            Condition::DepthOp(CmpOp::Eq, 2),
        ],
        vec![Condition::ParentPath(r"C:\w\src".into())],
        vec![Condition::ParentPath("C:".into())],
        vec![Condition::ParentPath("/u".into())],
        vec![Condition::DepthOp(CmpOp::Eq, 3)],
        vec![Condition::DepthOp(CmpOp::Gte, 2)],
        vec![Condition::DepthOp(CmpOp::Lt, 2)],
        vec![Condition::ParentIs(r"C:\w".into())],
        vec![Condition::ParentIs(r"c:\W\SRC".into())],
        vec![Condition::ParentIs("C:".into())],
        vec![Condition::ParentIs(r"C:\w\gone".into())],
        vec![Condition::ParentIs(r"C:\w\late".into())],
        vec![Condition::ParentIs(r"C:\w\A.ZIP!".into())],
        vec![Condition::ParentIs("/U/a".into())],
        vec![Condition::ParentIs("".into())],
        vec![Condition::ParentIs("/u/a".into())],
        vec![Condition::PathLike("/u/a%".into())],
        vec![Condition::PathLike("/U/A/%".into())],
        vec![Condition::PathLike(r"c:\\W\\%".into())],
        vec![Condition::PathLike(r"C:\\w\\a.zip!%".into())],
        vec![Condition::PathLike(r"C:\\w\\a.zip!/T%".into())],
        vec![Condition::PathLike(r"c:\\w\\S%".into())],
        vec![Condition::PathLike(r"C:\\w\\la%".into())],
        vec![Condition::PathLike(r"C:\\w\\late\\EAR%".into())],
        vec![Condition::PathLike(r"C:\\w\\go%".into())],
        vec![Condition::PathLike("/pad/f39%".into())],
        vec![Condition::PathLike("/pad/zzq%".into())],
        vec![Condition::PathLike("/lost/in/B%".into())],
        vec![Condition::PathLike("/lost/i%".into())],
        // Contains, answered folder by folder; the ghost's name still counts.
        vec![Condition::PathLike("%SRC%".into())],
        vec![Condition::PathLike("%gone%".into())],
        vec![Condition::PathLike("%late%".into())],
        vec![Condition::PathLike("%zip%".into())],
        vec![Condition::PathLike("%top%".into())],
        vec![Condition::PathLike("%c:%".into())],
        vec![Condition::PathLike("%a%".into())],
        vec![Condition::PathLike("%zzq%".into())],
        vec![
            Condition::PathLike("%src%".into()),
            Condition::PathLike("%deep%".into()),
        ],
        // With a separator or `!`, the whole path is read.
        vec![Condition::PathLike("%u/a%".into())],
        vec![Condition::PathLike("%zip!%".into())],
    ];
    {
        let state = store.read_state();
        let reads = |dir: &str, reach| state.subtree(dir, reach, 100).map(|v| v.len());
        assert_eq!(reads("/u/a", Reach::Children), Some(2));
        assert_eq!(reads("/u", Reach::Descendants), Some(5));
        assert_eq!(reads(r"c:\w\SRC", Reach::Descendants), Some(3));
        assert_eq!(reads(r"C:\w\late", Reach::Children), Some(1));
        assert_eq!(reads("/pad", Reach::Children), None);
        assert_eq!(reads("/u", Reach::Named("A")), Some(5));
        assert_eq!(reads("/u", Reach::Named("ab")), Some(1));
        assert_eq!(reads("/lost", Reach::Named("in")), Some(2));
        assert_eq!(reads("/lost/in", Reach::Named("b")), Some(1));
        // Names passed over count as read.
        assert_eq!(reads("/pad", Reach::Named("zzq")), None);
    }
    for conds in cases {
        let mut got: Vec<String> = store
            .search_conditions(&conds, 1000)
            .unwrap()
            .into_iter()
            .map(|r| r.path)
            .collect();
        // The store's rule, unlike FileRecord's: '\\' separates too.
        let sep = |b: u8| b == b'/' || b == b'\\';
        let holds = |path: &str, c: &Condition| match c {
            Condition::ParentPath(dir) => {
                path.len() > dir.len()
                    && path.starts_with(dir.as_str())
                    && sep(path.as_bytes()[dir.len()])
            }
            Condition::ParentIs(dir) => {
                let cut = path.rfind(['/', '\\']).unwrap();
                path[..cut].eq_ignore_ascii_case(dir)
            }
            Condition::PathLike(p) if p.starts_with('%') => {
                let p = p.trim_matches('%').to_ascii_lowercase();
                path.to_ascii_lowercase().contains(&p)
            }
            Condition::PathLike(p) => {
                let p = p.trim_end_matches('%').replace(r"\\", r"\");
                path.len() >= p.len() && path[..p.len()].eq_ignore_ascii_case(&p)
            }
            Condition::DepthOp(op, d) => {
                let n = path.bytes().filter(|&b| sep(b)).count();
                match op {
                    CmpOp::Eq => n == *d,
                    CmpOp::Gte => n >= *d,
                    CmpOp::Lt => n < *d,
                    _ => unreachable!(),
                }
            }
            _ => unreachable!(),
        };
        let mut want: Vec<String> = live
            .iter()
            .filter(|r| conds.iter().all(|c| holds(&r.path, c)))
            .map(|r| r.path.clone())
            .collect();
        got.sort();
        want.sort();
        assert_eq!(got, want, "{conds:?}");
        let sorted = store.search_sorted(&conds, BY_NAME, 1000).unwrap();
        assert_eq!(sorted.len(), want.len(), "{conds:?}");
    }
}

#[test]
fn a_snapshot_of_another_version_is_refused() {
    let dir = TempDir::new().unwrap();
    let store = make_store();
    store.upsert_file(&sample("/a/b.rs"));
    // Version 4: the same body, not compressed, and no raw_len.
    let mut body = Vec::new();
    super::snapshot::write(&mut body, &store.read_state().copy_for_save().to_snapshot()).unwrap();
    let mut file = b"FSID".to_vec();
    file.extend_from_slice(&4u16.to_le_bytes());
    file.extend_from_slice(&42u64.to_le_bytes());
    file.extend_from_slice(&(body.len() as u64).to_le_bytes());
    file.extend_from_slice(&body);
    let path = dir.path().join("index.fsid");
    std::fs::write(&path, file).unwrap();
    let err = MemoryStore::check_snapshot(&path).unwrap_err().to_string();
    assert!(err.contains("unsupported index version 4"), "{err}");
    assert_eq!(MemoryStore::new(dir.path()).unwrap().total_files(), 0);
}

#[test]
fn a_version_5_snapshot_still_loads() {
    let dir = TempDir::new().unwrap();
    let store = make_store();
    for p in ["/a/b.rs", "/a/c/d.txt", "/e"] {
        store.upsert_file(&sample(p));
    }
    let mut body = Vec::new();
    super::snapshot::write(&mut body, &store.read_state().copy_for_save().to_snapshot()).unwrap();
    let data = zstd::encode_all(&body[..], 1).unwrap();
    let mut file = b"FSID".to_vec();
    file.extend_from_slice(&5u16.to_le_bytes());
    file.extend_from_slice(&42u64.to_le_bytes());
    file.extend_from_slice(&(body.len() as u64).to_le_bytes());
    file.extend_from_slice(&(data.len() as u64).to_le_bytes());
    file.extend_from_slice(&data);
    std::fs::write(dir.path().join("index.fsid"), file).unwrap();
    let loaded = MemoryStore::new(dir.path()).unwrap();
    assert_eq!(loaded.get_usn_checkpoint(), 42);
    for p in ["/a/b.rs", "/a/c/d.txt", "/e"] {
        assert!(loaded.get_by_path(p).unwrap().is_some(), "{p}");
    }
    // Saved again as version 6.
    loaded.flush_to_disk(dir.path()).unwrap();
    let bytes = std::fs::read(dir.path().join("index.fsid")).unwrap();
    assert_eq!(u16::from_le_bytes([bytes[4], bytes[5]]), 6);
    let again = MemoryStore::new(dir.path()).unwrap();
    assert_eq!(again.get_usn_checkpoint(), 42);
    assert!(again.get_by_path("/a/c/d.txt").unwrap().is_some());
}

#[test]
fn a_snapshot_of_many_decompressed_chunks_loads_whole() {
    let dir = TempDir::new().unwrap();
    let store = MemoryStore::new(dir.path()).unwrap();
    // Several MB once decompressed, so the body crosses chunk boundaries.
    let paths: Vec<String> = (0..60_000)
        .map(|i| format!("/r/dir_{}/a_fairly_long_file_name_{i}.txt", i / 100))
        .collect();
    for p in &paths {
        store.upsert_file(&sample(p));
    }
    store.flush_to_disk(dir.path()).unwrap();
    let loaded = MemoryStore::new(dir.path()).unwrap();
    for p in &paths {
        assert!(loaded.get_by_path(p).unwrap().is_some(), "{p}");
    }
    assert_eq!(loaded.read_state().len(), store.read_state().len());
}

#[test]
fn a_truncated_compressed_snapshot_is_refused() {
    let dir = TempDir::new().unwrap();
    let store = MemoryStore::new(dir.path()).unwrap();
    for i in 0..200 {
        store.upsert_file(&sample(&format!("/a/f{i}.rs")));
    }
    store.flush_to_disk(dir.path()).unwrap();
    let path = dir.path().join("index.fsid");
    let mut bytes = std::fs::read(&path).unwrap();
    bytes.truncate(bytes.len() - 10);
    std::fs::write(&path, bytes).unwrap();
    // A refused snapshot starts empty and the daemon re-crawls.
    let reloaded = MemoryStore::new(dir.path()).unwrap();
    assert!(reloaded.get_by_path("/a/f0.rs").unwrap().is_none());
}

#[test]
fn a_reserved_store_takes_a_crawl_without_growing() {
    let store = make_store();
    let paths: Vec<String> = (0..10_000)
        .map(|i| format!("/r/d{}/file{i}.rs", i / 50))
        .collect();
    let tail_bytes: usize = paths.iter().map(|p| p.len() - p.rfind('/').unwrap()).sum();
    store.reserve(paths.len() + 201, tail_bytes + 200 * 8 + 2);
    let sizes = |s: &MemoryStore| s.read_state().capacities();
    let before = sizes(&store);
    assert!(before.0 >= paths.len() + 201);
    store.upsert_file(&sample("/r"));
    for d in 0..200 {
        store.upsert_file(&sample(&format!("/r/d{d}")));
    }
    for p in &paths {
        store.upsert_file(&sample(p));
    }
    assert_eq!(sizes(&store), before);
}

#[test]
fn reserving_disk_after_disk_does_not_compound_the_index() {
    // Each disk filled before the next reserves: the index ends near the
    // size one reservation for all of them would give, not doubled per disk.
    let store = make_store();
    let mut total = 0;
    for (d, n) in [("a", 20_000), ("b", 1_000), ("c", 25_000), ("d", 5_000)] {
        let paths: Vec<String> = (0..n).map(|i| format!("/{d}/file{i}.rs")).collect();
        let tails: usize = paths.iter().map(|p| p.len()).sum();
        store.reserve(paths.len() + 1, tails + 8);
        store.upsert_file(&sample(&format!("/{d}")));
        for p in &paths {
            store.upsert_file(&sample(p));
        }
        total += n + 1;
    }
    let (_, _, index) = store.read_state().capacities();
    assert!(index < total * 2, "index room {index} for {total} entries");
}

#[test]
fn two_crawls_reserving_at_once_both_fit() {
    // As when two disks are crawled at the same time: the second reserves
    // while the first has filled only part of its room.
    let store = make_store();
    let disk =
        |root: &str| -> Vec<String> { (0..5_000).map(|i| format!("/{root}/file{i}.rs")).collect() };
    let (a, b) = (disk("a"), disk("b"));
    let tails = |v: &[String]| {
        v.iter()
            .map(|p| p.len() - p.rfind('/').unwrap())
            .sum::<usize>()
    };
    let sizes = |s: &MemoryStore| s.read_state().capacities();
    store.reserve(a.len() + 1, tails(&a) + 3);
    store.upsert_file(&sample("/a"));
    for p in &a[..1_000] {
        store.upsert_file(&sample(p));
    }
    store.reserve(b.len() + 1, tails(&b) + 3);
    let before = sizes(&store);
    store.upsert_file(&sample("/b"));
    for (x, y) in a[1_000..].iter().zip(&b) {
        store.upsert_file(&sample(x));
        store.upsert_file(&sample(y));
    }
    for p in &b[4_000..] {
        store.upsert_file(&sample(p));
    }
    assert_eq!(sizes(&store), before);
}

// ---------------------------------------------------------------------------
// Name filters
// ---------------------------------------------------------------------------

const FIRST: &[u8] = b"abcdABCD_.%x1";
const LATER: &[u8] = b"qrsQRS_%z9";

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
    /// Letters from `FIRST`, where the names a test starts with come from,
    /// or from `LATER`, for names given afterwards: a block's filter then
    /// lacks the later names' windows unless it was rebuilt.
    fn word(&mut self, letters: &[u8], max: usize) -> String {
        let len = 1 + self.below(max);
        (0..len)
            .map(|_| letters[self.below(letters.len())] as char)
            .collect()
    }
}

/// Every kind of name condition, from `text`, as the scan sees them.
fn name_conditions(rng: &mut Rng, text: &str) -> Vec<Vec<Condition>> {
    let mid = text.len() / 2;
    let (a, b) = text.split_at(mid);
    let other = rng.word(LATER, 5);
    vec![
        vec![Condition::NameLike(format!("%{text}%"))],
        vec![Condition::NameLike(format!("{text}%"))],
        vec![Condition::NameLike(format!("%{a}_{b}%"))],
        vec![Condition::NameLike(format!("%{}%", text.to_uppercase()))],
        vec![Condition::NameGlob(format!("*{text}*"))],
        vec![Condition::NameGlob(format!("{a}*{b}?"))],
        vec![Condition::NameGlobNoCase(format!(
            "*{}*",
            text.to_uppercase()
        ))],
        vec![Condition::NameGlobNoCase(format!("*{a}?{b}"))],
        vec![Condition::Or(vec![
            vec![Condition::NameLike(format!("%{text}%"))],
            vec![Condition::NameLike(format!("%{other}%"))],
        ])],
        vec![Condition::Or(vec![
            vec![Condition::NameLike(format!("%{text}%"))],
            vec![Condition::SizeOp(CmpOp::Gt, 5)],
        ])],
        vec![Condition::Not(vec![Condition::NameLike(format!(
            "%{text}%"
        ))])],
    ]
}

fn check_against_records(store: &MemoryStore, live: &[FileRecord], rng: &mut Rng) {
    for round in 0..12 {
        // Half the terms come from indexed names, so most conditions match some.
        let text = if round % 2 == 0 {
            let name = &live[rng.below(live.len())].name;
            let start = rng.below(name.len());
            let len = 1 + rng.below(name.len() - start);
            name[start..start + len].to_owned()
        } else {
            rng.word(if round % 4 == 1 { FIRST } else { LATER }, 6)
        };
        for conds in name_conditions(rng, &text) {
            let mut want: Vec<&str> = live
                .iter()
                .filter(|r| conds.iter().all(|c| c.matches(*r)))
                .map(|r| r.path.as_str())
                .collect();
            want.sort_unstable();
            let mut got = paths(store.search_conditions(&conds, usize::MAX).unwrap());
            got.sort_unstable();
            assert_eq!(got, want, "{conds:?}");
        }
    }
}

#[test]
fn name_filters_never_drop_a_match_across_changes() {
    let dir = tempfile::tempdir().unwrap();
    let store = MemoryStore::new(dir.path()).unwrap();
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    let mut live: Vec<FileRecord> = (0..10_000)
        .map(|i| {
            let mut r = sample(&format!("/d/{i}{}", rng.word(FIRST, 10)));
            r.size_bytes = i % 10;
            r
        })
        .collect();
    for r in &live {
        store.upsert_file(r);
    }
    check_against_records(&store, &live, &mut rng);

    // Into the built last block and past it.
    for i in 0..3000 {
        let r = sample(&format!("/e/{i}{}", rng.word(LATER, 10)));
        store.upsert_file(&r);
        live.push(r);
    }
    check_against_records(&store, &live, &mut rng);

    // New names for existing paths, and removals.
    for r in live.iter_mut().step_by(97) {
        r.name = rng.word(LATER, 8);
        store.upsert_file(r);
    }
    let mut removed: Vec<FileRecord> = live.drain(100..200).collect();
    for r in &removed {
        assert!(store.remove_file(&r.path));
    }
    check_against_records(&store, &live, &mut rng);

    // Revived after its block's filter was rebuilt without it, under the
    // name its path gives, so only its being dead says the filter is stale.
    let ghost = sample("/d/jkJwvjk");
    store.upsert_file(&ghost);
    live.push(ghost.clone());
    check_against_records(&store, &live, &mut rng);
    store.remove_file(&ghost.path);
    live.pop();
    let block_mate = live
        .iter_mut()
        .rev()
        .find(|r| r.path.starts_with("/e/"))
        .unwrap();
    block_mate.name = rng.word(FIRST, 8);
    store.upsert_file(block_mate);
    check_against_records(&store, &live, &mut rng);
    store.upsert_file(&ghost);
    live.push(ghost.clone());
    let found = store
        .search_conditions(&[Condition::NameLike("%jkJwvjk%".into())], 10)
        .unwrap();
    assert_eq!(paths(found), std::slice::from_ref(&ghost.path));
    removed[1].name = rng.word(LATER, 8);
    for r in &removed[..2] {
        store.upsert_file(r);
        live.push(r.clone());
    }
    check_against_records(&store, &live, &mut rng);

    // Compaction renumbers every entry.
    let gone: Vec<FileRecord> = live.drain(..6000).collect();
    for r in &gone {
        store.remove_file(&r.path);
    }
    check_against_records(&store, &live, &mut rng);

    store.flush_to_disk(dir.path()).unwrap();
    let reloaded = MemoryStore::new(dir.path()).unwrap();
    check_against_records(&reloaded, &live, &mut rng);
}

#[test]
fn a_name_search_reads_only_blocks_that_may_hold_the_term() {
    let store = make_store();
    for i in 0..40_000 {
        let word = if i == 33_000 { "zebra" } else { "other" };
        store.upsert_file(&sample(&format!("/s/{word}{i}.txt")));
    }
    let state = store.read_state();
    let conds = [Condition::NameLike("%ZEBRA%".into())];
    let need = name_filter::Need::of(&matching::compile(&conds, &state)).unwrap();
    let blocks = state.slots().div_ceil(name_filter::FILTER_BLOCK);
    let read: Vec<usize> = (0..blocks)
        .filter(|&b| state.block_may_match(b, &need))
        .collect();
    assert!(read.contains(&(33_000 / name_filter::FILTER_BLOCK)));
    assert!(read.len() <= 2, "read {read:?} of {blocks}");
}

/// How long the crawl's writer takes to add 2M entries sent as the file table walk sends them:
/// a folder, then its files. `cargo test --release --lib crawl_upsert_speed -- --ignored --nocapture`
#[test]
#[ignore]
fn crawl_upsert_speed() {
    let store = make_store();
    let mut rows = vec![];
    for a in 0..200 {
        let top = format!("/vol/projects/top{a}");
        let mut d = sample(&top);
        d.is_dir = true;
        rows.push((d, String::new()));
        for b in 0..100 {
            let dir = format!("{top}/folder-{b}");
            let mut d = sample(&dir);
            d.is_dir = true;
            rows.push((d, String::new()));
            for c in 0..100 {
                rows.push((sample(&format!("{dir}/a file named {c}.rs")), String::new()));
            }
        }
    }
    let mut root = sample("/vol/projects");
    root.is_dir = true;
    let mut vol = sample("/vol");
    vol.is_dir = true;
    rows.insert(0, (root, String::new()));
    rows.insert(0, (vol, String::new()));
    store.reserve(rows.len(), rows.iter().map(|r| r.0.name.len() + 1).sum());
    let t = std::time::Instant::now();
    for batch in rows.chunks(10_000) {
        store.batch_upsert_crawl(batch, 1);
    }
    let took = t.elapsed();
    println!(
        "{} entries in {:.2} s, {:.0} ns each",
        rows.len(),
        took.as_secs_f64(),
        took.as_nanos() as f64 / rows.len() as f64
    );
}

#[test]
fn removed_entries_go_once_they_are_worth_dropping() {
    let store = make_store();
    for i in 0..100_000 {
        store.upsert_file(&sample(&format!("/w/f{i}.rs")));
    }
    for i in 0..1_000 {
        store.remove_file(&format!("/w/f{i}.rs"));
    }
    assert_eq!(store.compact_if_worth(), 0, "too few to bother with");
    assert_eq!(store.memory_report().2, 1_000, "kept until then");
    for i in 1_000..5_000 {
        store.remove_file(&format!("/w/f{i}.rs"));
    }
    assert_eq!(store.compact_if_worth(), 5_000);
    assert_eq!(store.memory_report().2, 0);
    assert!(store.get_by_path("/w/f99999.rs").unwrap().is_some());
}

/// The folders' links answer as reading every entry did, whatever order the
/// entries came in, after removals, a compaction and a save and reload.
#[test]
fn links_find_what_a_pass_over_every_entry_finds() {
    let check = |store: &MemoryStore, when: &str| {
        let st = store.read_state();
        for dir in [
            "/", "/r", "/r/a", "/r/a/b", "/r/z.zip", "/r/late", "/nowhere",
        ] {
            let mut by_links: Vec<String> = st
                .children(dir)
                .into_iter()
                .map(|i| st.view(i).path_string())
                .collect();
            let mut by_pass: Vec<String> = st
                .iter()
                .filter(|e| e.under(dir) == Some(true))
                .map(|e| e.path_string())
                .collect();
            by_links.sort();
            by_pass.sort();
            assert_eq!(by_links, by_pass, "children of {dir} {when}");
            let mut by_links: Vec<String> = st
                .descendants(dir)
                .into_iter()
                .map(|i| st.view(i).path_string())
                .collect();
            let mut by_pass: Vec<String> = st
                .iter()
                .filter(|e| e.under(dir).is_some())
                .map(|e| e.path_string())
                .collect();
            by_links.sort();
            by_pass.sort();
            assert_eq!(by_links, by_pass, "under {dir} {when}");
        }
    };
    let store = make_store();
    let member = |p: &str| {
        let mut r = sample(p);
        r.archive_path = Some("/r/z.zip".into());
        r
    };
    // Some entries arrive before their folder, as watcher events can.
    store.upsert_file(&sample("/r/late/early.rs"));
    store.upsert_file(&dir("/r"));
    store.upsert_file(&dir("/r/a"));
    for i in 0..50 {
        store.upsert_file(&sample(&format!("/r/a/f{i}.rs")));
    }
    store.upsert_file(&dir("/r/late"));
    store.upsert_file(&sample("/r/late/after.rs"));
    store.upsert_file(&dir("/r/a/b"));
    store.upsert_file(&sample("/r/a/b/deep.rs"));
    store.upsert_file(&sample("/r/z.zip"));
    store.upsert_file(&member("/r/z.zip!/in.rs"));
    store.upsert_file(&sample("/rx/other.rs"));
    check(&store, "as added");

    for i in 0..40 {
        store.remove_file(&format!("/r/a/f{i}.rs"));
    }
    store.remove_file("/r/a/b");
    check(&store, "after removals");

    store.compact_now();
    check(&store, "after compaction");

    let tmp = TempDir::new().unwrap();
    store.flush_to_disk(tmp.path()).unwrap();
    let loaded = MemoryStore::new(tmp.path()).unwrap();
    check(&loaded, "after a reload");
}

#[test]
fn topmost_where_stops_at_what_it_takes() {
    let store = make_store();
    store.upsert_file(&sample("/r/skip/early.log"));
    for r in [
        dir("/r"),
        dir("/r/skip"),
        sample("/r/skip/in.rs"),
        dir("/r/skip/deeper"),
        sample("/r/skip/deeper/x.rs"),
        dir("/r/keep"),
        sample("/r/keep/a.log"),
        sample("/r/keep/b.rs"),
        sample("/other/c.log"),
    ] {
        store.upsert_file(&r);
    }
    // The early file has no parent; under a folder taken, it is not offered.
    let top = store.topmost_where(&|p, _, _| p.ends_with("/skip") || p.ends_with(".log"));
    assert_eq!(top, ["/other/c.log", "/r/keep/a.log", "/r/skip"]);
}

/// Every page of `rows_from` from where the last ended, as IPC's `Rows` reads them.
fn all_pages(store: &MemoryStore, conds: &[Condition], page: usize) -> (Vec<String>, usize) {
    let (mut got, mut pages, mut from) = (Vec::new(), 0, Some(0));
    while let Some(at) = from {
        let (rows, next) = store.rows_from(conds, at, page, &|_| true).unwrap();
        assert!(rows.len() <= page);
        got.extend(rows.into_iter().map(|r| r.path));
        from = next;
        pages += 1;
    }
    (got, pages)
}

#[test]
fn rows_from_pages_through_entries_in_order() {
    let store = make_store();
    store.upsert_file(&dir("/a"));
    store.upsert_file(&dir("/b"));
    let mut want = Vec::new();
    for i in 0..2_500 {
        let p = format!("/{}/f{i}.rs", if i % 2 == 0 { "a" } else { "b" });
        store.upsert_file(&sample(&p));
        want.push(p);
    }
    store.remove_file("/a/f10.rs");
    want.retain(|p| p != "/a/f10.rs");

    let (got, pages) = all_pages(&store, &[], 100);
    assert_eq!(got.len(), want.len() + 2);
    assert_eq!(got[2..], want[..]);
    assert_eq!(pages, 26);

    // A folder reads its own entries alone.
    let parent = [Condition::ParentIs("/b".into())];
    let (got, _) = all_pages(&store, &parent, 333);
    let odd: Vec<_> = want
        .iter()
        .filter(|p| p.starts_with("/b/"))
        .cloned()
        .collect();
    assert_eq!(got, odd);

    // Name filters skip blocks; a page still ends at the next match.
    let rare = [Condition::NameLike("f2499.rs".into())];
    assert_eq!(all_pages(&store, &rare, 1).0, ["/b/f2499.rs"]);
    let (rows, next) = store.rows_from(&[], 0, 0, &|_| true).unwrap();
    assert!(rows.is_empty() && next.is_none());
    let (rows, _) = store
        .rows_from(&[], 0, 50, &|r| r.path.ends_with("7.rs"))
        .unwrap();
    assert!(rows.iter().all(|r| r.path.ends_with("7.rs")) && rows.len() == 50);
}

/// `FSD_TEST_FSID=/path/index.fsid`: a real index (only read) saved again as
/// version 6, and loaded back the same. `FSD_TEST_FSID_OUT=/path` keeps the
/// version 6 file there, for Ferry's reader to be tried on.
#[test]
#[ignore]
fn a_real_index_saves_as_version_6() {
    let Some(from) = std::env::var_os("FSD_TEST_FSID") else {
        return;
    };
    let dir = TempDir::new().unwrap();
    std::fs::copy(&from, dir.path().join("index.fsid")).unwrap();
    let t = Instant::now();
    let store = MemoryStore::new(dir.path()).unwrap();
    let read = t.elapsed();
    let n = store.read_state().len();
    assert!(n > 0);
    let t = Instant::now();
    store.flush_to_disk(dir.path()).unwrap();
    let wrote = t.elapsed();
    let len = std::fs::metadata(dir.path().join("index.fsid"))
        .unwrap()
        .len();
    if let Some(out) = std::env::var_os("FSD_TEST_FSID_OUT") {
        std::fs::copy(dir.path().join("index.fsid"), out).unwrap();
    }
    let t = Instant::now();
    let again = MemoryStore::new(dir.path()).unwrap();
    let reread = t.elapsed();
    assert_eq!(again.read_state().len(), n);
    // Saving numbers entries folder by folder: the same entries, in another order.
    let all = |s: &MemoryStore| {
        let s = s.read_state();
        let mut v: Vec<String> = (0..s.slots() as u32)
            .filter(|&i| s.is_live(i))
            .map(|i| format!("{:?}", s.view(i).to_record()))
            .collect();
        v.sort_unstable();
        v
    };
    assert!(all(&store) == all(&again));
    eprintln!(
        "{n} entries: {} bytes before, read in {read:?}; version 6 {len} bytes, written in {wrote:?}, read in {reread:?}",
        std::fs::metadata(&from).unwrap().len()
    );
}

#[test]
fn entries_added_before_their_folder_extend_it_after_a_crawl() {
    let store = make_store();
    // Children first, deepest first, as walkers on several threads may send.
    let paths = [
        "/r/a/b/deep.rs",
        "/r/a/one.rs",
        "/r/a/gone.rs",
        "/r/a/b",
        "/r/z.zip!/top.rs",
        "/r/z.zip",
        "/r/a",
        "/elsewhere/kept.rs",
        "/r",
    ];
    for p in paths {
        store.upsert_file(&sample(p));
    }
    // A name that isn't the path's end stays as it was given.
    let odd = FileRecord {
        name: "odd name".into(),
        ..sample("/r/a/b/odd.rs2")
    };
    let early = make_store();
    early.upsert_file(&odd);
    early.upsert_file(&sample("/r/a/b"));
    early.trim();
    assert_eq!(
        early.get_by_path("/r/a/b/odd.rs2").unwrap().unwrap().name,
        "odd name"
    );

    store.remove_file("/r/a/gone.rs");
    let before = store.read_state().memory_parts()[1].used;
    let all = |s: &MemoryStore| {
        let mut v: Vec<(String, String)> = s
            .read_state()
            .iter()
            .map(|e| e.to_record())
            .map(|r| (r.path, r.name))
            .collect();
        v.sort();
        v
    };
    let want = all(&store);
    store.trim();
    assert_eq!(all(&store), want);
    {
        let st = store.read_state();
        assert!(st.memory_parts()[1].used < before);
        // Only `/r`, which nothing holds, and the one whose folder isn't
        // indexed have no parent; every other comes after its parent.
        let whole: Vec<String> = st
            .iter()
            .filter(|e| e.parent_entry().is_none())
            .map(|e| e.to_record().path)
            .collect();
        assert_eq!(whole.len(), 2, "{whole:?}");
        assert!(
            st.iter()
                .all(|e| e.parent_entry().is_none() || e.parent_index() < e.index())
        );
        let mut kids: Vec<String> = st
            .children("/r/a")
            .into_iter()
            .map(|i| st.view(i).to_record().path)
            .collect();
        kids.sort();
        assert_eq!(kids, ["/r/a/b", "/r/a/one.rs"]);
        assert_eq!(st.descendants("/r").len(), 6);
    }
    for (path, _) in &want {
        assert!(store.get_by_path(path).unwrap().is_some(), "{path}");
    }
    // Later changes, a save and a load find the same entries.
    store.upsert_file(&sample("/r/a/b/new.rs"));
    store.remove_file("/r/a/one.rs");
    let dir = TempDir::new().unwrap();
    store.flush_to_disk(dir.path()).unwrap();
    assert_eq!(all(&MemoryStore::new(dir.path()).unwrap()), all(&store));
}

#[test]
fn creation_dates_kept_apart_survive_changes_and_reload() {
    let dir = TempDir::new().unwrap();
    let rec = |i: usize, ctime: i64| {
        let mut r = sample(&format!("/a/f{i:05}.rs"));
        r.mtime = 2_000_000;
        r.ctime = ctime;
        r
    };
    // The same as modified, earlier, unknown, and before 1970.
    let date = |i: usize| [2_000_000, 1_500_000 + i as i64, 0, -5][i % 4];
    let store = MemoryStore::new(dir.path()).unwrap();
    let mut want: Vec<FileRecord> = (0..9_000).map(|i| rec(i, date(i))).collect();
    for r in &want {
        store.upsert_file(r);
    }
    // Each changes to the next kind, and a third go, which renumbers the rest.
    want = (0..9_000).map(|i| rec(i, date(i + 1))).collect();
    for r in &want {
        store.upsert_file(r);
    }
    for r in want.iter().step_by(3) {
        store.remove_file(&r.path);
    }
    store.write_state().compact();
    let check = |store: &MemoryStore| {
        for (i, r) in want.iter().enumerate() {
            let got = store.get_by_path(&r.path).unwrap();
            match i % 3 {
                0 => assert!(got.is_none()),
                _ => assert_same(got, r),
            }
        }
    };
    check(&store);
    store.flush_to_disk(dir.path()).unwrap();
    check(&MemoryStore::new(dir.path()).unwrap());
}

#[test]
fn a_crawl_past_the_generations_an_entry_holds_sweeps_the_same() {
    let store = MemoryStore::empty();
    let crawl = |paths: &[&str], generation| {
        let batch: Vec<_> = paths.iter().map(|p| (sample(p), "/w".into())).collect();
        store.batch_upsert_crawl(&batch, generation);
    };
    for round in 0..200_000u32 {
        let generation = store.begin_crawl_generation();
        // Around where the count starts over, and now and then.
        if generation % 9_973 != 0 && !(65_530..65_545).contains(&(generation % 65_536)) {
            continue;
        }
        crawl(&["/w/kept.rs", "/w/gone.rs"], generation);
        // Begun before the next one, and still running after it.
        let running = store.begin_crawl_generation();
        store.batch_upsert_crawl(&[(sample("/v/a.rs"), "/v".into())], running);
        let next = store.begin_crawl_generation();
        crawl(&["/w/kept.rs"], next);
        assert_eq!(store.remove_stale_for_root("/v", running), 0, "{round}");
        assert_eq!(store.remove_stale_for_root("/w", next), 1, "{round}");
        assert!(store.get_by_path("/w/kept.rs").unwrap().is_some());
    }
}

#[test]
fn generations_after_many_crawls_and_a_reload_still_sweep() {
    let dir = TempDir::new().unwrap();
    {
        let store = MemoryStore::new(dir.path()).unwrap();
        let mut generation = 0;
        for _ in 0..100_000 {
            generation = store.begin_crawl_generation();
        }
        let batch = [
            (sample("/w/a.rs"), "/w".into()),
            (sample("/w/b.rs"), "/w".into()),
        ];
        store.batch_upsert_crawl(&batch, generation);
        store.flush_to_disk(dir.path()).unwrap();
    }
    let store = MemoryStore::new(dir.path()).unwrap();
    let generation = store.begin_crawl_generation();
    assert_eq!(generation, 100_001);
    store.batch_upsert_crawl(&[(sample("/w/a.rs"), "/w".into())], generation);
    assert_eq!(store.remove_stale_for_root("/w", generation), 1);
    assert!(store.get_by_path("/w/a.rs").unwrap().is_some());
}

#[test]
fn a_name_longer_than_an_entry_can_say_is_kept_whole() {
    // At the longest an entry holds, one past it, and well past.
    for len in [65_533usize, 65_534, 65_535, 70_000] {
        let dir = TempDir::new().unwrap();
        let store = MemoryStore::new(dir.path()).unwrap();
        let archive = sample("/a/z.zip");
        let mut long = sample(&format!("/a/z.zip!/{}", "n".repeat(len)));
        long.archive_path = Some("/a/z.zip".into());
        // Before its archive, so it keeps its whole path until adopted.
        store.upsert_file(&long);
        store.upsert_file(&archive);
        assert_eq!(store.write_state().adopt_orphans(), 1);
        long.size_bytes = 9;
        store.upsert_file(&long);
        store.upsert_file(&sample("/a/after.rs"));
        store.write_state().compact();
        store.flush_to_disk(dir.path()).unwrap();
        let loaded = MemoryStore::new(dir.path()).unwrap();
        for s in [&store, &loaded] {
            assert_same(s.get_by_path(&long.path).unwrap(), &long);
            assert!(s.get_by_path("/a/after.rs").unwrap().is_some());
        }
    }
}
