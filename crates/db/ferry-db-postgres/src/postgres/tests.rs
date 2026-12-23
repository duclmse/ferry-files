//! The decoding and SQL-reading tests run always. Those against a server run only when
//! `FERRY_TEST_PG` is a connection string (`host=localhost port=5432 user=postgres`) for a role
//! that may create databases: each makes a database of its own and drops it afterwards.

use super::*;
use std::str::FromStr;

fn ty(oid: u32) -> Type {
    Type::from_oid(oid).unwrap()
}

#[test]
fn numbers_read_as_postgres_writes_them() {
    // 12345.678: digits 1, 2345, 6780, weight 1, scale 3.
    let mut b = vec![0, 3, 0, 1, 0, 0, 0, 3];
    for d in [1u16, 2345, 6780] {
        b.extend(d.to_be_bytes());
    }
    assert_eq!(numeric(&b).unwrap(), "12345.678");
    // -0.05: digit 500, weight -1, scale 2.
    let b = [0, 1, 0xff, 0xff, 0x40, 0, 0, 2, 0x01, 0xf4];
    assert_eq!(numeric(&b).unwrap(), "-0.05");
    // 0 with scale 2.
    assert_eq!(numeric(&[0, 0, 0, 0, 0, 0, 0, 2]).unwrap(), "0.00");
    // 20000: digit 2, weight 1.
    assert_eq!(numeric(&[0, 1, 0, 1, 0, 0, 0, 0, 0, 2]).unwrap(), "20000");
    assert_eq!(numeric(&[0, 0, 0, 0, 0xc0, 0, 0, 0]).unwrap(), "NaN");
    assert_eq!(
        decode(&ty(FLOAT8), &f64::INFINITY.to_be_bytes()),
        Some(V::Num("Infinity".into()))
    );
    assert_eq!(
        decode(&ty(MONEY), &(-1234i64).to_be_bytes()),
        Some(V::Num("-12.34".into()))
    );
}

#[test]
fn dates_and_times_read_as_postgres_writes_them() {
    assert_eq!(date(0), "2000-01-01");
    assert_eq!(date(-1), "1999-12-31");
    assert_eq!(date(9190), "2025-02-28");
    assert_eq!(date(i32::MAX), "infinity");
    // 1 BC is year 0: 2000-01-01 less 730_485 days (2000 years by the proleptic calendar).
    assert_eq!(date(-730_485), "0001-01-01 BC");
    assert_eq!(date(-730_485 - 1), "0002-12-31 BC");
    assert_eq!(time(3_723_500_000), "01:02:03.5");
    assert_eq!(time(0), "00:00:00");
    assert_eq!(
        timestamp(DAY_US + 1_000_000, "+00"),
        "2000-01-02 00:00:01+00"
    );
    assert_eq!(offset(19_800), "+05:30");
    assert_eq!(offset(-3600), "-01");
    assert_eq!(
        interval(4 * 3_600_000_000 + 5_000_000, 3, 14),
        "1 year 2 mons 3 days 04:00:05"
    );
    assert_eq!(interval(0, 0, 0), "00:00:00");
    assert_eq!(interval(-60_000_000, 1, 0), "1 day -00:01:00");
}

