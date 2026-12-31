//! The built driver run as Ferry runs it: its own process, over its pipes.

use arrow_array::{ArrayRef, Int64Array, RecordBatch};
use ferry_db_protocol::wire::Request;
use ferry_db_protocol::{Client, Node, Opened, Query, TableRef};
use parquet::arrow::ArrowWriter;
use std::path::Path;
use std::sync::Arc;

#[test]
fn it_opens_a_file() {
    let exe = Path::new(env!("CARGO_BIN_EXE_ferry-db-parquet"));
    let c = Client::spawn(exe, "parquet", |l| eprintln!("driver: {l}")).unwrap();
    assert_eq!(c.info().title, "Parquet file");
    assert_eq!(c.info().fields[0].kind, "file");
    let connect = |path: &Path| {
        c.call::<()>(Request::Connect {
            fields: [("path".to_string(), path.to_string_lossy().into_owned())].into(),
            allow: true,
        })
    };
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.parquet");
    assert!(connect(&path).unwrap_err().contains("Couldn't open"));
    let n: ArrayRef = Arc::new(Int64Array::from_iter_values(0..500));
    let b = RecordBatch::try_from_iter([("n", n)]).unwrap();
    let f = std::fs::File::create(&path).unwrap();
    let mut w = ArrowWriter::try_new(f, b.schema(), None).unwrap();
    w.write(&b).unwrap();
    w.close().unwrap();
    connect(&path).unwrap();
    let t: Vec<Node> = c
        .call(Request::Tree {
            at: vec!["main".into()],
        })
        .unwrap();
    assert_eq!(t[0].name, "a");
    let o: Opened = c
        .call(Request::Open {
            query: Query::Table {
                table: TableRef {
                    schema: "main".into(),
                    name: "a".into(),
                },
                sort: None,
                filter: Some("n >= 100".into()),
            },
            rows: 200,
        })
        .unwrap();
    assert_eq!((o.page.rows.len(), o.page.done), (200, false));
}
