//! File indexes as databases: fsd's (`index.fsid`) and Everything file lists (`.efu`), read with
//! SQL (docs/file-indexes.md).
//!
//! The file is unpacked once into a temporary file ([`index`]), and SQLite reads the ranges a
//! query needs of it, as a virtual table ([`table`]). SQLite never sees the file itself, and
//! refuses every statement that doesn't just read. Only a list opened for changes takes them, to
//! its `files` ([`editing`]): an index is fsd's record of the disk, which a running fsd saves over.
//! The running fsd's index is the same table read through fsd's IPC instead ([`live`]).

mod delimited;
mod editing;
mod from;
mod index;
#[cfg(feature = "fsd")]
mod live;
#[cfg(test)]
mod real_index;
mod session;
mod table;

use ferry_core::db::{Driver, DriverInfo, Field, Opts, Result, Session};
use ferry_core::device::Device;
pub use index::convert::to_fsid;
pub use index::tree::{Opened, Rest, Row, Tree};
pub use session::FsidSession;
use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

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

    fn read_only(&self) -> bool {
        true
    }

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

    fn connect(&self, fields: &HashMap<String, String>, opts: Opts) -> Result<Box<dyn Session>> {
        let path = fields
            .get("path")
            .filter(|p| !p.trim().is_empty())
            .ok_or("Choose a file list (.efu).")?;
        let s = match opts.dev.filter(|_| opts.allow) {
            Some(dev) => open_for_changes(dev, path)?,
            None => open(&ferry_core::platform::native(path))?,
        };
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

    fn read_only(&self) -> bool {
        true
    }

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

    fn read_only(&self) -> bool {
        true
    }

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

/// Opens the file list at app path `path` of the computer, `dev`, for changes to its rows. An
/// index opens to be read, whatever its name. Slow.
pub fn open_for_changes(dev: Arc<Device>, path: &str) -> Result<FsidSession> {
    let (file, index) = editing::ListFile::open(dev, path)?;
    Ok(if index.is_list() {
        FsidSession::editable(file, index)
    } else {
        FsidSession::new(index)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{DbView, find_driver, opens};
    use ferry_core::db::{Query, TableRef};
    use gpui::{AppContext, TestAppContext};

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

    /// As a double click on it does, then allowing changes.
    #[gpui::test]
    fn a_file_list_opens_in_a_pane(cx: &mut TestAppContext) {
        assert!(opens("index.fsid") && opens("Old drive.EFU") && opens("a.sqlite"));
        assert!(!opens("efu") && !opens("a.txt"));
        let dir = tempfile::tempdir().unwrap();
        let path = list(dir.path());
        let mac = Arc::new(Device::new(Box::new(ferry_core::local::Local)));
        let view = cx.new(|cx| DbView::new(mac.clone(), mac, path, true, cx));
        cx.run_until_parked();
        let check = |allow: bool, cx: &mut TestAppContext| {
            view.read_with(cx, |v, _| {
                assert!(v.note.is_none(), "{:?}", v.note);
                assert_eq!(v.driver, "efu");
                assert_eq!(v.tables.len(), 3);
                assert_eq!(v.allow, allow);
                let files = TableRef {
                    schema: "main".into(),
                    name: "files".into(),
                };
                assert!(v.session().unwrap().count(&files).unwrap() >= 1);
            })
        };
        check(false, cx);
        view.update(cx, |v, cx| v.connect(true, cx));
        cx.run_until_parked();
        check(true, cx);
        // A new row needs a name, so it's typed.
        view.update(cx, |v, cx| v.add_row(cx));
        view.read_with(cx, |v, cx| {
            assert!(v.sql.read(cx).text().starts_with("INSERT INTO files"))
        });
    }

    /// A copy taken out of an archive, or what only reads, isn't opened for changes.
    #[test]
    fn only_a_list_on_the_disk_allows_changes() {
        let dir = tempfile::tempdir().unwrap();
        let efu = list(dir.path());
        let zip = dir.path().join("a.zip");
        let mut z = ferry_zip::Writer::new(std::fs::File::create(&zip).unwrap()).unwrap();
        z.start("l.efu", ferry_zip::How::default()).unwrap();
        let text = std::fs::read(ferry_core::platform::native(&efu)).unwrap();
        std::io::Write::write_all(&mut z, &text).unwrap();
        z.finish().unwrap();
        let fsid = dir.path().join("index.fsid");
        std::fs::write(&fsid, index::tests::sample_file()).unwrap();
        let dev = Arc::new(Device::new(Box::new(ferry_core::local::Local)));
        let allowed = |driver: &str, path: String, allow| {
            let d = find_driver(driver).unwrap();
            let fields = [("path".to_string(), path)].into();
            ferry_core::db::connect(&*d, fields, dev.clone(), true, None, allow, None)
                .unwrap()
                .1
        };
        assert!(allowed("efu", efu.clone(), true));
        assert!(!allowed("efu", efu, false));
        let app = ferry_core::platform::app_path;
        assert!(!allowed("efu", format!("{}!/l.efu", app(&zip)), true));
        assert!(!allowed("fsid", app(&fsid), true));
    }
}
