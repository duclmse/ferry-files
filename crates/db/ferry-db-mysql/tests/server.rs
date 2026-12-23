//! The driver against a real server, run as Ferry runs it: its own process, over its pipes.
//!
//! Ignored by default. Give a server and run them:
//!
//! ```sh
//! FERRY_TEST_MYSQL=127.0.0.1:3306 FERRY_TEST_MYSQL_PASSWORD=… \
//!   cargo test -p ferry-db-mysql -- --ignored
//! ```
//!
//! They log in as root (or FERRY_TEST_MYSQL_USER), make a scratch database of their own and drop
//! it afterwards.

use ferry_db_protocol::export::Format;
use ferry_db_protocol::wire::Request;
use ferry_db_protocol::{
    Applied, Cell, Client, Edit, Full, Node, Opened, Page, Query, Structure, TableRef,
};
use std::collections::HashMap;
use std::path::Path;
use std::time::{Duration, Instant};

fn fields() -> HashMap<String, String> {
    let at = std::env::var("FERRY_TEST_MYSQL").expect("FERRY_TEST_MYSQL=host:port");
    let (host, port) = at.rsplit_once(':').expect("FERRY_TEST_MYSQL=host:port");
    [
        ("host", host.to_string()),
        ("port", port.to_string()),
        (
            "user",
            std::env::var("FERRY_TEST_MYSQL_USER").unwrap_or_else(|_| "root".into()),
        ),
        (
            "password",
            std::env::var("FERRY_TEST_MYSQL_PASSWORD").unwrap_or_default(),
        ),
        ("tls", "prefer".into()),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v))
    .collect()
}

fn connect(allow: bool) -> Client {
    let exe = Path::new(env!("CARGO_BIN_EXE_ferry-db-mysql"));
    let c = Client::spawn(exe, "MySQL", |l| eprintln!("driver: {l}")).unwrap();
    c.call::<()>(Request::Connect {
        fields: fields(),
        allow,
    })
    .unwrap();
    c
}

fn sql(c: &Client, sql: &str, rows: usize) -> Result<Opened, String> {
    c.call(Request::Open {
        query: Query::Sql {
            sql: sql.into(),
            confirmed: true,
        },
        rows,
    })
}

/// The scratch database, dropped when the test ends, however it ends.
struct Scratch {
    name: String,
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let c = connect(true);
        let _ = sql(&c, &format!("DROP DATABASE IF EXISTS `{}`", self.name), 1);
    }
}

fn text(c: &Cell) -> &str {
    match c {
        Cell::Text { v, .. } | Cell::Int { v } | Cell::Float { v } => v,
        _ => panic!("not text: {c:?}"),
    }
}

