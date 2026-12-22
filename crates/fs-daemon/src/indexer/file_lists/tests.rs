use std::path::{Path, PathBuf};

use super::*;
use crate::indexer::exclusions::SkipList;
use crate::store::memory_store::MemoryStore;

const HEADER: &str = "Filename,Size,Date Modified,Date Created,Attributes\r\n";
// 2024-01-01T00:00:00Z as FILETIME.
const JAN_2024: &str = "133485408000000000";

fn store(data: &Path) -> FileStore {
    FileStore::new(MemoryStore::new(data).unwrap())
}

fn write_list(path: &Path, rows: &[&str]) {
    let mut text = HEADER.to_owned();
    for r in rows {
        text.push_str(r);
        text.push_str("\r\n");
    }
    std::fs::write(path, text).unwrap();
}

fn has(store: &FileStore, path: &str) -> bool {
    store.get_by_path(path).unwrap().is_some()
}

struct Setup {
    _tmp: tempfile::TempDir,
    data: PathBuf,
    list: PathBuf,
    other: PathBuf,
}

fn setup() -> Setup {
    let tmp = tempfile::TempDir::new().unwrap();
    let data = tmp.path().join("data");
    std::fs::create_dir_all(&data).unwrap();
    Setup {
        list: tmp.path().join("offline.efu"),
        other: tmp.path().join("other.efu"),
        data,
        _tmp: tmp,
    }
}

