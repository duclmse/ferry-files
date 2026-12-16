//! A database driver for Ferry: fsd's file index (`index.fsid`) and Everything file
//! lists (`.efu`), read with SQL.
//!
//! Ferry starts it as `ferry-db-fsid serve` and speaks `ferry_db_protocol` with it. Put the
//! built executable in Ferry's drivers folder (Settings > Databases) and turn it on there.
//!
//! The file is unpacked once into a temporary file ([`index`]), and SQLite reads the ranges a
//! query needs of it, as a virtual table ([`table`]). The file itself never changes: SQLite never
//! sees it, and refuses every statement that doesn't just read.

mod index;
mod session;
mod table;

use ferry_db_protocol::{Driver, DriverInfo, Field, Result, Session};
use std::collections::HashMap;
use std::path::Path;

fn main() {
    if std::env::args().nth(1).as_deref() != Some("serve") {
        eprintln!("This is a database driver for Ferry. Ferry starts it as `ferry-db-fsid serve`.");
        std::process::exit(2);
    }
    if let Err(e) = ferry_db_protocol::serve(Fsid) {
        eprintln!("ferry-db-fsid: {e}");
        std::process::exit(1);
    }
}

struct Fsid;

impl Driver for Fsid {
    fn info(&self) -> DriverInfo {
        DriverInfo {
            name: "fsid".into(),
            title: "File index (.fsid, .efu)".into(),
            fields: vec![Field::new("path", "File", "file", "")],
        }
    }

    // Reads only, whatever `allow` says.
    fn connect(&self, fields: &HashMap<String, String>, _allow: bool) -> Result<Box<dyn Session>> {
        let path = fields
            .get("path")
            .filter(|p| !p.trim().is_empty())
            .ok_or("Choose an index (.fsid) or a file list (.efu).")?;
        let index = index::Index::open(Path::new(path))?;
        Ok(Box::new(session::FsidSession::new(index)))
    }
}
