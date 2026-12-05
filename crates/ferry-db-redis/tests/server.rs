//! The driver against a real server, run as Ferry runs it: its own process, over its pipes.
//!
//! Ignored by default. Give a server and run them:
//!
//! ```sh
//! FERRY_TEST_REDIS=127.0.0.1:6379 cargo test -p ferry-db-redis -- --ignored
//! ```
//!
//! FERRY_TEST_REDIS_PASSWORD (and _USER) log in. They work in database 15 (or
//! FERRY_TEST_REDIS_DB), on keys of their own named `ferry_test:<pid>:…`, and delete those after.

use ferry_db_protocol::export::Format;
use ferry_db_protocol::wire::Request;
use ferry_db_protocol::{Applied, Cell, Client, Edit, Full, Node, Opened, Page, Query, TableRef};
use std::collections::HashMap;
use std::path::Path;
use std::time::{Duration, Instant};

fn db() -> String {
    format!(
        "db{}",
        std::env::var("FERRY_TEST_REDIS_DB").unwrap_or_else(|_| "15".into())
    )
}

fn fields() -> HashMap<String, String> {
    let at = std::env::var("FERRY_TEST_REDIS").expect("FERRY_TEST_REDIS=host:port");
    let (host, port) = at.rsplit_once(':').expect("FERRY_TEST_REDIS=host:port");
    [
        ("host", host.to_string()),
        ("port", port.to_string()),
        (
            "user",
            std::env::var("FERRY_TEST_REDIS_USER").unwrap_or_default(),
        ),
        (
            "password",
            std::env::var("FERRY_TEST_REDIS_PASSWORD").unwrap_or_default(),
        ),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v))
    .collect()
}

fn connect(allow: bool) -> Client {
    let exe = Path::new(env!("CARGO_BIN_EXE_ferry-db-redis"));
    let c = Client::spawn(exe, "Redis", |l| eprintln!("driver: {l}")).unwrap();
    c.call::<()>(Request::Connect {
        fields: fields(),
        allow,
    })
    .unwrap();
    c
}

fn run(c: &Client, command: &str) -> Result<Opened, String> {
    c.call(Request::Open {
        query: Query::Sql {
            sql: command.into(),
            confirmed: true,
        },
        rows: 1000,
    })
}

fn text(c: &Cell) -> &str {
    match c {
        Cell::Text { v, .. } | Cell::Int { v } | Cell::Float { v } => v,
        _ => panic!("not text: {c:?}"),
    }
}

/// The test's keys, deleted when it ends, however it ends.
struct Scratch {
    prefix: String,
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let c = connect(true);
        let n = db()[2..].to_string();
        let _ = run(&c, &format!("SELECT {n}"));
        if let Ok(o) = run(&c, &format!("KEYS {}*", self.prefix)) {
            for r in o.page.rows {
                let _ = run(&c, &format!("DEL \"{}\"", text(&r[1])));
            }
        }
    }
}

