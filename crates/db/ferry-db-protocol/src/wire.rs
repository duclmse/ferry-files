//! What goes over the pipes: protobuf messages from `proto/driver.proto`, each framed by its
//! length (a varint), after a one-line greeting.
//!
//! Ferry first writes `ferry-db 2\n`, and the driver answers with the same line and its own
//! version: when the two differ, nothing more is sent and Ferry says which side to update. Then
//! Ferry writes [`pb::Call`]s and the driver one [`pb::Reply`] for each, with the call's id, in
//! whatever order its calls finish. The first call is `hello`; `cancel` comes while other calls
//! are running and stops them, and its reply isn't waited for.
//!
//! Drivers and Ferry use the crate's own types ([`Request`], [`Cell`], [`Opened`]...); this
//! module turns them into the messages and back.

use crate::export::Format;
use crate::{
    Applied, Cell, Column, ColumnInfo, DriverInfo, Edit, Field, ForeignKey, Full, IndexInfo, Node,
    Opened, Page, Query, Sort, Structure, TableRef,
};
use prost::Message;
use std::collections::HashMap;
use std::io::{self, BufRead, Read, Write};

/// The messages, as prost makes them from `proto/driver.proto`.
#[allow(clippy::all)]
pub mod pb {
    include!(concat!(env!("OUT_DIR"), "/ferry.db.rs"));
}

/// A call, one for each of `Session`'s, and two more: `hello` first, which gives the driver's
/// form, and `connect`, which opens the one session a driver's process serves.
#[derive(Clone, Debug, PartialEq)]
pub enum Request {
    Hello,
    Connect {
        fields: HashMap<String, String>,
        /// Changes are allowed; otherwise the driver makes sure none can be made.
        allow: bool,
    },
    Tree {
        at: Vec<String>,
    },
    Structure {
        table: TableRef,
    },
    Count {
        table: TableRef,
    },
    Open {
        query: Query,
        rows: usize,
    },
    Fetch {
        cursor: u32,
        rows: usize,
    },
    CloseCursor {
        cursor: u32,
    },
    Cell {
        cursor: u32,
        row: u64,
        col: usize,
    },
    Apply {
        cursor: u32,
        edits: Vec<Edit>,
        dry_run: bool,
    },
    /// Writes every row of `query` to the file `to` (a path on the computer, as it writes them).
    Export {
        query: Query,
        format: Format,
        to: String,
    },
    Cancel,
}

/// The line each side writes first.
pub fn greeting(version: u32) -> String {
    format!("ferry-db {version}\n")
}

/// The version a greeting line says, or None when it isn't one.
pub fn greeted(line: &[u8]) -> Option<u32> {
    std::str::from_utf8(line)
        .ok()?
        .trim()
        .strip_prefix("ferry-db ")?
        .parse()
        .ok()
}

/// Reads a line of at most a few hundred bytes: the greeting.
pub fn read_line(r: &mut impl BufRead) -> io::Result<Vec<u8>> {
    let mut line = Vec::new();
    r.take(512).read_until(b'\n', &mut line)?;
    Ok(line)
}

/// The most one frame may hold. More is the other side's mistake, not a message.
const FRAME_MAX: u64 = 1 << 30;

/// Writes a message with its length before it.
pub fn write_frame(w: &mut (impl Write + ?Sized), m: &impl Message) -> io::Result<()> {
    w.write_all(&m.encode_length_delimited_to_vec())?;
    w.flush()
}

/// Reads one frame's bytes; None when the pipe closed before one began.
pub fn read_frame(r: &mut impl Read) -> io::Result<Option<Vec<u8>>> {
    let mut len = 0u64;
    for i in 0..10 {
        let mut b = [0u8];
        if r.read(&mut b)? == 0 {
            return match i {
                0 => Ok(None),
                _ => Err(io::ErrorKind::UnexpectedEof.into()),
            };
        }
        len |= u64::from(b[0] & 0x7f) << (7 * i);
        if b[0] & 0x80 == 0 {
            if len > FRAME_MAX {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "a message longer than 1 GB",
                ));
            }
            // Read as it comes rather than all allocated at once, should the length be wrong.
            let mut buf = Vec::new();
            r.take(len).read_to_end(&mut buf)?;
            if buf.len() as u64 != len {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            return Ok(Some(buf));
        }
    }
    Err(io::Error::new(
        io::ErrorKind::InvalidData,
        "a frame's length isn't a varint",
    ))
}

