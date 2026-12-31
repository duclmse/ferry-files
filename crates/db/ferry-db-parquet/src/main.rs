//! A database driver for Ferry: Apache Parquet files.
//!
//! Ferry starts it as `ferry-db-parquet serve` and speaks `ferry_db_protocol` with it. Put the
//! built executable in Ferry's drivers folder (Settings > Databases) and turn it on there.
//!
//! A file is one table, named after it, that SQLite reads through a virtual table: so it takes
//! SQLite's SELECT, and only what a query asks for is read. It's never written.

mod file;
mod session;
mod table;
#[cfg(test)]
mod tests;
mod value;

use ferry_db_protocol::{Driver, DriverInfo, Field, Result, Session};
use std::collections::HashMap;
use std::path::Path;

fn main() {
    if std::env::args().nth(1).as_deref() != Some("serve") {
        eprintln!(
            "This is a database driver for Ferry. Ferry starts it as `ferry-db-parquet serve`."
        );
        std::process::exit(2);
    }
    if let Err(e) = ferry_db_protocol::serve(Parquet) {
        eprintln!("ferry-db-parquet: {e}");
        std::process::exit(1);
    }
}

struct Parquet;

impl Driver for Parquet {
    fn info(&self) -> DriverInfo {
        DriverInfo {
            name: "parquet".into(),
            title: "Parquet file".into(),
            fields: vec![Field::new("path", "File", "file", "")],
        }
    }

    fn connect(&self, fields: &HashMap<String, String>, _allow: bool) -> Result<Box<dyn Session>> {
        let path = fields
            .get("path")
            .filter(|p| !p.trim().is_empty())
            .ok_or("Choose a Parquet file.")?;
        Ok(Box::new(session::ParquetSession::open(Path::new(path))?))
    }
}
