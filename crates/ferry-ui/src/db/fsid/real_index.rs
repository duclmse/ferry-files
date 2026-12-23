//! The driver on an index fsd wrote.
//!
//! Ignored by default. Give an index and run it (it only reads the file):
//!
//! ```sh
//! FERRY_TEST_FSID=/path/to/index.fsid cargo test --release real_index -- --ignored --nocapture
//! ```
//!
//! With `FERRY_TEST_FSID_AGAIN` too, the same index in the other version (fsd's
//! `a_real_index_saves_as_version_6` writes one), both answer the same.

use ferry_core::db::{Query, Session, TableRef};
use std::path::Path;
use std::time::Instant;

#[test]
#[ignore = "needs an index: FERRY_TEST_FSID"]
fn an_index_fsd_wrote() {
    let path = std::env::var("FERRY_TEST_FSID").expect("FERRY_TEST_FSID=/path/to/index.fsid");
    let began = Instant::now();
    let s = super::open(Path::new(&path)).unwrap();
    let count = s
        .count(&TableRef {
            schema: "main".into(),
            name: "files".into(),
        })
        .unwrap();
    println!("{count} entries read in {:?}", began.elapsed());
    assert!(count > 0);
    for sql in [
        "SELECT count(*), count(DISTINCT full_path) FROM files",
        "SELECT count(*) FROM files WHERE full_path NOT LIKE '%' || name",
        "SELECT kind, count(*), sum(size) FROM files GROUP BY kind",
        "SELECT id, size FROM files ORDER BY size DESC LIMIT 100",
        "SELECT * FROM extensions",
        "SELECT * FROM header",
    ] {
        let o = s
            .open(
                Query::Sql {
                    sql: sql.into(),
                    confirmed: false,
                },
                5,
            )
            .unwrap();
        assert!(!o.page.rows.is_empty());
        println!("{sql}: {} ms, {:?}", o.ms, o.page.rows);
    }
    // A folder's entries found by walking to it, and (with a `+`, which keeps the condition to
    // SQLite) by reading every one.
    let ids = |plus: &str| {
        let o = s
            .open(
                Query::Sql {
                    sql: format!(
                        "WITH some AS MATERIALIZED (SELECT DISTINCT folder AS f FROM files \
                         WHERE id % 50021 = 1) \
                         SELECT id FROM some CROSS JOIN files WHERE {plus}folder = f ORDER BY id"
                    ),
                    confirmed: false,
                },
                100_000,
            )
            .unwrap();
        println!("folders with {plus:?}: {} ms", o.ms);
        format!("{:?}", o.page.rows)
    };
    assert_eq!(ids(""), ids("+"));
}

/// How long it takes to open the index unpacking it, to keep its copy, and to open that.
#[test]
#[ignore = "needs an index: FERRY_TEST_FSID"]
fn kept_copy_of_an_index_fsd_wrote() {
    let path = std::env::var("FERRY_TEST_FSID").expect("FERRY_TEST_FSID=/path/to/index.fsid");
    let cache = tempfile::tempdir().unwrap();
    let began = Instant::now();
    let x = super::index::Index::open_in(Path::new(&path), cache.path()).unwrap();
    if x.is_kept().is_none() {
        println!("version 6, read in place: opened in {:?}", began.elapsed());
        return;
    }
    println!("unpacked {} entries in {:?}", x.len(), began.elapsed());
    let began = Instant::now();
    let len = x.keep_in(cache.path()).unwrap();
    println!("kept {len} bytes in {:?}", began.elapsed());
    let began = Instant::now();
    let y = super::index::Index::open_in(Path::new(&path), cache.path()).unwrap();
    println!("opened the kept copy in {:?}", began.elapsed());
    assert_eq!(y.is_kept(), Some(true));
    assert_eq!((y.len(), y.live, &y.header), (x.len(), x.live, &x.header));
}