/// What to say when Ferry and a driver speak different versions: which one to update.
pub fn mismatch(title: &str, ferry: u32, driver: u32) -> String {
    let older = if driver < ferry {
        format!("Update the driver “{title}”")
    } else {
        "Update Ferry".to_string()
    };
    format!(
        "Ferry speaks version {ferry} of the database driver protocol, and “{title}” speaks \
         version {driver}. {older}, so the two match."
    )
}

/// What a call gives back: each turns into its reply and back.
pub trait Answer: Sized {
    fn into_res(self) -> pb::reply::Res;
    /// None when the reply is another call's kind.
    fn from_res(res: pb::reply::Res) -> Option<Self>;
}

macro_rules! answers {
    ($($t:ty => $v:ident),* $(,)?) => {$(
        impl Answer for $t {
            fn into_res(self) -> pb::reply::Res {
                pb::reply::Res::$v(self.into())
            }
            fn from_res(res: pb::reply::Res) -> Option<Self> {
                match res {
                    pb::reply::Res::$v(v) => Some(v.into()),
                    _ => None,
                }
            }
        }
    )*};
}

answers! {
    DriverInfo => Hello,
    Structure => Structure,
    Opened => Opened,
    Page => Page,
    Full => Full,
    Applied => Applied,
}

impl Answer for () {
    fn into_res(self) -> pb::reply::Res {
        pb::reply::Res::Done(pb::Empty {})
    }
    fn from_res(res: pb::reply::Res) -> Option<()> {
        matches!(res, pb::reply::Res::Done(_)).then_some(())
    }
}

impl Answer for u64 {
    fn into_res(self) -> pb::reply::Res {
        pb::reply::Res::Rows(self)
    }
    fn from_res(res: pb::reply::Res) -> Option<u64> {
        match res {
            pb::reply::Res::Rows(n) => Some(n),
            _ => None,
        }
    }
}

impl Answer for Vec<Node> {
    fn into_res(self) -> pb::reply::Res {
        pb::reply::Res::Nodes(pb::Nodes {
            nodes: self.into_iter().map(Into::into).collect(),
        })
    }
    fn from_res(res: pb::reply::Res) -> Option<Vec<Node>> {
        match res {
            pb::reply::Res::Nodes(n) => Some(n.nodes.into_iter().map(Into::into).collect()),
            _ => None,
        }
    }
}

/// A reply's message.
pub fn reply(id: u64, r: crate::Result<pb::reply::Res>) -> pb::Reply {
    pb::Reply {
        id,
        res: Some(r.unwrap_or_else(pb::reply::Res::Err)),
    }
}

impl From<Request> for pb::call::Req {
    fn from(r: Request) -> pb::call::Req {
        use pb::call::Req as R;
        match r {
            Request::Hello => R::Hello(pb::Empty {}),
            Request::Connect { fields, allow } => R::Connect(pb::Connect { fields, allow }),
            Request::Tree { at } => R::Tree(pb::Path { at }),
            Request::Structure { table } => R::Structure(table.into()),
            Request::Count { table } => R::Count(table.into()),
            Request::Open { query, rows } => R::Open(pb::Open {
                query: Some(query.into()),
                rows: count(rows),
            }),
            Request::Fetch { cursor, rows } => R::Fetch(pb::Fetch {
                cursor,
                rows: count(rows),
            }),
            Request::CloseCursor { cursor } => R::CloseCursor(cursor),
            Request::Cell { cursor, row, col } => R::Cell(pb::CellAt {
                cursor,
                row,
                col: count(col),
            }),
            Request::Apply {
                cursor,
                edits,
                dry_run,
            } => R::Apply(pb::Apply {
                cursor,
                edits: edits.into_iter().map(Into::into).collect(),
                dry_run,
            }),
            Request::Export { query, format, to } => R::Export(pb::Export {
                query: Some(query.into()),
                format: pb::Format::from(format).into(),
                to,
            }),
            Request::Cancel => R::Cancel(pb::Empty {}),
        }
    }
}

