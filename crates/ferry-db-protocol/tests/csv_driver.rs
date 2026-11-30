//! The example driver, run as Ferry runs a driver: its own process, spoken to over its pipes.

use ferry_db_protocol::export::Format;
use ferry_db_protocol::wire::Request;
use ferry_db_protocol::{
    Applied, Cell, Client, Edit, Full, Node, Opened, Page, Query, Sort, TableRef,
};
use std::path::Path;
use std::sync::{Arc, Mutex};

fn start(log: Arc<Mutex<Vec<String>>>) -> Client {
    let exe = Path::new(env!("CARGO_BIN_EXE_ferry-db-csv"));
    Client::spawn(exe, "CSV folder", move |l| {
        log.lock().unwrap().push(l.into())
    })
    .unwrap()
}

fn people() -> TableRef {
    TableRef {
        schema: "main".into(),
        name: "people".into(),
    }
}

#[test]
fn the_csv_driver_browses_a_folder() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("people.csv"),
        "name,age\nAn,30\n\"Bé, \"\"B\"\"\",4\nCi,12\n",
    )
    .unwrap();
    std::fs::write(dir.path().join("notes.txt"), "not a table").unwrap();
    let c = start(Arc::default());
    assert_eq!(c.info().title, "CSV folder");
    c.call::<()>(Request::Connect {
        fields: [(
            "folder".to_string(),
            dir.path().to_string_lossy().into_owned(),
        )]
        .into(),
        allow: false,
    })
    .unwrap();
    let tables: Vec<Node> = c
        .call(Request::Tree {
            at: vec!["main".into()],
        })
        .unwrap();
    assert_eq!(tables.len(), 1);
    assert_eq!(tables[0].name, "people");
    let opened: Opened = c
        .call(Request::Open {
            query: Query::Table {
                table: people(),
                sort: Some(Sort {
                    column: "age".into(),
                    desc: false,
                }),
                filter: None,
            },
            rows: 2,
        })
        .unwrap();
    assert_eq!(opened.columns[1].name, "age");
    assert_eq!(opened.page.rows[0][0], Cell::text("Bé, \"B\""));
    assert_eq!(opened.page.rows[1][1], Cell::int(12));
    let cursor = opened.cursor.unwrap();
    let rest: Page = c.call(Request::Fetch { cursor, rows: 10 }).unwrap();
    assert!(rest.done);
    assert_eq!(rest.rows[0][0], Cell::text("An"));
    let whole: Full = c
        .call(Request::Cell {
            cursor,
            row: 2,
            col: 0,
        })
        .unwrap();
    assert_eq!(whole.text.as_deref(), Some("An"));
    assert_eq!(
        c.call::<u64>(Request::Count { table: people() }).unwrap(),
        3
    );
    // It reads only, and has no SQL.
    let e = c
        .call::<Applied>(Request::Apply {
            cursor,
            edits: vec![Edit::Delete { row: 0 }],
            dry_run: true,
        })
        .unwrap_err();
    assert_eq!(e, "The CSV driver only reads.");
    let sql = Query::Sql {
        sql: "SELECT 1".into(),
        confirmed: false,
    };
    let e = c
        .call::<Opened>(Request::Open {
            query: sql,
            rows: 1,
        })
        .unwrap_err();
    assert!(e.contains("no SQL"), "{e}");
    let to = dir.path().join("out.json");
    let rows: u64 = c
        .call(Request::Export {
            query: Query::Table {
                table: people(),
                sort: None,
                filter: None,
            },
            format: Format::Json,
            to: to.to_string_lossy().into_owned(),
        })
        .unwrap();
    assert_eq!(rows, 3);
    let json: serde_json::Value = serde_json::from_slice(&std::fs::read(&to).unwrap()).unwrap();
    assert_eq!(json[0]["age"], "30");
}

#[test]
fn a_driver_that_stops_says_why() {
    let log = Arc::new(Mutex::new(vec![]));
    let c = start(log.clone());
    let e = c
        .call::<()>(Request::Connect {
            fields: [("folder".to_string(), "/no/such/folder".to_string())].into(),
            allow: false,
        })
        .unwrap_err();
    assert!(e.starts_with("There's no folder at"), "{e}");
    drop(c);
    // Its process ends when its stdin closes: nothing it said is an error.
    assert!(log.lock().unwrap().is_empty());
}
