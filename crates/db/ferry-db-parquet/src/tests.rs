use crate::file::{ParquetFile, Reading};
use crate::session::ParquetSession;
use arrow_array::builder::{Int32Builder, ListBuilder, MapBuilder, StringBuilder};
use arrow_array::*;
use ferry_db_protocol::export::Format;
use ferry_db_protocol::{Cell, Query, Session, Sort, TableRef};
use parquet::arrow::ArrowWriter;
use parquet::basic::{Compression, ZstdLevel};
use parquet::data_type::{ByteArray, ByteArrayType, FixedLenByteArray, FixedLenByteArrayType};
use parquet::file::properties::WriterProperties;
use parquet::file::writer::SerializedFileWriter;
use parquet::schema::parser::parse_message_type;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

fn write(dir: &Path, name: &str, batch: &RecordBatch, group: usize, c: Compression) -> PathBuf {
    let path = dir.join(name);
    let p = WriterProperties::builder()
        .set_max_row_group_row_count(Some(group))
        .set_compression(c)
        .build();
    let mut w = ArrowWriter::try_new(
        std::fs::File::create(&path).unwrap(),
        batch.schema(),
        Some(p),
    )
    .unwrap();
    w.write(batch).unwrap();
    w.close().unwrap();
    path
}

fn batch(columns: Vec<(&str, ArrayRef)>) -> RecordBatch {
    RecordBatch::try_from_iter_with_nullable(columns.into_iter().map(|(n, a)| (n, a, true)))
        .unwrap()
}

fn shown(c: &Cell) -> String {
    match c {
        Cell::Null => "NULL".into(),
        Cell::Int { v } | Cell::Float { v } => v.clone(),
        Cell::Text { v, .. } => format!("'{v}'"),
        Cell::Bytes { len, .. } => format!("{len} bytes"),
    }
}

fn sql(s: &dyn Session, sql: &str) -> Vec<Vec<String>> {
    let q = Query::Sql {
        sql: sql.into(),
        confirmed: false,
    };
    let o = s.open(q, 10_000).unwrap_or_else(|e| panic!("{sql}: {e}"));
    assert!(o.page.done);
    s.close_cursor(o.cursor.unwrap());
    let rows = o.page.rows.iter();
    rows.map(|r| r.iter().map(shown).collect()).collect()
}

fn one(s: &dyn Session, q: &str) -> String {
    sql(s, q)[0].join("|")
}

fn table(name: &str) -> TableRef {
    TableRef {
        schema: "main".into(),
        name: name.into(),
    }
}

/// 30,000 rows in row groups of 5,000: `n` counts up, `word` too, `x` goes round.
fn numbers(dir: &Path) -> PathBuf {
    let n = 0..30_000i64;
    let b = batch(vec![
        ("n", Arc::new(Int64Array::from_iter_values(n.clone()))),
        (
            "word",
            Arc::new(StringArray::from_iter_values(
                n.clone().map(|i| format!("w{i:05}")),
            )),
        ),
        (
            "x",
            Arc::new(Float64Array::from_iter_values(
                n.map(|i| (i % 7) as f64 / 2.),
            )),
        ),
    ]);
    write(dir, "numbers.parquet", &b, 5_000, Compression::SNAPPY)
}