#[test]
fn other_types_read_as_postgres_writes_them() {
    assert_eq!(
        decode(&ty(UUID), &[0x12; 16]),
        Some(V::Text("12121212-1212-1212-1212-121212121212".into()))
    );
    assert_eq!(
        decode(&ty(INET), &[2, 32, 0, 4, 10, 0, 0, 1]),
        Some(V::Text("10.0.0.1".into()))
    );
    assert_eq!(
        decode(&ty(CIDR), &[2, 8, 1, 4, 10, 0, 0, 0]),
        Some(V::Text("10.0.0.0/8".into()))
    );
    assert_eq!(
        decode(&ty(JSONB), b"\x01{\"a\": 1}"),
        Some(V::Text("{\"a\": 1}".into()))
    );
    assert_eq!(
        decode(&ty(TID), &[0, 0, 0, 7, 0, 2]),
        Some(V::Text("(7,2)".into()))
    );
    // int4[] {1,NULL,3}: one dimension, has nulls, element oid, 3 from 1.
    let mut b = Vec::new();
    for x in [1i32, 1, INT4 as i32, 3, 1] {
        b.extend(x.to_be_bytes());
    }
    for v in [Some(1i32), None, Some(3)] {
        match v {
            Some(v) => {
                b.extend(4i32.to_be_bytes());
                b.extend(v.to_be_bytes());
            }
            None => b.extend((-1i32).to_be_bytes()),
        }
    }
    assert_eq!(
        decode(&Type::INT4_ARRAY, &b),
        Some(V::Text("{1,NULL,3}".into()))
    );
    assert_eq!(quoted("a b", &['{']), "\"a b\"");
    assert_eq!(quoted("say \"hi\"", &['"']), "\"say \\\"hi\\\"\"");
    assert_eq!(quoted("plain", &['{']), "plain");
}

#[test]
fn statements_that_end_the_transaction_are_known() {
    assert_eq!(ends_transaction("commit").as_deref(), Some("COMMIT"));
    assert_eq!(
        ends_transaction("-- note\n/* x */ BEGIN;").as_deref(),
        Some("BEGIN")
    );
    assert_eq!(
        ends_transaction("prepare transaction 'x'").as_deref(),
        Some("PREPARE TRANSACTION")
    );
    assert_eq!(ends_transaction("PREPARE q AS SELECT 1"), None);
    assert_eq!(ends_transaction("SELECT 'commit'"), None);
    assert!(changes_rows("  update t set a = 1"));
    assert!(!changes_rows("select 1"));
}

#[test]
fn tls_is_chosen_by_where_the_server_is() {
    let fields = |host: &str, tls: &str| {
        HashMap::from([
            ("host".to_string(), host.to_string()),
            ("user".to_string(), "me".to_string()),
            ("tls".to_string(), tls.to_string()),
        ])
    };
    let tls = |h, t| Settings::from_fields(&fields(h, t)).map(|s| s.tls);
    assert_eq!(tls("localhost", "auto"), Ok(Tls::Prefer));
    assert_eq!(tls("db.example.com", "auto"), Ok(Tls::Verify));
    assert_eq!(tls("db.example.com", "require"), Ok(Tls::Require));
    assert_eq!(tls("localhost", "off"), Ok(Tls::Off));
    assert!(tls("localhost", "maybe").is_err());
    let mut f = fields("localhost", "");
    f.insert("port".into(), "99999".into());
    assert!(Settings::from_fields(&f).is_err());
}

/// Through a tunnel, TLS is about the server's own name, not the tunnel's end on this computer.
#[test]
fn a_tunnel_keeps_the_servers_name() {
    let mut f: HashMap<String, String> = [
        ("host", "127.0.0.1"),
        ("port", "50123"),
        ("user", "me"),
        (ferry_db_protocol::SSH_HOST, "db.example.com"),
        (ferry_db_protocol::SSH_PORT, "5433"),
    ]
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .into();
    let s = Settings::from_fields(&f).unwrap();
    assert_eq!((s.host.as_str(), s.port), ("db.example.com", 5433));
    assert_eq!(s.via, Some("127.0.0.1:50123".parse().unwrap()));
    assert_eq!(s.tls, Tls::Verify);
    f.remove(ferry_db_protocol::SSH_HOST);
    let s = Settings::from_fields(&f).unwrap();
    assert_eq!((s.host.as_str(), s.port), ("127.0.0.1", 50123));
    assert_eq!((s.via, s.tls), (None, Tls::Prefer));
}

#[test]
fn the_form_names_host_and_port_for_ssh_tunnels() {
    let info = Postgres.info();
    for k in ["host", "port"] {
        assert!(info.fields.iter().any(|f| f.key == k), "{k}");
    }
}