#[test]
#[ignore]
fn the_driver_browses_and_changes_keys() {
    let s = Scratch {
        prefix: format!("ferry_test:{}:", std::process::id()),
    };
    let p = &s.prefix;
    let c = connect(true);
    run(&c, &format!("SELECT {}", &db()[2..])).unwrap();
    let long = "é".repeat(3000);
    for cmd in [
        format!("SET {p}s hello"),
        format!("SET {p}long {long}"),
        format!("SET {p}bin \"\\xff\\x00\\x01\""),
        format!("EXPIRE {p}s 1000"),
        format!("HSET {p}h f v g w"),
        format!("RPUSH {p}l 1 2 3 4 5 6 7 8 9 10 11 12"),
        format!("SADD {p}set a"),
        format!("ZADD {p}z 1.5 m 2 n"),
        format!("XADD {p}x 1-1 k v"),
    ] {
        run(&c, &cmd).unwrap();
    }

    let schemas: Vec<Node> = c.call(Request::Tree { at: vec![] }).unwrap();
    let mine = schemas
        .iter()
        .find(|n| n.name == db())
        .expect("the test's database");
    assert!(mine.detail.ends_with("keys"), "{mine:?}");
    let tables: Vec<Node> = c.call(Request::Tree { at: vec![db()] }).unwrap();
    assert_eq!(tables[0].name, "keys");
    let cols: Vec<Node> = c
        .call(Request::Tree {
            at: vec![db(), "keys".into()],
        })
        .unwrap();
    assert_eq!(cols.len(), 5);

    let t = TableRef {
        schema: db(),
        name: "keys".into(),
    };
    let o: Opened = c
        .call(Request::Open {
            query: Query::Table {
                table: t.clone(),
                sort: None,
                filter: Some(format!("{p}*")),
            },
            rows: 3,
        })
        .unwrap();
    assert_eq!(o.page.rows.len(), 3);
    let cursor = o.cursor.unwrap();
    let mut rows = o.page.rows;
    let mut done = o.page.done;
    while !done {
        let page: Page = c.call(Request::Fetch { cursor, rows: 3 }).unwrap();
        rows.extend(page.rows);
        done = page.done;
    }
    assert_eq!(rows.len(), 8);
    let by_key: HashMap<String, (usize, &Vec<Cell>)> = rows
        .iter()
        .enumerate()
        .filter_map(|(i, r)| match &r[0] {
            Cell::Text { v, .. } => Some((v.strip_prefix(p.as_str())?.to_string(), (i, r))),
            _ => None,
        })
        .collect();
    let row = |k: &str| by_key.get(k).unwrap_or_else(|| panic!("no {k}")).1;
    assert_eq!(row("s")[1], Cell::text("string"));
    assert!(matches!(&row("s")[2], Cell::Int { v } if v.parse::<i64>().unwrap() > 990));
    assert_eq!(row("s")[3], Cell::int(5));
    assert_eq!(row("s")[4], Cell::text("hello"));
    assert_eq!(row("h")[2], Cell::Null);
    assert_eq!(text(&row("h")[4]), r#"{"f": "v", "g": "w"}"#);
    assert_eq!(
        text(&row("l")[4]),
        r#"["1", "2", "3", "4", "5", "6", "7", "8", "9", "10", …]"#
    );
    assert_eq!(text(&row("z")[4]), r#"[["m", 1.5], ["n", 2.0]]"#);
    assert_eq!(text(&row("set")[4]), r#"["a"]"#);
    assert!(text(&row("x")[4]).contains(r#""1-1""#));
    assert!(matches!(row("bin")[4], Cell::Bytes { len: 3, .. }));
    assert!(row("long")[4].is_cut());
    let (at, _) = by_key["long"];
    let whole: Full = c
        .call(Request::Cell {
            cursor,
            row: at as u64,
            col: 4,
        })
        .unwrap();
    assert_eq!(whole.text.as_deref(), Some(long.as_str()));

    // Edits. Before Redis 6, SET can't keep a TTL, so values aren't typed.
    let info = run(&c, "INFO server").unwrap();
    let major: u32 = text(&info.page.rows[0][0])
        .lines()
        .find_map(|l| l.strip_prefix("redis_version:"))
        .and_then(|v| v.split('.').next()?.parse().ok())
        .unwrap();
    let keepttl = major >= 6;
    let (s_at, _) = by_key["s"];
    let (h_at, _) = by_key["h"];
    let (set_at, _) = by_key["set"];
    if !keepttl {
        let e = c
            .call::<Applied>(Request::Apply {
                cursor,
                edits: vec![Edit::Update {
                    row: s_at as u64,
                    set: vec![(4, Some("bye now".into()))],
                }],
                dry_run: true,
            })
            .unwrap_err();
        assert!(e.contains("older than Redis 6"), "{e}");
    }
    let mut set = vec![(2, None), (0, Some(format!("{p}s2")))];
    if keepttl {
        set.insert(0, (4, Some("bye now".into())));
    }
    let edits = vec![
        Edit::Update {
            row: s_at as u64,
            set,
        },
        Edit::Insert {
            values: vec![(0, Some(format!("{p}new"))), (4, Some("fresh".into()))],
        },
        Edit::Delete { row: set_at as u64 },
    ];
    let dry: Applied = c
        .call(Request::Apply {
            cursor,
            edits: edits.clone(),
            dry_run: true,
        })
        .unwrap();
    if keepttl {
        assert_eq!(dry.sql[0], format!("SET {p}s \"bye now\" KEEPTTL"));
    }
    let done: Applied = c
        .call(Request::Apply {
            cursor,
            edits,
            dry_run: false,
        })
        .unwrap();
    assert_eq!(done.changed, if keepttl { 5 } else { 4 });
    assert_eq!(
        run(&c, &format!("GET {p}s2")).unwrap().page.rows[0][0],
        Cell::text(if keepttl { "bye now" } else { "hello" })
    );
    assert_eq!(
        run(&c, &format!("TTL {p}s2")).unwrap().page.rows[0][0],
        Cell::int(-1)
    );
    assert_eq!(
        run(&c, &format!("GET {p}new")).unwrap().page.rows[0][0],
        Cell::text("fresh")
    );
    assert_eq!(
        run(&c, &format!("EXISTS {p}set")).unwrap().page.rows[0][0],
        Cell::int(0)
    );
    // A hash's value isn't typed, and nothing else in the same save is made.
    let e = c
        .call::<Applied>(Request::Apply {
            cursor,
            edits: vec![
                Edit::Insert {
                    values: vec![(0, Some(format!("{p}never")))],
                },
                Edit::Update {
                    row: h_at as u64,
                    set: vec![(4, Some("x".into()))],
                },
            ],
            dry_run: false,
        })
        .unwrap_err();
    assert!(
        e.contains("only a string's value") || e.contains("older than Redis 6"),
        "{e}"
    );
    assert_eq!(
        run(&c, &format!("EXISTS {p}never")).unwrap().page.rows[0][0],
        Cell::int(0)
    );
    // A key that's gone.
    let e = c
        .call::<Applied>(Request::Apply {
            cursor,
            edits: vec![Edit::Delete { row: set_at as u64 }],
            dry_run: false,
        })
        .unwrap_err();
    assert!(e.contains("isn't there any more"), "{e}");

    // Replies as rows.
    let o = run(&c, &format!("HGETALL {p}h")).unwrap();
    let names: Vec<&str> = o.columns.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, ["field", "value"]);
    assert_eq!(o.page.rows.len(), 2);
    let o = run(&c, &format!("LRANGE {p}l 0 -1")).unwrap();
    assert_eq!(o.page.rows.len(), 12);
    assert_eq!(o.page.rows[11], vec![Cell::int(12), Cell::text("12")]);
    let o = run(&c, &format!("GET {p}nothing")).unwrap();
    assert_eq!(o.page.rows, vec![vec![Cell::Null]]);
    let e = run(&c, &format!("INCR {p}h")).unwrap_err();
    assert!(e.starts_with("WRONGTYPE"), "{e}");

    // Cancel stops a blocked command.
    std::thread::scope(|sc| {
        let blocked = sc.spawn(|| run(&c, &format!("BLPOP {p}empty 30")));
        std::thread::sleep(Duration::from_millis(500));
        let started = Instant::now();
        c.cancel();
        assert_eq!(blocked.join().unwrap().unwrap_err(), "Stopped.");
        assert!(started.elapsed() < Duration::from_secs(5));
    });
    run(&c, "PING").unwrap();

    // Exports.
    let dir = tempfile::tempdir().unwrap();
    let to = dir.path().join("keys.json");
    let n: u64 = c
        .call(Request::Export {
            query: Query::Table {
                table: t.clone(),
                sort: None,
                filter: Some(format!("{p}h")),
            },
            format: Format::Json,
            to: to.to_string_lossy().into_owned(),
        })
        .unwrap();
    assert_eq!(n, 1);
    let json = std::fs::read_to_string(&to).unwrap();
    assert!(json.contains(r#""type":"hash""#), "{json}");
    assert!(json.contains(r#"\"g\": \"w\""#), "{json}");

    // A read-only connection reads, and changes nothing.
    let ro = connect(false);
    run(&ro, &format!("SELECT {}", &db()[2..])).unwrap();
    assert_eq!(
        run(&ro, &format!("GET {p}new")).unwrap().page.rows[0][0],
        Cell::text("fresh")
    );
    let e = run(&ro, &format!("SET {p}new x")).unwrap_err();
    assert!(e.contains("read-only"), "{e}");
    let o: Opened = ro
        .call(Request::Open {
            query: Query::Table {
                table: t,
                sort: None,
                filter: Some(format!("{p}*")),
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
    let exe = Path::new(env!("CARGO_BIN_EXE_ferry-db-redis"));
    let c = Client::spawn(exe, "Redis", |_| {}).unwrap();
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