#[test]
fn values_are_shown_as_what_they_are() {
    let dir = tempfile::tempdir().unwrap();
    let mut list = ListBuilder::new(Int32Builder::new());
    list.append_value([Some(1), None, Some(3)]);
    list.append_null();
    let mut map = MapBuilder::new(None, StringBuilder::new(), Int32Builder::new());
    map.keys().append_value("a\"b");
    map.values().append_value(1);
    map.append(true).unwrap();
    map.append(true).unwrap();
    let person = StructArray::try_from(vec![
        (
            "name",
            Arc::new(StringArray::from(vec![Some("Zoë"), None])) as ArrayRef,
        ),
        ("born", Arc::new(Date32Array::from(vec![Some(0), Some(1)]))),
    ])
    .unwrap();
    let b = batch(vec![
        ("yes", Arc::new(BooleanArray::from(vec![Some(true), None]))),
        ("small", Arc::new(Int8Array::from(vec![-8, 8]))),
        ("big", Arc::new(UInt64Array::from(vec![5, u64::MAX]))),
        ("single", Arc::new(Float32Array::from(vec![0.1, f32::NAN]))),
        (
            "price",
            Arc::new(
                Decimal128Array::from(vec![1230, -5])
                    .with_precision_and_scale(10, 2)
                    .unwrap(),
            ),
        ),
        (
            "long",
            Arc::new(
                Decimal128Array::from(vec![12345678901234567890123456789, 200])
                    .with_precision_and_scale(38, 2)
                    .unwrap(),
            ),
        ),
        ("day", Arc::new(Date32Array::from(vec![20_000, -1]))),
        (
            "at",
            Arc::new(TimestampMicrosecondArray::from(vec![
                1_700_000_000_500_000,
                -1,
            ])),
        ),
        (
            "utc",
            Arc::new(TimestampMillisecondArray::from(vec![0, 1]).with_timezone("UTC")),
        ),
        (
            "time",
            Arc::new(Time64MicrosecondArray::from(vec![3_723_000_000, 1])),
        ),
        (
            "raw",
            Arc::new(BinaryArray::from(vec![b"\xff\x00".as_ref(), b""])),
        ),
        ("list", Arc::new(list.finish())),
        ("map", Arc::new(map.finish())),
        ("person", Arc::new(person)),
    ]);
    for (i, c) in [
        Compression::UNCOMPRESSED,
        Compression::SNAPPY,
        Compression::GZIP(Default::default()),
        Compression::BROTLI(Default::default()),
        Compression::LZ4_RAW,
        Compression::ZSTD(ZstdLevel::default()),
    ]
    .into_iter()
    .enumerate()
    {
        let p = write(dir.path(), &format!("t{i}.parquet"), &b, 100, c);
        let s = ParquetSession::open(&p).unwrap();
        assert_eq!(
            sql(&s, &format!("SELECT * FROM t{i}")),
            [
                [
                    "1",
                    "-8",
                    "5",
                    "0.1",
                    "12.3",
                    "'123456789012345678901234567.89'",
                    "'2024-10-04'",
                    "'2023-11-14 22:13:20.5'",
                    "'1970-01-01 00:00:00'",
                    "'01:02:03'",
                    "2 bytes",
                    "'[1,null,3]'",
                    r#"'{"a\"b":1}'"#,
                    r#"'{"name":"Zoë","born":"1970-01-01"}'"#,
                ],
                [
                    "NULL",
                    "8",
                    "'18446744073709551615'",
                    "'NaN'",
                    "-0.05",
                    "2.0",
                    "'1969-12-31'",
                    "'1969-12-31 23:59:59.999999'",
                    "'1970-01-01 00:00:00.001'",
                    "'00:00:00.000001'",
                    "0 bytes",
                    "NULL",
                    "'{}'",
                    r#"'{"name":null,"born":"1970-01-02"}'"#,
                ],
            ],
        );
        let types: Vec<String> = s
            .structure(&table(&format!("t{i}")))
            .unwrap()
            .columns
            .into_iter()
            .map(|c| c.decl)
            .collect();
        assert_eq!(
            types,
            [
                "BOOLEAN",
                "INT8",
                "UINT64",
                "FLOAT",
                "DECIMAL(10,2)",
                "DECIMAL(38,2)",
                "DATE",
                "TIMESTAMP",
                "TIMESTAMP UTC",
                "TIME",
                "BYTES",
                "LIST<INT32>",
                "MAP<STRING, INT32>",
                "STRUCT<name: STRING, born: DATE>",
            ],
        );
    }
}

/// The types only Parquet's own schema says.
#[test]
fn uuids_enums_json_and_old_text() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("kinds.parquet");
    let schema = parse_message_type(
        "message m {
            required fixed_len_byte_array(16) id (UUID);
            required binary color (ENUM);
            required binary doc (JSON);
            required binary old;
        }",
    )
    .unwrap();
    let f = std::fs::File::create(&path).unwrap();
    let mut w = SerializedFileWriter::new(f, Arc::new(schema), Default::default()).unwrap();
    let mut g = w.next_row_group().unwrap();
    let mut c = g.next_column().unwrap().unwrap();
    let id: Vec<u8> = (0..16).collect();
    c.typed::<FixedLenByteArrayType>()
        .write_batch(&[FixedLenByteArray::from(id)], None, None)
        .unwrap();
    c.close().unwrap();
    for v in ["RED", r#"{"a": [1, 2]}"#, "text"] {
        let mut c = g.next_column().unwrap().unwrap();
        c.typed::<ByteArrayType>()
            .write_batch(&[ByteArray::from(v)], None, None)
            .unwrap();
        c.close().unwrap();
    }
    g.close().unwrap();
    w.close().unwrap();
    let s = ParquetSession::open(&path).unwrap();
    assert_eq!(
        one(
            &s,
            "SELECT id, color, json_extract(doc, '$.a[1]'), old, CAST(old AS TEXT) FROM kinds"
        ),
        "'00010203-0405-0607-0809-0a0b0c0d0e0f'|'RED'|2|4 bytes|'text'"
    );
    let shown: Vec<_> = s.structure(&table("kinds")).unwrap().columns;
    let shown: Vec<_> = shown
        .iter()
        .map(|c| (c.decl.as_str(), c.not_null))
        .collect();
    assert_eq!(
        shown,
        [
            ("UUID", true),
            ("ENUM", true),
            ("JSON", true),
            ("BYTES", true)
        ]
    );
}