fn count(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

/// Why a request can't be read: the serving loop says it's the request.
fn missing(what: &str) -> String {
    format!("it has no {what}")
}

impl TryFrom<pb::call::Req> for Request {
    type Error = String;

    fn try_from(r: pb::call::Req) -> crate::Result<Request> {
        use pb::call::Req as R;
        let query = |q: Option<pb::Query>| q.ok_or_else(|| missing("query"))?.try_into();
        Ok(match r {
            R::Hello(_) => Request::Hello,
            R::Connect(c) => Request::Connect {
                fields: c.fields,
                allow: c.allow,
            },
            R::Tree(p) => Request::Tree { at: p.at },
            R::Structure(t) => Request::Structure { table: t.into() },
            R::Count(t) => Request::Count { table: t.into() },
            R::Open(o) => Request::Open {
                query: query(o.query)?,
                rows: o.rows as usize,
            },
            R::Fetch(f) => Request::Fetch {
                cursor: f.cursor,
                rows: f.rows as usize,
            },
            R::CloseCursor(cursor) => Request::CloseCursor { cursor },
            R::Cell(c) => Request::Cell {
                cursor: c.cursor,
                row: c.row,
                col: c.col as usize,
            },
            R::Apply(a) => Request::Apply {
                cursor: a.cursor,
                edits: a
                    .edits
                    .into_iter()
                    .map(TryInto::try_into)
                    .collect::<crate::Result<_>>()?,
                dry_run: a.dry_run,
            },
            R::Export(e) => Request::Export {
                format: e.format().into(),
                query: query(e.query)?,
                to: e.to,
            },
            R::Cancel(_) => Request::Cancel,
        })
    }
}

impl From<Format> for pb::Format {
    fn from(f: Format) -> pb::Format {
        match f {
            Format::Csv => pb::Format::Csv,
            Format::Json => pb::Format::Json,
            Format::Sql => pb::Format::Sql,
        }
    }
}

impl From<pb::Format> for Format {
    fn from(f: pb::Format) -> Format {
        match f {
            pb::Format::Csv => Format::Csv,
            pb::Format::Json => Format::Json,
            pb::Format::Sql => Format::Sql,
        }
    }
}

impl From<DriverInfo> for pb::DriverInfo {
    fn from(i: DriverInfo) -> pb::DriverInfo {
        pb::DriverInfo {
            name: i.name,
            title: i.title,
            fields: i
                .fields
                .into_iter()
                .map(|f| pb::Field {
                    key: f.key,
                    label: f.label,
                    kind: f.kind,
                    default: f.default,
                    choices: f
                        .choices
                        .into_iter()
                        .map(|(value, label)| pb::Choice { value, label })
                        .collect(),
                })
                .collect(),
        }
    }
}

impl From<pb::DriverInfo> for DriverInfo {
    fn from(i: pb::DriverInfo) -> DriverInfo {
        DriverInfo {
            name: i.name,
            title: i.title,
            fields: i
                .fields
                .into_iter()
                .map(|f| Field {
                    key: f.key,
                    label: f.label,
                    kind: f.kind,
                    default: f.default,
                    choices: f.choices.into_iter().map(|c| (c.value, c.label)).collect(),
                })
                .collect(),
        }
    }
}

impl From<Node> for pb::Node {
    fn from(n: Node) -> pb::Node {
        pb::Node {
            name: n.name,
            kind: n.kind,
            detail: n.detail,
            leaf: n.leaf,
        }
    }
}

impl From<pb::Node> for Node {
    fn from(n: pb::Node) -> Node {
        Node {
            name: n.name,
            kind: n.kind,
            detail: n.detail,
            leaf: n.leaf,
        }
    }
}

impl From<TableRef> for pb::TableRef {
    fn from(t: TableRef) -> pb::TableRef {
        pb::TableRef {
            schema: t.schema,
            name: t.name,
        }
    }
}

impl From<pb::TableRef> for TableRef {
    fn from(t: pb::TableRef) -> TableRef {
        TableRef {
            schema: t.schema,
            name: t.name,
        }
    }
}

impl From<Structure> for pb::Structure {
    fn from(s: Structure) -> pb::Structure {
        pb::Structure {
            kind: s.kind,
            columns: s
                .columns
                .into_iter()
                .map(|c| pb::ColumnInfo {
                    name: c.name,
                    decl: c.decl,
                    not_null: c.not_null,
                    default: c.default,
                    pk: c.pk,
                })
                .collect(),
            indexes: s
                .indexes
                .into_iter()
                .map(|i| pb::IndexInfo {
                    name: i.name,
                    unique: i.unique,
                    columns: i.columns,
                    origin: i.origin,
                })
                .collect(),
            foreign: s
                .foreign
                .into_iter()
                .map(|f| pb::ForeignKey {
                    from: f.from,
                    table: f.table,
                    to: f.to,
                })
                .collect(),
            create: s.create,
            rowid: s.rowid,
        }
    }
}

impl From<pb::Structure> for Structure {
    fn from(s: pb::Structure) -> Structure {
        Structure {
            kind: s.kind,
            columns: s
                .columns
                .into_iter()
                .map(|c| ColumnInfo {
                    name: c.name,
                    decl: c.decl,
                    not_null: c.not_null,
                    default: c.default,
                    pk: c.pk,
                })
                .collect(),
            indexes: s
                .indexes
                .into_iter()
                .map(|i| IndexInfo {
                    name: i.name,
                    unique: i.unique,
                    columns: i.columns,
                    origin: i.origin,
                })
                .collect(),
            foreign: s
                .foreign
                .into_iter()
                .map(|f| ForeignKey {
                    from: f.from,
                    table: f.table,
                    to: f.to,
                })
                .collect(),
            create: s.create,
            rowid: s.rowid,
        }
    }
}

impl From<Query> for pb::Query {
    fn from(q: Query) -> pb::Query {
        pb::Query {
            q: Some(match q {
                Query::Sql { sql, confirmed } => pb::query::Q::Sql(pb::Sql { sql, confirmed }),
                Query::Table {
                    table,
                    sort,
                    filter,
                } => pb::query::Q::Table(pb::TableQuery {
                    table: Some(table.into()),
                    sort: sort.map(|s| pb::Sort {
                        column: s.column,
                        desc: s.desc,
                    }),
                    filter,
                }),
            }),
        }
    }
}

impl TryFrom<pb::Query> for Query {
    type Error = String;

    fn try_from(q: pb::Query) -> crate::Result<Query> {
        Ok(match q.q.ok_or_else(|| missing("query"))? {
            pb::query::Q::Sql(s) => Query::Sql {
                sql: s.sql,
                confirmed: s.confirmed,
            },
            pb::query::Q::Table(t) => Query::Table {
                table: t.table.ok_or_else(|| missing("table"))?.into(),
                sort: t.sort.map(|s| Sort {
                    column: s.column,
                    desc: s.desc,
                }),
                filter: t.filter,
            },
        })
    }
}

fn values(v: Vec<(usize, Option<String>)>) -> Vec<pb::Value> {
    v.into_iter()
        .map(|(col, text)| pb::Value {
            col: count(col),
            text,
        })
        .collect()
}

fn unvalues(v: Vec<pb::Value>) -> Vec<(usize, Option<String>)> {
    v.into_iter().map(|v| (v.col as usize, v.text)).collect()
}

impl From<Edit> for pb::Edit {
    fn from(e: Edit) -> pb::Edit {
        pb::Edit {
            op: Some(match e {
                Edit::Update { row, set } => pb::edit::Op::Update(pb::Values {
                    row,
                    values: values(set),
                }),
                Edit::Insert { values: v } => pb::edit::Op::Insert(pb::Values {
                    row: 0,
                    values: values(v),
                }),
                Edit::Delete { row } => pb::edit::Op::Delete(row),
            }),
        }
    }
}

impl TryFrom<pb::Edit> for Edit {
    type Error = String;

    fn try_from(e: pb::Edit) -> crate::Result<Edit> {
        Ok(match e.op.ok_or_else(|| missing("edit"))? {
            pb::edit::Op::Update(v) => Edit::Update {
                row: v.row,
                set: unvalues(v.values),
            },
            pb::edit::Op::Insert(v) => Edit::Insert {
                values: unvalues(v.values),
            },
            pb::edit::Op::Delete(row) => Edit::Delete { row },
        })
    }
}

impl From<Applied> for pb::Applied {
    fn from(a: Applied) -> pb::Applied {
        pb::Applied {
            sql: a.sql,
            changed: a.changed,
            backup: a.backup,
        }
    }
}

impl From<pb::Applied> for Applied {
    fn from(a: pb::Applied) -> Applied {
        Applied {
            sql: a.sql,
            changed: a.changed,
            backup: a.backup,
        }
    }
}

fn some_text(s: String) -> Option<String> {
    (!s.is_empty()).then_some(s)
}

impl From<Cell> for pb::Cell {
    fn from(c: Cell) -> pb::Cell {
        use pb::cell::V;
        pb::Cell {
            v: match c {
                Cell::Null => None,
                // Only when it reads back the same: "+5" or "007" stay as the database wrote them.
                Cell::Int { v } => Some(match v.parse::<i64>() {
                    Ok(n) if n.to_string() == v => V::Int(n),
                    _ => V::BigInt(v),
                }),
                Cell::Float { v } => Some(V::Float(v)),
                Cell::Text { v, len } => Some(V::Text(pb::Text {
                    v,
                    len: len.unwrap_or(0) as u64,
                })),
                Cell::Bytes { len, mime } => Some(V::Bytes(pb::Bytes {
                    len: len as u64,
                    mime: mime.unwrap_or_default(),
                })),
            },
        }
    }
}

impl From<pb::Cell> for Cell {
    fn from(c: pb::Cell) -> Cell {
        use pb::cell::V;
        match c.v {
            None => Cell::Null,
            Some(V::Int(n)) => Cell::Int { v: n.to_string() },
            Some(V::BigInt(v)) => Cell::Int { v },
            Some(V::Float(v)) => Cell::Float { v },
            Some(V::Text(t)) => Cell::Text {
                v: t.v,
                len: (t.len > 0).then_some(t.len as usize),
            },
            Some(V::Bytes(b)) => Cell::Bytes {
                len: b.len as usize,
                mime: some_text(b.mime),
            },
        }
    }
}

impl From<Page> for pb::Page {
    fn from(p: Page) -> pb::Page {
        pb::Page {
            rows: p
                .rows
                .into_iter()
                .map(|r| pb::Row {
                    cells: r.into_iter().map(Into::into).collect(),
                })
                .collect(),
            done: p.done,
        }
    }
}

impl From<pb::Page> for Page {
    fn from(p: pb::Page) -> Page {
        Page {
            rows: p
                .rows
                .into_iter()
                .map(|r| r.cells.into_iter().map(Into::into).collect())
                .collect(),
            done: p.done,
        }
    }
}

impl From<Opened> for pb::Opened {
    fn from(o: Opened) -> pb::Opened {
        pb::Opened {
            cursor: o.cursor,
            columns: o
                .columns
                .into_iter()
                .map(|c| pb::Column {
                    name: c.name,
                    decl: c.decl,
                })
                .collect(),
            page: Some(o.page.into()),
            changed: o.changed,
            paging: o.paging.unwrap_or_default(),
            ms: o.ms,
        }
    }
}

impl From<pb::Opened> for Opened {
    fn from(o: pb::Opened) -> Opened {
        Opened {
            cursor: o.cursor,
            columns: o
                .columns
                .into_iter()
                .map(|c| Column {
                    name: c.name,
                    decl: c.decl,
                })
                .collect(),
            page: o.page.unwrap_or_default().into(),
            changed: o.changed,
            paging: some_text(o.paging),
            ms: o.ms,
        }
    }
}

impl From<Full> for pb::Full {
    fn from(f: Full) -> pb::Full {
        use pb::full::Value;
        pb::Full {
            value: f.text.map(Value::Text).or(f.bytes.map(Value::Bytes)),
            len: f.len as u64,
            mime: f.mime.unwrap_or_default(),
            cut: f.cut,
        }
    }
}

impl From<pb::Full> for Full {
    fn from(f: pb::Full) -> Full {
        use pb::full::Value;
        let (text, bytes) = match f.value {
            Some(Value::Text(t)) => (Some(t), None),
            Some(Value::Bytes(b)) => (None, Some(b)),
            None => (None, None),
        };
        Full {
            text,
            bytes,
            len: f.len as usize,
            mime: some_text(f.mime),
            cut: f.cut,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn round<A: Into<B> + Clone, B: Into<A>>(a: A) -> A {
        a.into().into()
    }

    #[test]
    fn values_read_back_as_written() {
        let cells = vec![
            Cell::Null,
            Cell::int(-3),
            Cell::int(i64::MIN),
            // Past i64, and written otherwise than Rust would: kept as text.
            Cell::Int {
                v: "18446744073709551615".into(),
            },
            Cell::Int { v: "+5".into() },
            Cell::float(2.0),
            Cell::Float { v: "1e+20".into() },
            Cell::text("hi"),
            Cell::text(""),
            Cell::text(&"é".repeat(crate::CUT)),
            Cell::bytes(b"%PDF-1.7"),
            Cell::bytes(&[1, 2]),
        ];
        for c in cells {
            assert_eq!(round::<Cell, pb::Cell>(c.clone()), c);
        }
        for f in [
            Full::text(""),
            Full::text("whole"),
            Full::bytes(&[0, 255]),
            Full::bytes(b"\x89PNG\r\n\x1a\n"),
        ] {
            assert_eq!(round::<Full, pb::Full>(f.clone()), f);
        }
    }

    #[test]
    fn requests_read_back_as_written() {
        let table = TableRef {
            schema: "main".into(),
            name: "t".into(),
        };
        let requests = vec![
            Request::Hello,
            Request::Connect {
                fields: [("host".to_string(), "h".to_string())].into(),
                allow: true,
            },
            Request::Tree { at: vec![] },
            Request::Count {
                table: table.clone(),
            },
            Request::Open {
                query: Query::Table {
                    table: table.clone(),
                    sort: Some(Sort {
                        column: "id".into(),
                        desc: true,
                    }),
                    filter: Some(String::new()),
                },
                rows: 500,
            },
            Request::Apply {
                cursor: 2,
                edits: vec![
                    Edit::Update {
                        row: 3,
                        set: vec![(0, None), (1, Some(String::new()))],
                    },
                    Edit::Insert {
                        values: vec![(2, Some("x".into()))],
                    },
                    Edit::Delete { row: 0 },
                ],
                dry_run: true,
            },
            Request::Export {
                query: Query::Sql {
                    sql: "SELECT 1".into(),
                    confirmed: false,
                },
                format: Format::Sql,
                to: "/tmp/x.sql".into(),
            },
            Request::Cancel,
        ];
        for r in requests {
            let call = pb::Call {
                id: 9,
                req: Some(r.clone().into()),
            };
            let back = pb::Call::decode(&call.encode_to_vec()[..]).unwrap();
            assert_eq!(Request::try_from(back.req.unwrap()).unwrap(), r);
        }
    }

    #[test]
    fn a_page_is_small() {
        // 100 rows of an id, a short name and a NULL: what the grid's first page often is.
        let page = Page {
            rows: (0..100)
                .map(|n| vec![Cell::int(n), Cell::text("Ada Lovelace"), Cell::Null])
                .collect(),
            done: true,
        };
        let pb = pb::Page::from(page.clone()).encode_to_vec().len();
        let json = serde_json::to_vec(&page).unwrap().len();
        // About 2.6 times smaller; what remains is mostly the text itself.
        assert!(pb * 2 < json, "{pb} bytes, against {json} in JSON");
    }

    #[test]
    fn frames_read_back_and_end_cleanly() {
        let mut buf = Vec::new();
        let reply = reply(4, Ok(7u64.into_res()));
        write_frame(&mut buf, &reply).unwrap();
        write_frame(&mut buf, &pb::Reply { id: 5, res: None }).unwrap();
        let mut r = &buf[..];
        let first = read_frame(&mut r).unwrap().unwrap();
        assert_eq!(pb::Reply::decode(&first[..]).unwrap(), reply);
        assert_eq!(
            pb::Reply::decode(&read_frame(&mut r).unwrap().unwrap()[..])
                .unwrap()
                .id,
            5
        );
        assert!(read_frame(&mut r).unwrap().is_none());
        // Cut short inside a frame.
        let mut short = &buf[..3];
        assert!(read_frame(&mut short).is_err());
    }

    #[test]
    fn greetings_say_their_version() {
        assert_eq!(greeted(greeting(2).as_bytes()), Some(2));
        assert_eq!(greeted(b"ferry-db 17\r\n"), Some(17));
        assert_eq!(greeted(br#"{"id":0,"err":"x"}"#), None);
    }
}