#[test]
fn table_pages_are_queried_by_key_or_offset() {
    let mut p = Plan {
        from: "\"public\".\"t\"".into(),
        key: vec!["\"a\"".into(), "\"b\"".into()],
        filter: Some("x > 1".into()),
        sort: None,
    };
    let (sql, ps) = p.page_sql(None, 0, 10);
    assert_eq!(
        sql,
        "SELECT \"a\", \"b\", * FROM \"public\".\"t\" WHERE (x > 1) ORDER BY \"a\", \"b\" LIMIT $1"
    );
    assert_eq!(ps.len(), 1);
    let after = [RawParam(Some(vec![1])), RawParam(None)];
    let (sql, ps) = p.page_sql(Some(&after), 10, 10);
    assert!(
        sql.contains("WHERE (x > 1) AND (\"a\", \"b\") > ($1, $2)"),
        "{sql}"
    );
    assert!(sql.ends_with("LIMIT $3"));
    assert_eq!(ps.len(), 3);
    p.sort = Some(Sort {
        column: "c".into(),
        desc: true,
    });
    let (sql, _) = p.page_sql(None, 20, 10);
    assert!(
        sql.ends_with("ORDER BY \"c\" DESC, \"a\", \"b\" LIMIT $1 OFFSET $2"),
        "{sql}"
    );
}

/// A database made for one test on the `FERRY_TEST_PG` server, dropped with it.
struct Scratch {
    admin: Client,
    name: String,
    settings: Settings,
}

impl Scratch {
    /// None (and the test does nothing) when `FERRY_TEST_PG` isn't set.
    fn new(setup: &str) -> Option<Scratch> {
        let conn = std::env::var("FERRY_TEST_PG").ok()?;
        let cfg = tokio_postgres::Config::from_str(&conn).expect("FERRY_TEST_PG");
        static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let name = format!(
            "ferry_test_{}_{}",
            std::process::id(),
            N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        );
        let host = match cfg.get_hosts().first() {
            Some(tokio_postgres::config::Host::Tcp(h)) => h.clone(),
            #[cfg(unix)]
            Some(tokio_postgres::config::Host::Unix(p)) => p.display().to_string(),
            None => "localhost".into(),
        };
        let settings = Settings {
            host,
            port: cfg.get_ports().first().copied().unwrap_or(5432),
            database: name.clone(),
            user: cfg.get_user().unwrap_or("postgres").to_string(),
            password: cfg
                .get_password()
                .map(|p| String::from_utf8_lossy(p).into_owned())
                .unwrap_or_default(),
            tls: Tls::Off,
            ca: None,
            via: None,
        };
        let admin = crate::runtime::block_on(async {
            let (c, conn) = cfg.connect(tokio_postgres::NoTls).await.expect("connect");
            crate::runtime::spawn(conn);
            c.batch_execute(&format!("CREATE DATABASE {name}"))
                .await
                .unwrap();
            let mut db = cfg.clone();
            db.dbname(&name);
            let (c2, conn2) = db.connect(tokio_postgres::NoTls).await.unwrap();
            crate::runtime::spawn(conn2);
            c2.batch_execute(setup).await.unwrap();
            c
        });
        Some(Scratch {
            admin,
            name,
            settings,
        })
    }

    fn session(&self) -> PgSession {
        crate::runtime::block_on(PgSession::open(self.settings.clone())).unwrap()
    }

    fn writable(&self) -> PgSession {
        crate::runtime::block_on(PgSession::open_with(self.settings.clone(), true)).unwrap()
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let sql = format!("DROP DATABASE IF EXISTS {} WITH (FORCE)", self.name);
        let _ = crate::runtime::block_on(self.admin.batch_execute(&sql));
    }
}

const SETUP: &str = "
CREATE TABLE notes (id int PRIMARY KEY, title text, body text, n numeric(10,2), at timestamptz,
                    tags text[], data bytea);