#[test]
fn browsing_pages_sorts_and_filters() {
    let dir = tempfile::tempdir().unwrap();
    let s = ParquetSession::open(&numbers(dir.path())).unwrap();
    let t = table("numbers");
    assert_eq!(s.count(&t).unwrap(), 30_000);
    let browse = |sort: Option<(&str, bool)>, filter: Option<&str>| Query::Table {
        table: t.clone(),
        sort: sort.map(|(c, desc)| Sort {
            column: c.into(),
            desc,
        }),
        filter: filter.map(Into::into),
    };
    let o = s.open(browse(None, None), 200).unwrap();
    assert_eq!((o.page.rows.len(), o.page.done), (200, false));
    assert_eq!(o.columns[1].decl.as_deref(), Some("STRING"));
    // Across the end of a batch and of a row group.
    let p = s.fetch(o.cursor.unwrap(), 10_000).unwrap();
    assert_eq!(shown(&p.rows[9_999][1]), "'w10199'");
    let p = s.fetch(o.cursor.unwrap(), 100_000).unwrap();
    assert!(p.done);
    assert_eq!(p.rows.len(), 30_000 - 10_200);
    let o = s
        .open(browse(Some(("n", true)), Some("x = 3 -- six")), 2)
        .unwrap();
    assert_eq!(shown(&o.page.rows[0][0]), "29994");
    assert!(s.open(browse(Some(("nope", false)), None), 1).is_err());
    assert!(s.open(browse(None, Some("nope = 1")), 1).is_err());
}

/// A condition gives what reading every row gives, whichever row groups it passes over. `+n` is a
/// condition SQLite can't hand to the table.
#[test]
fn conditions_rule_out_only_what_they_can() {
    let dir = tempfile::tempdir().unwrap();
    let s = ParquetSession::open(&numbers(dir.path())).unwrap();
    for (c, values) in [
        (
            "n",
            vec![
                "4999", "5000", "-1", "12345.5", "29999", "'7'", "NULL", "9e18",
            ],
        ),
        ("word", vec!["'w05000'", "'w'", "'x'", "5", "''"]),
        ("x", vec!["0", "3", "3.0", "1.25", "'a'"]),
        (
            "rowid",
            vec![
                "0",
                "1",
                "5000",
                "5001",
                "30000",
                "30001",
                "-5",
                "9223372036854775807",
            ],
        ),
    ] {
        for v in values {
            for op in ["=", "<", "<=", ">", ">=", "IS", "IN"] {
                let v = if op == "IN" {
                    format!("({v}, {v})")
                } else {
                    v.to_string()
                };
                let ask = |c: &str| {
                    one(
                        &s,
                        &format!("SELECT count(*), min(n), max(n) FROM numbers WHERE {c} {op} {v}"),
                    )
                };
                // `+` takes the column's affinity away, so it's given back.
                let plain = match c {
                    "word" => "CAST(+word AS TEXT)",
                    "x" => "CAST(+x AS REAL)",
                    _ => &format!("CAST(+{c} AS INTEGER)"),
                };
                assert_eq!(ask(c), ask(plain), "{c} {op} {v}");
            }
        }
    }
    assert_eq!(
        one(
            &s,
            "SELECT count(*) FROM numbers WHERE word COLLATE NOCASE = 'W00007'"
        ),
        "1"
    );
    assert_eq!(
        one(&s, "SELECT n FROM numbers LIMIT 1 OFFSET 23456"),
        "23456"
    );
    assert_eq!(
        one(
            &s,
            "SELECT count(*) FROM numbers a JOIN numbers b ON a.n = b.n + 29990"
        ),
        "10"
    );
}