#[test]
fn a_list_becomes_searchable_entries() {
    {
        let s = setup();
        let store = store(&s.data);
        write_list(
            &s.list,
            &[
                &format!(r#""D:\Photos\",0,{JAN_2024},{JAN_2024},16"#),
                &format!(r#""D:\Photos\Beach.JPG",2048,{JAN_2024},,34"#),
                r#""D:\Photos\.thumbs",10,,,32"#,
                r#""C:\watched\a.txt",1,,,32"#,
            ],
        );
        let roots = [PathBuf::from(r"C:\Watched")];
        let report = sync(
            &store,
            std::slice::from_ref(&s.list),
            &roots,
            &SkipList::default(),
            &s.data,
        )
        .unwrap();
        let loaded = &report.loaded[0];
        assert_eq!((loaded.entries, loaded.under_watch_paths), (3, 1));

        let dir = store.get_by_path(r"D:\Photos").unwrap().unwrap();
        assert!(dir.is_dir);
        assert_eq!(dir.name, "Photos");
        assert_eq!(dir.extension, None);
        assert_eq!(dir.mtime, 1_704_067_200);
        let photo = store.get_by_path(r"D:\Photos\Beach.JPG").unwrap().unwrap();
        assert_eq!(photo.size_bytes, 2048);
        assert_eq!(photo.extension.as_deref(), Some("jpg"));
        assert!(photo.is_hidden, "attribute 2 is hidden");
        assert_eq!(photo.attrib_bitmask, attrib::ARCHIVE | attrib::HIDDEN);
        assert_eq!(photo.ctime, 0);
        let dotfile = store.get_by_path(r"D:\Photos\.thumbs").unwrap().unwrap();
        assert!(dotfile.is_hidden);
        assert_eq!(dotfile.extension, None);
        assert!(
            !has(&store, r"C:\watched\a.txt"),
            "the crawl owns watch paths"
        );

        // Unchanged, it is not read again.
        let again = sync(
            &store,
            std::slice::from_ref(&s.list),
            &roots,
            &SkipList::default(),
            &s.data,
        )
        .unwrap();
        assert!(again.loaded.is_empty());
    }
}

#[test]
fn a_changed_list_replaces_its_entries() {
    {
        let s = setup();
        let store = store(&s.data);
        write_list(&s.list, &[r#""/disk/a",1,,,32"#, r#""/disk/b",1,,,32"#]);
        write_list(&s.other, &[r#""/disk/b",1,,,32"#]);
        let lists = [s.list.clone(), s.other.clone()];
        sync(&store, &lists, &[], &SkipList::default(), &s.data).unwrap();

        write_list(&s.list, &[r#""/disk/c",1,,,32"#]);
        let report = sync(&store, &lists, &[], &SkipList::default(), &s.data).unwrap();
        assert_eq!(report.loaded.len(), 1);
        assert_eq!(
            report.loaded[0].removed, 1,
            "a goes; b is the other list's too"
        );
        assert!(!has(&store, "/disk/a"));
        assert!(has(&store, "/disk/b"));
        assert!(has(&store, "/disk/c"));
    }
}

#[test]
fn a_list_dropped_from_the_config_takes_its_entries() {
    {
        let s = setup();
        let store = store(&s.data);
        write_list(&s.list, &[r#""/disk/a",1,,,32"#, r#""/w/real",1,,,32"#]);
        sync(
            &store,
            std::slice::from_ref(&s.list),
            &[],
            &SkipList::default(),
            &s.data,
        )
        .unwrap();
        assert!(has(&store, "/w/real"));

        // /w is now a watch path, so /w/real is the crawl's and stays.
        let report = sync(
            &store,
            &[],
            &[PathBuf::from("/w")],
            &SkipList::default(),
            &s.data,
        )
        .unwrap();
        assert_eq!(report.dropped, [(s.list.clone(), 1)]);
        assert!(!has(&store, "/disk/a"));
        assert!(has(&store, "/w/real"));
        assert_eq!(
            std::fs::read_dir(s.data.join(DIR)).unwrap().count(),
            0,
            "nothing kept for a list that is gone"
        );
    }
}

#[test]
fn a_missing_list_keeps_its_entries() {
    {
        let s = setup();
        let store = store(&s.data);
        write_list(&s.list, &[r#""/disk/a",1,,,32"#]);
        sync(
            &store,
            std::slice::from_ref(&s.list),
            &[],
            &SkipList::default(),
            &s.data,
        )
        .unwrap();
        std::fs::remove_file(&s.list).unwrap();
        let report = sync(
            &store,
            std::slice::from_ref(&s.list),
            &[],
            &SkipList::default(),
            &s.data,
        )
        .unwrap();
        assert_eq!(report.unreadable.len(), 1);
        assert!(has(&store, "/disk/a"));
    }
}

#[test]
fn memory_store_entries_survive_a_restart() {
    let s = setup();
    {
        let store = FileStore::new(MemoryStore::new(&s.data).unwrap());
        write_list(&s.list, &[r#""/disk/a",1,,,32"#]);
        sync(
            &store,
            std::slice::from_ref(&s.list),
            &[],
            &SkipList::default(),
            &s.data,
        )
        .unwrap();
    }
    // No clean shutdown in between: the sync saved the store itself.
    let store = FileStore::new(MemoryStore::new(&s.data).unwrap());
    assert!(has(&store, "/disk/a"));
    let report = sync(
        &store,
        std::slice::from_ref(&s.list),
        &[],
        &SkipList::default(),
        &s.data,
    )
    .unwrap();
    assert!(report.loaded.is_empty());
}

#[test]
fn watch_paths_match_by_component_and_ignore_case() {
    let roots = [r"C:\Users".to_owned(), "/".to_owned()];
    assert!(under_any(r"c:\users\x", &roots[..1]));
    assert!(under_any(r"C:\Users", &roots[..1]));
    assert!(!under_any(r"C:\UsersX\y", &roots[..1]));
    assert!(under_any("/anything", &roots[1..]));
    assert_eq!(trim_separators(r"D:\"), "D:");
    assert_eq!(trim_separators("/"), "/");
}

#[test]
fn exclusions_keep_entries_out_and_a_change_reloads_the_list() {
    let s = setup();
    let store = store(&s.data);
    write_list(
        &s.list,
        &[
            r#""D:\p\node_modules",0,,,16"#,
            r#""D:\p\node_modules\x.js",1,,,32"#,
            r#""D:\p\main.rs",1,,,32"#,
            r#""D:\p\.env",1,,,32"#,
        ],
    );
    let lists = [s.list.clone()];
    let skip = SkipList {
        patterns: vec!["**/node_modules".into(), "**/node_modules/**".into()],
        hidden: true,
        roots: Vec::new(),
    };
    let report = sync(&store, &lists, &[], &skip, &s.data).unwrap();
    assert_eq!(
        (report.loaded[0].entries, report.loaded[0].excluded),
        (1, 3)
    );
    assert!(has(&store, r"D:\p\main.rs"));
    assert!(!has(&store, r"D:\p\node_modules\x.js"));
    assert!(!has(&store, r"D:\p\.env"));

    // The list itself is unchanged; dropping the patterns brings its rows in.
    let report = sync(&store, &lists, &[], &SkipList::default(), &s.data).unwrap();
    assert_eq!(report.loaded[0].entries, 4);
    assert!(has(&store, r"D:\p\node_modules\x.js"));
    assert!(has(&store, r"D:\p\.env"));
}