INSERT INTO notes SELECT i, CASE WHEN i % 7 = 0 THEN NULL ELSE 'note ' || i END,
    CASE WHEN i = 1 THEN repeat('é', 5000) ELSE 'b' END, i / 4.0,
    '2000-01-01 00:00:00+00'::timestamptz + i * interval '1 day', ARRAY['a', 'b c'],
    decode('00ff', 'hex')
    FROM generate_series(1, 1234) i;
CREATE TABLE tags (name text, note_id int REFERENCES notes, PRIMARY KEY (name, note_id));
INSERT INTO tags SELECT 'tag' || (i % 10), i FROM generate_series(1, 1234) i;
CREATE TABLE loose (v int);
INSERT INTO loose SELECT generate_series(1, 30);
CREATE INDEX notes_title ON notes (title);
CREATE VIEW titled AS SELECT id, title FROM notes WHERE title IS NOT NULL;
CREATE SCHEMA other;
CREATE TYPE mood AS ENUM ('sad', 'ok');
CREATE TABLE other.kinds (m mood, u uuid, j jsonb, i interval, d date, ip inet);
INSERT INTO other.kinds VALUES ('ok', '12121212-1212-1212-1212-121212121212', '{\"a\": [1, 2]}',
    '1 year 2 mons 3 days 04:05:06', '1999-12-31', '192.168.0.1');
";

fn table(schema: &str, name: &str) -> TableRef {
    TableRef {
        schema: schema.into(),
        name: name.into(),
    }
}

fn texts(rows: &[Vec<Cell>]) -> Vec<Vec<String>> {
    rows.iter()
        .map(|r| {
            r.iter()
                .map(|c| match c {
                    Cell::Null => "NULL".into(),
                    Cell::Int { v } | Cell::Float { v } | Cell::Text { v, .. } => v.clone(),
                    Cell::Bytes { len, .. } => format!("<{len} bytes>"),
                })
                .collect()
        })
        .collect()
}

#[test]
fn the_tree_and_structure() {
    let Some(db) = Scratch::new(SETUP) else {
        return;
    };
    let s = db.session();
    let schemas: Vec<String> = s.tree(&[]).unwrap().into_iter().map(|n| n.name).collect();
    assert_eq!(schemas[..2], ["other", "public"]);
    assert!(schemas.contains(&"pg_catalog".to_string()));
    let tables = s.tree(&["public".into()]).unwrap();
    let names: Vec<&str> = tables.iter().map(|n| n.name.as_str()).collect();
    assert_eq!(names, ["loose", "notes", "tags", "titled"]);
    assert_eq!(tables[3].kind, "view");
    let cols = s.tree(&["public".into(), "tags".into()]).unwrap();
    assert_eq!(cols[0].detail, "text · key");
    assert!(
        cols.iter()
            .any(|n| n.kind == "index" && n.name == "tags_pkey")
    );
    let st = s.structure(&table("public", "tags")).unwrap();
    assert_eq!(st.columns[1].pk, 2);
    assert_eq!(st.foreign[0].table, "notes");
    assert_eq!(st.foreign[0].to, ["id"]);
    assert!(
        st.create[0].contains("PRIMARY KEY (name, note_id)"),
        "{:?}",
        st.create
    );
    let st = s.structure(&table("public", "notes")).unwrap();
    assert!(st.create.iter().any(|c| c.contains("notes_title")));
    assert_eq!(st.indexes[0].origin, "pk");
    let st = s.structure(&table("public", "titled")).unwrap();
    assert_eq!(st.kind, "view");
    assert!(st.create[0].starts_with("CREATE VIEW \"public\".\"titled\" AS"));
    assert_eq!(s.count(&table("public", "notes")).unwrap(), 1234);
}