/// Dates past the year 9999 and NaN aren't where the least and greatest say.
#[test]
fn odd_values_are_still_found() {
    let dir = tempfile::tempdir().unwrap();
    let b = batch(vec![
        (
            "day",
            Arc::new(Date32Array::from(vec![0, 4_000_000, 1, 2])) as ArrayRef,
        ),
        (
            "x",
            Arc::new(Float64Array::from(vec![1., 2., f64::NAN, 3.])),
        ),
        ("big", Arc::new(UInt64Array::from(vec![1, u64::MAX, 2, 10]))),
    ]);
    let p = write(dir.path(), "odd.parquet", &b, 2, Compression::SNAPPY);
    let s = ParquetSession::open(&p).unwrap();
    let count = |w: &str| one(&s, &format!("SELECT count(*) FROM odd WHERE {w}"));
    assert_eq!(count("day < '1970-01-02'"), "2");
    assert_eq!(count("day >= '1970-01-02'"), "2");
    assert_eq!(count("x > 100"), "1");
    assert_eq!(count("big > 5"), "2");
    let o = s
        .open(
            Query::Table {
                table: table("odd"),
                sort: Some(Sort {
                    column: "big".into(),
                    desc: true,
                }),
                filter: None,
            },
            10,
        )
        .unwrap();
    let big: Vec<_> = o.page.rows.iter().map(|r| shown(&r[2])).collect();
    assert_eq!(big, ["'18446744073709551615'", "10", "2", "1"]);
}

#[test]
fn only_reads() {
    let dir = tempfile::tempdir().unwrap();
    let path = numbers(dir.path());
    let was = std::fs::read(&path).unwrap();
    let s = ParquetSession::open(&path).unwrap();
    let other = dir.path().join("other.db");
    for q in [
        "DELETE FROM numbers".to_string(),
        "DROP TABLE numbers".into(),
        "CREATE TABLE t(a)".into(),
        format!("ATTACH '{}' AS o", other.display()),
        format!("VACUUM INTO '{}'", other.display()),
        "PRAGMA temp_store_directory = '/'".into(),
        "".into(),
        "SELECT 1; SELECT 2".into(),
    ] {
        let q = Query::Sql {
            sql: q.clone(),
            confirmed: true,
        };
        assert!(s.open(q.clone(), 1).is_err(), "{q:?}");
    }
    assert!(s.apply(1, vec![], false).is_err());
    let q = Query::Sql {
        sql: "SELECT * FROM numbers".into(),
        confirmed: false,
    };
    assert!(s.export(q, Format::Csv, &path).is_err());
    assert!(!other.exists());
    assert_eq!(std::fs::read(&path).unwrap(), was);
}

#[test]
fn exports_whole_values_and_shows_them() {
    let dir = tempfile::tempdir().unwrap();
    let long = "é".repeat(5_000);
    let b = batch(vec![(
        "t",
        Arc::new(StringArray::from(vec![long.as_str(), "b"])) as ArrayRef,
    )]);
    let p = write(dir.path(), "long.parquet", &b, 10, Compression::SNAPPY);
    let s = ParquetSession::open(&p).unwrap();
    let q = Query::Table {
        table: table("long"),
        sort: None,
        filter: None,
    };
    let o = s.open(q.clone(), 1).unwrap();
    assert!(o.page.rows[0][0].is_cut());
    let whole = s.cell(o.cursor.unwrap(), 0, 0).unwrap();
    assert_eq!(whole.text.as_deref(), Some(long.as_str()));
    let to = dir.path().join("out.csv");
    assert_eq!(s.export(q, Format::Csv, &to).unwrap(), 2);
    assert_eq!(
        std::fs::read_to_string(to).unwrap(),
        format!("t\r\n{long}\r\nb\r\n")
    );
}

#[test]
fn tables_about_the_file() {
    let dir = tempfile::tempdir().unwrap();
    let s = ParquetSession::open(&numbers(dir.path())).unwrap();
    let names: Vec<_> = s.tree(&["main".into()]).unwrap();
    let names: Vec<_> = names.iter().map(|n| n.name.as_str()).collect();
    assert_eq!(
        names,
        [
            "numbers",
            "parquet_columns",
            "parquet_row_groups",
            "parquet_metadata"
        ]
    );
    assert_eq!(s.count(&table("parquet_row_groups")).unwrap(), 6);
    assert_eq!(
        one(
            &s,
            "SELECT first_row, row_count FROM parquet_row_groups WHERE row_group = 1"
        ),
        "5001|5000"
    );
    assert_eq!(
        one(
            &s,
            "SELECT type, compression FROM parquet_columns WHERE name = 'word'"
        ),
        "'BYTE_ARRAY'|'SNAPPY'"
    );
    assert_eq!(
        one(&s, "SELECT value FROM parquet_metadata WHERE key = 'rows'"),
        "'30000'"
    );
}