#[test]
#[ignore]
fn the_driver_browses_and_changes_a_database() {
    let db = Scratch {
        name: format!("ferry_test_{}", std::process::id()),
    };
    let c = connect(true);
    sql(&c, &format!("CREATE DATABASE `{}`", db.name), 1).unwrap();
    let long = "é".repeat(5000);
    let made = sql(
        &c,
        &format!(
            "USE `{0}`; \
             CREATE TABLE t (id INT PRIMARY KEY, name VARCHAR(40) NOT NULL, n DECIMAL(5,2), \
               d DATETIME(3), b VARBINARY(10), j JSON, big TEXT, f DOUBLE, flag BIT(3)); \
             CREATE INDEX t_name ON t (name); \
             CREATE TABLE plain (x INT); \
             CREATE VIEW v AS SELECT id, name FROM t; \
             INSERT INTO t VALUES (1, 'one', 1.5, '2024-02-03 04:05:06.789', x'00ff', '{{\"a\": 1}}', '{long}', 2, b'101'); \
             INSERT INTO t (id, name) WITH RECURSIVE s(i) AS (SELECT 2 UNION ALL SELECT i + 1 FROM s WHERE i < 1000) \
               SELECT i, CONCAT('row ', i) FROM s",
            db.name
        ),
        10,
    )
    .unwrap();
    assert_eq!(made.cursor, None);
    assert_eq!(made.changed, Some(1000), "the INSERTs' rows: {made:?}");

    // The tree.
    let schemas: Vec<Node> = c.call(Request::Tree { at: vec![] }).unwrap();
    assert!(schemas.iter().any(|n| n.name == db.name));
    let tables: Vec<Node> = c
        .call(Request::Tree {
            at: vec![db.name.clone()],
        })
        .unwrap();
    let kinds: Vec<(&str, &str)> = tables
        .iter()
        .map(|n| (n.name.as_str(), n.kind.as_str()))
        .collect();
    assert_eq!(kinds, [("plain", "table"), ("t", "table"), ("v", "view")]);
    let parts: Vec<Node> = c
        .call(Request::Tree {
            at: vec![db.name.clone(), "t".into()],
        })
        .unwrap();
    assert_eq!(parts[0].name, "id");
    // MySQL 8 writes "int", MariaDB "int(11)".
    assert!(parts[0].detail.starts_with("int") && parts[0].detail.ends_with(" · key"));
    assert!(
        parts
            .iter()
            .any(|n| n.kind == "index" && n.name == "t_name")
    );

    let t = TableRef {
        schema: db.name.clone(),
        name: "t".into(),
    };
    let s: Structure = c.call(Request::Structure { table: t.clone() }).unwrap();
    assert_eq!(s.kind, "table");
    assert_eq!(s.columns[0].pk, 1);
    assert!(s.columns[1].not_null);
    assert!(s.create[0].starts_with("CREATE TABLE `t`"));
    assert!(s.indexes.iter().any(|i| i.origin == "pk"));
    let n: u64 = c.call(Request::Count { table: t.clone() }).unwrap();
    assert_eq!(n, 1000);

    // A table's pages, by its key.
    let o: Opened = c
        .call(Request::Open {
            query: Query::Table {
                table: t.clone(),
                sort: None,
                filter: None,
            },
            rows: 300,
        })
        .unwrap();
    assert_eq!(o.paging.as_deref(), Some("key"));
    assert_eq!(o.page.rows.len(), 300);
    assert_eq!(o.columns[1].decl.as_deref(), Some("varchar(40)"));
    let first = &o.page.rows[0];
    assert_eq!(first[0], Cell::int(1));
    assert_eq!(text(&first[2]), "1.50");
    assert_eq!(text(&first[3]), "2024-02-03 04:05:06.789");
    assert!(matches!(first[4], Cell::Bytes { len: 2, .. }));
    assert_eq!(text(&first[5]), "{\"a\": 1}");
    assert!(first[6].is_cut());
    assert_eq!(first[7], Cell::Float { v: "2.0".into() });
    assert_eq!(first[8], Cell::int(5));
    let cursor = o.cursor.unwrap();
    let whole: Full = c
        .call(Request::Cell {
            cursor,
            row: 0,
            col: 6,
        })
        .unwrap();
    assert_eq!(whole.text.as_deref(), Some(long.as_str()));
    let mut seen = 300;
    loop {
        let p: Page = c.call(Request::Fetch { cursor, rows: 300 }).unwrap();
        seen += p.rows.len();
        if p.done {
            break;
        }
    }
    assert_eq!(seen, 1000);

    // Sorted and filtered, by offset.
    let o: Opened = c
        .call(Request::Open {
            query: Query::Table {
                table: t.clone(),
                sort: Some(ferry_db_protocol::Sort {
                    column: "name".into(),
                    desc: true,
                }),
                filter: Some("id < 20".into()),
            },
            rows: 5,
        })
        .unwrap();
    assert_eq!(o.paging.as_deref(), Some("offset"));
    assert_eq!(text(&o.page.rows[0][1]), "row 9");

    // Edits: shown first, then made in one transaction.
    let cursor = o.cursor.unwrap();
    let edits = vec![
        Edit::Update {
            row: 0,
            set: vec![(1, Some("it's \\ nine".into()))],
        },
        Edit::Insert {
            values: vec![(0, Some("5000".into())), (1, Some("new".into()))],
        },
        Edit::Delete { row: 1 },
    ];
    let dry: Applied = c
        .call(Request::Apply {
            cursor,
            edits: edits.clone(),
            dry_run: true,
        })
        .unwrap();
    assert_eq!(
        dry.sql[0],
        format!(
            "UPDATE `{}`.`t` SET `name` = 'it''s \\\\ nine' WHERE `id` = 9;",
            db.name
        )
    );
    let done: Applied = c
        .call(Request::Apply {
            cursor,
            edits,
            dry_run: false,
        })
        .unwrap();
    assert_eq!(done.changed, 3);
    let check = sql(
        &c,
        &format!(
            "SELECT name FROM `{}`.t WHERE id IN (9, 5000) ORDER BY id",
            db.name
        ),
        10,
    )
    .unwrap();
    assert_eq!(text(&check.page.rows[0][0]), "it's \\ nine");
    assert_eq!(text(&check.page.rows[1][0]), "new");
    // Saving a value as it was still finds its row.
    let o: Opened = c
        .call(Request::Open {
            query: Query::Table {
                table: t.clone(),
                sort: None,
                filter: None,
            },
            rows: 1,
        })
        .unwrap();
    let same: Applied = c
        .call(Request::Apply {
            cursor: o.cursor.unwrap(),
            edits: vec![Edit::Update {
                row: 0,
                set: vec![(1, Some("one".into()))],
            }],
            dry_run: false,
        })
        .unwrap();
    assert_eq!(same.changed, 1);
    // A table without a key can't be edited.
    let o: Opened = c
        .call(Request::Open {
            query: Query::Table {
                table: TableRef {
                    schema: db.name.clone(),
                    name: "plain".into(),
                },
                sort: None,
                filter: None,
            },
            rows: 1,
        })
        .unwrap();
    let e = c
        .call::<Applied>(Request::Apply {
            cursor: o.cursor.unwrap(),
            edits: vec![Edit::Delete { row: 0 }],
            dry_run: true,
        })
        .unwrap_err();
    assert!(e.contains("no primary key"), "{e}");

    // SQL results are paged; another query lets them go.
    let big = format!(
        "SELECT a.id, b.id FROM `{0}`.t a CROSS JOIN `{0}`.t b",
        db.name
    );
    let o = sql(&c, &big, 100).unwrap();
    let cursor = o.cursor.unwrap();
    assert_eq!(o.page.rows.len(), 100);
    assert!(!o.page.done);
    let p: Page = c.call(Request::Fetch { cursor, rows: 100 }).unwrap();
    assert_eq!(p.rows.len(), 100);
    let started = Instant::now();
    let other = sql(&c, "SELECT 1", 10).unwrap();
    assert_eq!(other.page.rows, vec![vec![Cell::int(1)]]);
    assert!(
        started.elapsed() < Duration::from_secs(10),
        "letting a million rows go took {:?}",
        started.elapsed()
    );
    let e = c
        .call::<Page>(Request::Fetch { cursor, rows: 100 })
        .unwrap_err();
    assert!(e.contains("another query ran"), "{e}");
    // The SQL connection keeps its state between statements.
    sql(&c, "SET @ferry = 42", 1).unwrap();
    let o = sql(&c, "SELECT @ferry", 1).unwrap();
    assert_eq!(text(&o.page.rows[0][0]), "42");

    // Cancel stops a running query.
    std::thread::scope(|s| {
        let running = s.spawn(|| sql(&c, "SELECT SLEEP(30)", 1));
        std::thread::sleep(Duration::from_millis(700));
        let started = Instant::now();
        c.cancel();
        let r = running.join().unwrap();
        assert!(started.elapsed() < Duration::from_secs(10));
        // SLEEP returns 1 when it's interrupted, rather than failing.
        match r {
            Ok(o) => assert_eq!(o.page.rows[0][0], Cell::int(1)),
            Err(e) => assert_eq!(e, "Stopped."),
        }
    });

    // Exports.
    let dir = tempfile::tempdir().unwrap();
    let to = dir.path().join("t.csv");
    let n: u64 = c
        .call(Request::Export {
            query: Query::Table {
                table: t.clone(),
                sort: None,
                filter: Some("id <= 2".into()),
            },
            format: Format::Csv,
            to: to.to_string_lossy().into_owned(),
        })
        .unwrap();
    assert_eq!(n, 2);
    let csv = std::fs::read_to_string(&to).unwrap();
    assert!(
        csv.starts_with("id,name,n,d,b,j,big,f,flag\r\n1,one,1.50,2024-02-03 04:05:06.789,AP8=")
    );

    // A read-only connection reads, and changes nothing.
    let ro = connect(false);
    let o = sql(&ro, &format!("SELECT COUNT(*) FROM `{}`.t", db.name), 1).unwrap();
    assert_eq!(text(&o.page.rows[0][0]), "1000");
    for bad in [
        format!("DELETE FROM `{}`.t", db.name),
        "SET SESSION TRANSACTION READ WRITE".into(),
        format!("SELECT 1; DROP DATABASE `{}`", db.name),
    ] {
        let e = sql(&ro, &bad, 1).unwrap_err();
        assert!(e.contains("read-only"), "{bad}: {e}");
    }
    // What passes the driver's own checks, the server still refuses: here a locking read.
    let e = sql(&ro, &format!("SELECT * FROM `{}`.t FOR UPDATE", db.name), 1).unwrap_err();
    assert_eq!(
        e,
        "This connection is read-only, so it can't change the database."
    );
    let o: Opened = ro
        .call(Request::Open {
            query: Query::Table {
                table: t.clone(),
                sort: None,
                filter: None,
            },
            rows: 1,
        })
        .unwrap();
    let e = ro
        .call::<Applied>(Request::Apply {
            cursor: o.cursor.unwrap(),
            edits: vec![Edit::Delete { row: 0 }],
            dry_run: false,
        })
        .unwrap_err();
    assert!(e.contains("read-only"), "{e}");
}

#[test]
#[ignore]
fn connecting_wrongly_says_what_to_check() {
    let exe = Path::new(env!("CARGO_BIN_EXE_ferry-db-mysql"));
    let c = Client::spawn(exe, "MySQL", |_| {}).unwrap();
    let mut f = fields();
    f.insert("password".into(), "certainly wrong".into());
    let e = c
        .call::<()>(Request::Connect {
            fields: f,
            allow: false,
        })
        .unwrap_err();
    assert_eq!(e, "The server refused the user or password.");
    let c = Client::spawn(exe, "MySQL", |_| {}).unwrap();
    let mut f = fields();
    f.insert("port".into(), "1".into());
    let e = c
        .call::<()>(Request::Connect {
            fields: f,
            allow: false,
        })
        .unwrap_err();
    assert!(e.starts_with("Nothing answered at"), "{e}");
}
