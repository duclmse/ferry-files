//! File indexes as databases: fsd's (`index.fsid`) and Everything file lists (`.efu`), read with
//! SQL (docs/file-indexes.md).
//!
//! The file is unpacked once into a temporary file ([`index`]), and SQLite reads the ranges a
//! query needs of it, as a virtual table ([`table`]). The file itself never changes: SQLite never
//! sees it, and refuses every statement that doesn't just read. The running fsd's index is the
//! same table read through fsd's IPC instead ([`live`]).

mod delimited;
mod from;
mod index;
#[cfg(feature = "fsd")]
mod live;
#[cfg(test)]
mod real_index;
mod session;
mod table;

use ferry_core::db::{Driver, DriverInfo, Field, Opts, Result, Session};
pub use index::convert::to_fsid;
pub use index::tree::{Row, Tree};
pub use session::FsidSession;
use std::collections::HashMap;
use std::path::Path;

/// The file kinds it opens.
pub const EXTS: &[&str] = &["fsid", "efu"];

/// The driver file `name` is opened with, of the two for [`EXTS`].
pub fn driver_for(name: &str) -> &'static str {
    match name.rsplit_once('.') {
        Some((_, x)) if x.eq_ignore_ascii_case("efu") => "efu",
        _ => "fsid",
    }
}

/// fsd's index.
pub struct Fsid;

impl Driver for Fsid {
    fn info(&self) -> DriverInfo {
        DriverInfo {
            name: "fsid".into(),
            title: "Ferry index (.fsid)".into(),
            fields: vec![Field::new("path", "File", "file", "")],
        }
    }

    /// Always read-only, whatever is asked.
    fn connect(&self, fields: &HashMap<String, String>, _: Opts) -> Result<Box<dyn Session>> {
        let path = fields
            .get("path")
            .filter(|p| !p.trim().is_empty())
            .ok_or("Choose an index (.fsid).")?;
        let s = open(&ferry_core::platform::native(path))?;
        if s.is_list() {
            return Err(
                "That's an Everything file list: pick the type Everything file list (.efu).".into(),
            );
        }
        Ok(Box::new(s))
    }
}

/// Everything's file lists.
pub struct Efu;

impl Driver for Efu {
    fn info(&self) -> DriverInfo {
        DriverInfo {
            name: "efu".into(),
            title: "Everything file list (.efu)".into(),
            fields: vec![Field::new("path", "File", "file", "")],
        }
    }

    /// Always read-only, whatever is asked.
    fn connect(&self, fields: &HashMap<String, String>, _: Opts) -> Result<Box<dyn Session>> {
        let path = fields
            .get("path")
            .filter(|p| !p.trim().is_empty())
            .ok_or("Choose a file list (.efu).")?;
        let s = open(&ferry_core::platform::native(path))?;
        if !s.is_list() {
            return Err("That's a Ferry index: pick the type Ferry index (.fsid).".into());
        }
        Ok(Box::new(s))
    }
}

/// CSV, TSV and other delimited text as a table, read where it is.
pub struct DelimitedText;

impl Driver for DelimitedText {
    fn info(&self) -> DriverInfo {
        DriverInfo {
            name: "delimited".into(),
            title: "Delimited text (.csv, .tsv)".into(),
            fields: vec![Field::new("path", "File", "file", "")],
        }
    }

    /// Always read-only, whatever is asked.
    fn connect(&self, fields: &HashMap<String, String>, _: Opts) -> Result<Box<dyn Session>> {
        let path = fields
            .get("path")
            .filter(|p| !p.trim().is_empty())
            .ok_or("Choose a CSV, TSV or other delimited text file.")?;
        Ok(Box::new(open_delimited(&ferry_core::platform::native(
            path,
        ))?))
    }
}

/// The running fsd's own index, read through its IPC as each query runs: nothing is copied.
#[cfg(feature = "fsd")]
pub struct FsdLive;

#[cfg(feature = "fsd")]
impl Driver for FsdLive {
    fn info(&self) -> DriverInfo {
        DriverInfo {
            name: "fsd_live".into(),
            title: "This computer's index (Ferry Service)".into(),
            fields: vec![],
        }
    }