/// The same index as version 5 and as version 6 (`FERRY_TEST_FSID_AGAIN`) answers the same, and
/// how long each takes.
#[test]
#[ignore = "needs an index in both versions: FERRY_TEST_FSID, FERRY_TEST_FSID_AGAIN"]
fn an_index_in_both_versions() {
    let answers = |var: &str| {
        let path = std::env::var(var).unwrap_or_else(|_| panic!("{var}=/path/to/index.fsid"));
        let began = Instant::now();
        let s = super::open(Path::new(&path)).unwrap();
        println!("{var}: opened in {:?}", began.elapsed());
        [
            "SELECT count(*), sum(size), max(modified), sum(length(full_path)), sum(unicode(name)), sum(attributes), sum(hidden) FROM files",
            "SELECT full_path, size, kind FROM files ORDER BY full_path LIMIT 20 OFFSET 1000",
            "SELECT full_path, size FROM files WHERE full_path LIKE '%.txt' ORDER BY full_path LIMIT 50",
            "SELECT folder, count(*) FROM files GROUP BY folder ORDER BY 2 DESC, 1 LIMIT 20",
            "SELECT * FROM extensions",
        ]
        .map(|sql| {
            let o = s
                .open(
                    Query::Sql {
                        sql: sql.into(),
                        confirmed: false,
                    },
                    100_000,
                )
                .unwrap();
            println!("{var}: {sql}: {} ms", o.ms);
            format!("{:?}", o.page.rows)
        })
    };
    let (a, b) = (answers("FERRY_TEST_FSID"), answers("FERRY_TEST_FSID_AGAIN"));
    // Ids aren't asked for: a save drops removed entries and numbers the rest again.
    for (k, (a, b)) in a.iter().zip(&b).enumerate() {
        assert_eq!(a, b, "query {k}");
    }
}

/// What a query's reading costs, part by part, in each file given (`FERRY_TEST_FSID`, and
/// `FERRY_TEST_FSID_AGAIN` if set): every record, every path, random paths, folders walked to.
#[test]
#[ignore = "needs an index: FERRY_TEST_FSID"]
fn reading_costs() {
    use super::index::{Find, Index, Reader, folder};
    for var in ["FERRY_TEST_FSID", "FERRY_TEST_FSID_AGAIN"] {
        let Ok(path) = std::env::var(var) else {
            continue;
        };
        let cache = tempfile::tempdir().unwrap();
        let t = Instant::now();
        let x = Index::open_in(Path::new(&path), cache.path()).unwrap();
        let open = t.elapsed();
        let n = x.len() as u32;
        let time = |f: &mut dyn FnMut(&mut Reader)| {
            let t = Instant::now();
            f(&mut Reader::new());
            t.elapsed()
        };
        let mut live = vec![];
        let records = time(&mut |r| {
            live = (0..n).filter(|&i| x.get(r, i).unwrap().is_some()).collect();
        });
        let mut folders = vec![];
        let paths = time(&mut |r| {
            for &i in &live {
                let e = x.get(r, i).unwrap().unwrap();
                let p = x.path(r, &e).unwrap();
                if i % 1009 == 0 {
                    folders.push(folder(&p).unwrap_or("").to_string());
                }
            }
        });
        // The same entries each time, in an order of no use to a cache.
        let some: Vec<u32> = (0..10_000u64)
            .map(|k| live[(k * 2_654_435_761 % live.len() as u64) as usize])
            .collect();
        let random = time(&mut |r| {
            for &i in &some {
                let e = x.get(r, i).unwrap().unwrap();
                x.path(r, &e).unwrap();
            }
        });
        let walks = time(&mut |r| {
            for f in &folders {
                x.find(r, f, Find::In).unwrap();
            }
        });
        println!(
            "{var}: {n} entries; open {open:?}; every record {records:?}; every path {paths:?}; \
             10k random paths {random:?}; {} folders walked to {walks:?}",
            folders.len()
        );
    }
}
