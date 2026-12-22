//! The driver on an index fsd wrote (or an .efu list).
//!
//! Ignored by default. Give an index and run it (it only reads the file):
//!
//! ```sh
//! FERRY_TEST_FSID=/path/to/index.fsid cargo test --release real_index -- --ignored --nocapture
//! ```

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
        "SELECT count(*), count(DISTINCT path) FROM files",
        "SELECT count(*) FROM files WHERE path NOT LIKE '%' || name",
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