/// Names SQLite wouldn't take as they are.
#[test]
fn awkward_names() {
    let dir = tempfile::tempdir().unwrap();
    let a = |v: i64| Arc::new(Int64Array::from(vec![v])) as ArrayRef;
    let b = batch(vec![
        ("ID", a(1)),
        ("id", a(2)),
        ("a \"b\"", a(3)),
        ("select", a(4)),
        ("", a(5)),
    ]);
    for (file, table) in [
        ("sqlite_x.parquet", "t_sqlite_x"),
        ("order.parquet", "\"order\""),
        ("2024-01.parquet", "t_2024_01"),
        ("ß.parquet", "data"),
        ("parquet_columns.parquet", "t_parquet_columns"),
    ] {
        let p = write(dir.path(), file, &b, 10, Compression::SNAPPY);
        let s = ParquetSession::open(&p).unwrap();
        assert_eq!(
            one(
                &s,
                &format!("SELECT \"ID\", id_2, \"a \"\"b\"\"\", \"select\", column5 FROM {table}")
            ),
            "1|2|3|4|5"
        );
    }
}

#[test]
fn a_changed_file_is_read_again() {
    let dir = tempfile::tempdir().unwrap();
    let path = numbers(dir.path());
    let s = ParquetSession::open(&path).unwrap();
    let b = batch(vec![(
        "other",
        Arc::new(Int64Array::from(vec![1, 2])) as ArrayRef,
    )]);
    let new = write(dir.path(), "new", &b, 10, Compression::SNAPPY);
    std::fs::rename(new, &path).unwrap();
    assert_eq!(one(&s, "SELECT sum(other) FROM numbers"), "3");
}

#[test]
fn cancelling_stops_a_long_query() {
    let dir = tempfile::tempdir().unwrap();
    let s = Arc::new(ParquetSession::open(&numbers(dir.path())).unwrap());
    let s2 = s.clone();
    let t = std::thread::spawn(move || {
        s2.open(
            Query::Sql {
                sql: "SELECT count(*) FROM numbers a, numbers b, numbers c".into(),
                confirmed: false,
            },
            1,
        )
        .map(|_| ())
    });
    while !t.is_finished() {
        std::thread::sleep(std::time::Duration::from_millis(20));
        s.cancel();
    }
    assert_eq!(t.join().unwrap().unwrap_err(), "Stopped.");
    assert_eq!(one(&*s, "SELECT count(*) FROM numbers"), "30000");
}

#[test]
fn says_whats_wrong_with_a_file() {
    let dir = tempfile::tempdir().unwrap();
    let no = |bytes: &[u8]| {
        let p = dir.path().join("x.parquet");
        std::fs::write(&p, bytes).unwrap();
        ParquetSession::open(&p).err().unwrap()
    };
    assert!(no(b"").contains("isn't a Parquet file"));
    assert!(no(b"hello there").contains("isn't a Parquet file"));
    assert!(no(b"PARE\0\0\0\0PARE").contains("encrypted"));
    assert!(no(b"PAR1\xff\xff\xff\x7fPAR1").contains("can't be read"));
    assert!(ParquetSession::open(&dir.path().join("none")).is_err());
}

/// Damaged anywhere, a file gives values or an error: it never ends the driver.
#[test]
fn damage_is_an_error() {
    let dir = tempfile::tempdir().unwrap();
    let whole = std::fs::read(numbers(dir.path())).unwrap();
    let stop = AtomicBool::new(false);
    let path = dir.path().join("bad.parquet");
    // The footer in every byte, as it's read whole, and the pages here and there.
    let footer = whole.len()
        - 8
        - u32::from_le_bytes(whole[whole.len() - 8..][..4].try_into().unwrap()) as usize;
    let at = (0..footer)
        .step_by(footer / 150)
        .chain((footer..whole.len() - 4).step_by(7));
    let (mut read, mut refused) = (0, 0);
    for i in at {
        let mut b = whole.clone();
        b[i] ^= 1 << (i % 8);
        std::fs::write(&path, &b).unwrap();
        let Ok(f) = ParquetFile::open(&path) else {
            refused += 1;
            continue;
        };
        for c in 0..f.columns.len() {
            f.bounds(c);
            for g in 0..f.starts.len() - 1 {
                let mut r = Reading::default();
                match r.at(&f, (c, g, 0), &stop) {
                    Ok((a, at)) => {
                        crate::value::value(a, at, f.columns[c].how);
                        read += 1;
                    }
                    Err(_) => refused += 1,
                }
            }
        }
    }
    assert!(read > 0 && refused > 0);
}