#[test]
fn tables_page_by_key_and_offset() {
    let Some(db) = Scratch::new(SETUP) else {
        return;
    };
    let s = db.session();
    // tags' key is two columns, so the next page starts past both.
    let q = Query::Table {
        table: table("public", "tags"),
        sort: None,
        filter: None,
    };
    let o = s.open(q, 500).unwrap();
    assert_eq!(o.paging.as_deref(), Some("key"));
    assert_eq!(o.columns.len(), 2);
    let mut all = texts(&o.page.rows);
    let c = o.cursor.unwrap();
    loop {
        let p = s.fetch(c, 500).unwrap();
        all.extend(texts(&p.rows));
        if p.done {
            break;
        }
    }
    assert_eq!(all.len(), 1234);
    let mut sorted = all.clone();
    sorted
        .sort_by(|a, b| (&a[0], a[1].parse::<i32>().unwrap()).cmp(&(&b[0], b[1].parse().unwrap())));
    assert_eq!(all, sorted);
    // Sorted by another column: by offset.
    let q = Query::Table {
        table: table("public", "notes"),
        sort: Some(Sort {
            column: "id".into(),
            desc: true,
        }),
        filter: Some("id <= 600".into()),
    };
    let o = s.open(q, 500).unwrap();
    assert_eq!(o.paging.as_deref(), Some("offset"));
    assert_eq!(texts(&o.page.rows)[0][0], "600");
    let p = s.fetch(o.cursor.unwrap(), 500).unwrap();
    assert_eq!(p.rows.len(), 100);
    assert!(p.done);
    // No key: by ctid.
    let q = Query::Table {
        table: table("public", "loose"),
        sort: None,
        filter: None,
    };
    let o = s.open(q, 20).unwrap();
    assert_eq!(o.paging.as_deref(), Some("key"));
    assert_eq!(o.columns.len(), 1);
    assert_eq!(s.fetch(o.cursor.unwrap(), 20).unwrap().rows.len(), 10);
    // The long body is cut, and given whole by `cell`, by its key.
    let q = Query::Table {
        table: table("public", "notes"),
        sort: None,
        filter: None,
    };
    let o = s.open(q, 10).unwrap();
    assert!(o.page.rows[0][2].is_cut());
    let f = s.cell(o.cursor.unwrap(), 0, 2).unwrap();
    assert_eq!(f.text.unwrap(), "é".repeat(5000));
    assert_eq!(texts(&o.page.rows)[0][3], "0.25");
    assert_eq!(texts(&o.page.rows)[0][4], "2000-01-02 00:00:00+00");
    assert_eq!(texts(&o.page.rows)[0][5], "{a,\"b c\"}");
    assert_eq!(texts(&o.page.rows)[0][6], "<2 bytes>");
    assert_eq!(o.page.rows[6][1], Cell::Null);
}

#[test]
fn typed_sql_pages_from_a_portal() {
    let Some(db) = Scratch::new(SETUP) else {
        return;
    };
    let s = db.session();
    let o = s
        .open(
            Query::Sql {
                sql: "SELECT id, body FROM notes ORDER BY id".into(),
                confirmed: false,
            },
            500,
        )
        .unwrap();
    let c = o.cursor.unwrap();
    assert_eq!(o.columns[0].decl.as_deref(), Some("int4"));
    assert!(o.page.rows[0][1].is_cut());
    assert_eq!(s.cell(c, 0, 1).unwrap().len, "é".repeat(5000).len());
    // A failing request while the portal is open doesn't end it.
    let e = s
        .open(
            Query::Sql {
                sql: "SELECT 1\nFROM nowhere".into(),
                confirmed: false,
            },
            10,
        )
        .unwrap_err();
    assert!(e.starts_with("Line 2: "), "{e}");
    let p = s.fetch(c, 500).unwrap();
    assert_eq!(texts(&p.rows)[0][0], "501");
    let p = s.fetch(c, 500).unwrap();
    assert_eq!(p.rows.len(), 234);
    assert!(p.done);
    // Other types.
    let o = s
        .open(
            Query::Sql {
                sql: "SELECT * FROM other.kinds".into(),
                confirmed: false,
            },
            10,
        )
        .unwrap();
    assert_eq!(
        texts(&o.page.rows)[0],
        [
            "ok",
            "12121212-1212-1212-1212-121212121212",
            "{\"a\": [1, 2]}",
            "1 year 2 mons 3 days 04:05:06",
            "1999-12-31",
            "192.168.0.1"
        ]
    );
}