    /// Always read-only, whatever is asked.
    fn connect(&self, _: &HashMap<String, String>, _: Opts) -> Result<Box<dyn Session>> {
        let s = FsidSession::live();
        // Said now rather than at the first query.
        ferry_core::fsd::rows::Rows::connect()?;
        Ok(Box::new(s))
    }
}

/// Opens CSV, TSV or other delimited text (`ferry_logic::office::is_delimited`) as a table
/// named after the file, read from the file at each query. Fast: only its first lines are read.
pub fn open_delimited(path: &Path) -> Result<FsidSession> {
    Ok(FsidSession::delimited(delimited::Delimited::open(path)?))
}

/// Opens an index or a list, which is read whole first. Slow.
pub fn open(path: &Path) -> Result<FsidSession> {
    Ok(FsidSession::new(index::Index::open(path)?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{DbView, find_driver, opens};
    use ferry_core::db::{Query, TableRef};
    use ferry_core::device::Device;
    use gpui::{AppContext, TestAppContext};
    use std::sync::Arc;

    fn list(dir: &Path) -> String {
        let f = dir.join("Old drive.EFU");
        std::fs::write(
            &f,
            "Filename,Size,Date Modified,Date Created,Attributes\r\n\"D:\\a\\b.txt\",5,,,32\r\n",
        )
        .unwrap();
        ferry_core::platform::app_path(&f)
    }

    #[test]
    fn each_type_opens_its_own_files() {
        let dir = tempfile::tempdir().unwrap();
        let efu = list(dir.path());
        let fsid = dir.path().join("index.fsid");
        std::fs::write(&fsid, index::tests::sample_file()).unwrap();
        let fsid = ferry_core::platform::app_path(&fsid);
        let connect = |driver: &str, path: &str| {
            find_driver(driver).unwrap().connect(
                &[("path".to_string(), path.to_string())].into(),
                Opts::default(),
            )
        };
        let one = |s: &dyn Session, sql: &str| {
            s.open(
                Query::Sql {
                    sql: sql.into(),
                    confirmed: true,
                },
                10,
            )
            .map(|o| o.page.rows.len())
        };
        let s = connect("efu", &efu).unwrap();
        let q = r"SELECT Size FROM files WHERE Filename = 'D:\a\b.txt'";
        assert_eq!(one(&*s, q), Ok(1));
        assert!(one(&*s, "DELETE FROM files").is_err());
        // A connection kept from when it was an extension has that name.
        for driver in ["fsid", "ferry-db-fsid"] {
            let s = connect(driver, &fsid).unwrap();
            assert_eq!(one(&*s, "SELECT size WHERE name = 'a.txt'"), Ok(1));
        }
        let why = |driver, path| connect(driver, path).err().unwrap();
        assert!(why("fsid", &efu).contains("Everything file list (.efu)"));
        assert!(why("efu", &fsid).contains("Ferry index (.fsid)"));
        assert!(Efu.connect(&HashMap::new(), Opts::default()).is_err());
        assert!(Fsid.connect(&HashMap::new(), Opts::default()).is_err());
        assert!(find_driver("sqlite").is_ok());
        assert!(find_driver("nothing").is_err());
    }

    /// As a double click on it does; asked to allow changes, it stays read-only.
    #[gpui::test]
    fn a_file_list_opens_in_a_pane(cx: &mut TestAppContext) {
        assert!(opens("index.fsid") && opens("Old drive.EFU") && opens("a.sqlite"));
        assert!(!opens("efu") && !opens("a.txt"));
        let dir = tempfile::tempdir().unwrap();
        let path = list(dir.path());
        let mac = Arc::new(Device::new(Box::new(ferry_core::local::Local)));
        let view = cx.new(|cx| DbView::new(mac.clone(), mac, path, true, cx));
        cx.run_until_parked();
        let check = |cx: &mut TestAppContext| {
            view.read_with(cx, |v, _| {
                assert!(v.note.is_none(), "{:?}", v.note);
                assert_eq!(v.driver, "efu");
                assert_eq!(v.tables.len(), 3);
                assert!(!v.allow);
                let files = TableRef {
                    schema: "main".into(),
                    name: "files".into(),
                };
                assert!(v.session().unwrap().count(&files).unwrap() >= 1);
            })
        };
        check(cx);
        view.update(cx, |v, cx| v.connect(true, cx));
        cx.run_until_parked();
        check(cx);
    }
}
