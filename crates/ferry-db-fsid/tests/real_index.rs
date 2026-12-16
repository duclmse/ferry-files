//! The driver on an index fsd wrote (or an .efu list), run as Ferry runs it: its own process, over its pipes.
//!
//! Ignored by default. Give an index and run it (it only reads the file):
//!
//! ```sh
//! FERRY_TEST_FSID=/path/to/index.fsid cargo test --release -p ferry-db-fsid --test real_index -- --ignored --nocapture
//! ```

use ferry_db_protocol::wire::Request;
use ferry_db_protocol::{Client, Opened, Query, TableRef};
use std::path::Path;
use std::time::Instant;

#[test]
#[ignore = "needs an index: FERRY_TEST_FSID"]
fn an_index_fsd_wrote() {
    let path = std::env::var("FERRY_TEST_FSID").expect("FERRY_TEST_FSID=/path/to/index.fsid");
    let exe = Path::new(env!("CARGO_BIN_EXE_ferry-db-fsid"));
    let c = Client::spawn(exe, "fsd index", |l| eprintln!("driver: {l}")).unwrap();
    let began = Instant::now();
    c.call::<()>(Request::Connect {
        fields: [("path".to_string(), path)].into(),
        allow: false,
    })
    .unwrap();
    let count: u64 = c
        .call(Request::Count {
            table: TableRef {
                schema: "main".into(),
                name: "files".into(),
            },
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
        let o: Opened = c
            .call(Request::Open {
                query: Query::Sql {
                    sql: sql.into(),
                    confirmed: false,
                },
                rows: 5,
            })
            .unwrap();
        assert!(!o.page.rows.is_empty());
        println!("{sql}: {} ms, {:?}", o.ms, o.page.rows);
    }
    // A folder's entries found by walking to it, and (with a `+`, which keeps the condition to
    // SQLite) by reading every one.
    let ids = |plus: &str| {
        let o: Opened = c
            .call(Request::Open {
                query: Query::Sql {
                    sql: format!(
                        "WITH some AS MATERIALIZED (SELECT DISTINCT folder AS f FROM files \
                         WHERE id % 50021 = 1) \
                         SELECT id FROM some CROSS JOIN files WHERE {plus}folder = f ORDER BY id"
                    ),
                    confirmed: false,
                },
                rows: 100_000,
            })
            .unwrap();
        println!("folders with {plus:?}: {} ms", o.ms);
        format!("{:?}", o.page.rows)
    };
    assert_eq!(ids(""), ids("+"));
}