#[test]
fn nothing_is_changed() {
    let Some(db) = Scratch::new(SETUP) else {
        return;
    };
    let s = db.session();
    let run = |sql: &str| {
        s.open(
            Query::Sql {
                sql: sql.into(),
                confirmed: false,
            },
            10,
        )
    };
    let e = run("INSERT INTO loose VALUES (99)").unwrap_err();
    assert_eq!(
        e,
        "This connection is read-only, so it can't change the database."
    );
    assert!(
        run("COMMIT")
            .unwrap_err()
            .starts_with("COMMIT isn't run here")
    );
    assert!(run("SELECT 1; COMMIT").is_err());
    assert!(run("SET default_transaction_read_only = off").is_ok());
    assert!(run("INSERT INTO loose VALUES (99)").is_err());
    assert_eq!(s.count(&table("public", "loose")).unwrap(), 30);
}

#[test]
fn a_long_query_is_stopped() {
    let Some(db) = Scratch::new(SETUP) else {
        return;
    };
    let s = Arc::new(db.session());
    let s2 = s.clone();
    let t = std::thread::spawn(move || {
        s2.open(
            Query::Sql {
                sql: "SELECT pg_sleep(30)".into(),
                confirmed: false,
            },
            10,
        )
    });
    std::thread::sleep(Duration::from_millis(500));
    let t0 = Instant::now();
    s.cancel();
    assert_eq!(t.join().unwrap().unwrap_err(), "Stopped.");
    assert!(t0.elapsed() < Duration::from_secs(5));
    // The session goes on.
    assert_eq!(s.count(&table("public", "loose")).unwrap(), 30);
}

/// With a server that offers TLS: "require" takes any certificate, "verify" only a trusted one,
/// such as the one in `FERRY_TEST_PG_CA` (a PEM file) when that's set.
#[test]
fn tls_modes() {
    let Some(db) = Scratch::new("") else {
        return;
    };
    let ssl: String = crate::runtime::block_on(db.admin.query_one("SHOW ssl", &[]))
        .unwrap()
        .get(0);
    let open = |tls, ca: Option<String>| {
        let mut s = db.settings.clone();
        s.tls = tls;
        s.ca = ca.map(PathBuf::from);
        crate::runtime::block_on(PgSession::open(s)).map(|_| ())
    };
    assert_eq!(open(Tls::Prefer, None), Ok(()));
    if ssl != "on" {
        let e = open(Tls::Require, None).unwrap_err();
        assert!(e.contains("doesn't offer TLS"), "{e}");
        return;
    }
    assert_eq!(open(Tls::Require, None), Ok(()));
    let e = open(Tls::Verify, None).unwrap_err();
    assert!(e.contains("isn't trusted"), "{e}");
    if let Ok(ca) = std::env::var("FERRY_TEST_PG_CA") {
        assert_eq!(open(Tls::Verify, Some(ca)), Ok(()));
    }
    let e = open(Tls::Verify, Some("/no/such/ca.pem".into())).unwrap_err();
    assert!(e.starts_with("Can't read the CA certificate"), "{e}");
}

#[test]
fn changes_are_committed_when_allowed() {
    let Some(db) = Scratch::new(SETUP) else {
        return;
    };
    let s = db.writable();
    let run = |sql: &str| {
        s.open(
            Query::Sql {
                sql: sql.into(),
                confirmed: true,
            },
            10,
        )
    };
    // An open portal doesn't stop a change, which ends it.
    let reading = run("SELECT * FROM loose").unwrap().cursor.unwrap();
    assert_eq!(
        run("INSERT INTO loose VALUES (99)").unwrap().changed,
        Some(1)
    );
    assert!(s.fetch(reading, 10).is_err());
    assert_eq!(s.count(&table("public", "loose")).unwrap(), 31);
    // A failing change is rolled back whole.
    assert!(run("INSERT INTO loose SELECT 1/0").is_err());
    assert!(
        run("COMMIT")
            .unwrap_err()
            .contains("transaction of its own")
    );
    let o = run("DELETE FROM loose WHERE v > 25 RETURNING v").unwrap();
    assert_eq!(o.page.rows.len(), 6);
    assert_eq!(s.count(&table("public", "loose")).unwrap(), 25);
    // Grid edits.
    run("DELETE FROM tags WHERE note_id = 2").unwrap();
    let o = s
        .open(
            Query::Table {
                table: table("public", "notes"),
                sort: None,
                filter: None,
            },
            10,
        )
        .unwrap();
    let c = o.cursor.unwrap();
    let edits = vec![
        Edit::Update {
            row: 0,
            set: vec![(1, Some("new".into())), (3, Some("2.5".into()))],
        },
        Edit::Delete { row: 1 },
        Edit::Insert {
            values: vec![(0, Some("5000".into())), (5, Some("{x,y}".into()))],
        },
    ];
    let dry = s.apply(c, edits.clone(), true).unwrap();
    assert_eq!(
        dry.sql[0],
        "UPDATE \"public\".\"notes\" SET \"title\" = 'new', \"n\" = '2.5' WHERE \"id\" = 1;"
    );
    assert_eq!(s.apply(c, edits, false).unwrap().changed, 3);
    let n: String = crate::runtime::block_on(async {
        let mut cfg = tokio_postgres::Config::new();
        let st = &db.settings;
        cfg.host(&st.host)
            .port(st.port)
            .user(&st.user)
            .dbname(&db.name);
        if !st.password.is_empty() {
            cfg.password(&st.password);
        }
        let (c, conn) = cfg.connect(tokio_postgres::NoTls).await.unwrap();
        crate::runtime::spawn(conn);
        c.query_one(
            "SELECT title || n || (SELECT count(*) FROM notes WHERE id = 2) || \
             (SELECT tags[2] FROM notes WHERE id = 5000) FROM notes WHERE id = 1",
            &[],
        )
        .await
        .unwrap()
        .get(0)
    });
    assert_eq!(n, "new2.500y");
    // A row that changed under it: nothing saved.
    let e = s
        .apply(
            c,
            vec![Edit::Update {
                row: 1,
                set: vec![(1, None)],
            }],
            false,
        )
        .unwrap_err();
    assert!(e.contains("isn't there any more"), "{e}");
    // ctid tables are refused.
    let o = s
        .open(
            Query::Table {
                table: table("public", "loose"),
                sort: None,
                filter: None,
            },
            10,
        )
        .unwrap();
    let e = s
        .apply(o.cursor.unwrap(), vec![Edit::Delete { row: 0 }], false)
        .unwrap_err();
    assert!(e.contains("no primary key"), "{e}");
}

#[test]
fn rows_are_exported() {
    let Some(db) = Scratch::new(SETUP) else {
        return;
    };
    let s = db.session();
    let to = std::env::temp_dir().join(format!("ferry-pg-export-{}.csv", std::process::id()));
    let n = s
        .export(
            Query::Table {
                table: table("public", "loose"),
                sort: None,
                filter: Some("v <= 3".into()),
            },
            Format::Csv,
            &to,
        )
        .unwrap();
    assert_eq!(n, 3);
    assert_eq!(
        std::fs::read_to_string(&to).unwrap(),
        "v\r\n1\r\n2\r\n3\r\n"
    );
    let _ = std::fs::remove_file(&to);
    let e = s
        .export(
            Query::Sql {
                sql: "DELETE FROM loose RETURNING v".into(),
                confirmed: false,
            },
            Format::Csv,
            &to,
        )
        .unwrap_err();
    assert!(e.contains("reads rows"), "{e}");
}
