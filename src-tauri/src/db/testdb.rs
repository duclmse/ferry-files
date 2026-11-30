//! A sample SQLite database for the database browser's tests, made afresh in a temp folder that
//! goes when the `TestDb` is dropped. It has what paging, keyset paging, cutting long values and
//! the tree need to be tested on: a rowid table and a `WITHOUT ROWID` table, NULLs, text and a
//! blob longer than the cut, a PNG to sniff, an index and a view.

use std::path::PathBuf;

use rusqlite::{params, Connection};

/// Rows in `notes`: more than two pages of 500, so paging has a middle page and a short last one.
pub(crate) const NOTES: i64 = 1234;
/// Rows in `tags`, one per note. Its key is (name, note_id) and only ten names are used, so keyset
/// paging has to go by both columns.
pub(crate) const TAGS: i64 = NOTES;
use ferry_db_protocol::CUT;
/// The note whose body is longer than `CUT`: "a" and then "é"s, so a cut at `CUT` bytes falls
/// inside a character.
pub(crate) const LONG_TEXT: i64 = 1;
/// The note whose `data` is a blob longer than `CUT`: bytes 0, 1, … 255, 0, 1, ….
pub(crate) const LONG_BLOB: i64 = 2;
/// The note whose `data` is a small PNG.
pub(crate) const PNG: i64 = 3;

pub(crate) struct TestDb {
    pub path: PathBuf,
    _dir: tempfile::TempDir,
}

/// The note's title: None for every seventh.
pub(crate) fn title(id: i64) -> Option<String> {
    (id % 7 != 0).then(|| format!("Note {id}"))
}

/// The note's score: None for every fifth.
pub(crate) fn score(id: i64) -> Option<f64> {
    (id % 5 != 0).then(|| id as f64 / 2.0)
}

pub(crate) fn long_text() -> String {
    format!("a{}", "é".repeat(3000))
}

pub(crate) fn long_blob() -> Vec<u8> {
    (0..6000).map(|i| (i % 256) as u8).collect()
}

pub(crate) fn png() -> Vec<u8> {
    let img = image::RgbaImage::from_pixel(2, 2, image::Rgba([200, 40, 40, 255]));
    let mut out = std::io::Cursor::new(Vec::new());
    img.write_to(&mut out, image::ImageFormat::Png)
        .expect("encode a PNG");
    out.into_inner()
}

/// Makes the sample database, `sample.db` in a new temp folder.
pub(crate) fn sample() -> TestDb {
    let dir = tempfile::tempdir().expect("temp folder");
    let path = dir.path().join("sample.db");
    let mut db = Connection::open(&path).expect("create the sample database");
    db.execute_batch(
        "CREATE TABLE notes (
             id INTEGER PRIMARY KEY,
             title TEXT,
             body TEXT,
             score REAL,
             data BLOB
         );
         CREATE TABLE tags (
             name TEXT NOT NULL,
             note_id INTEGER NOT NULL REFERENCES notes(id),
             PRIMARY KEY (name, note_id)
         ) WITHOUT ROWID;
         CREATE INDEX notes_by_score ON notes(score);
         CREATE VIEW titled AS SELECT id, title FROM notes WHERE title IS NOT NULL;",
    )
    .expect("make the tables");
    let tx = db.transaction().expect("begin");
    {
        let mut note = tx
            .prepare("INSERT INTO notes (id, title, body, score, data) VALUES (?1, ?2, ?3, ?4, ?5)")
            .expect("prepare");
        let mut tag = tx
            .prepare("INSERT INTO tags (name, note_id) VALUES (?1, ?2)")
            .expect("prepare");
        for id in 1..=NOTES {
            let body = match id {
                LONG_TEXT => long_text(),
                _ => format!("Body of note {id}"),
            };
            let data = match id {
                LONG_BLOB => Some(long_blob()),
                PNG => Some(png()),
                _ => None,
            };
            note.execute(params![id, title(id), body, score(id), data])
                .expect("insert a note");
            tag.execute(params![format!("t{}", id % 10), id])
                .expect("insert a tag");
        }
    }
    tx.commit().expect("commit");
    TestDb { path, _dir: dir }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::OpenFlags;

    fn one<T: rusqlite::types::FromSql>(db: &Connection, sql: &str) -> T {
        db.query_row(sql, [], |r| r.get(0)).unwrap()
    }

    #[test]
    fn the_sample_has_what_the_tests_need() {
        let t = sample();
        let db = Connection::open_with_flags(&t.path, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
        assert_eq!(one::<i64>(&db, "SELECT count(*) FROM notes"), NOTES);
        assert_eq!(one::<i64>(&db, "SELECT count(*) FROM tags"), TAGS);
        assert_eq!(
            one::<i64>(&db, "SELECT wr FROM pragma_table_list WHERE name = 'tags'"),
            1,
            "tags is WITHOUT ROWID"
        );
        assert_eq!(
            one::<i64>(&db, "SELECT wr FROM pragma_table_list WHERE name = 'notes'"),
            0
        );
        assert_eq!(one::<i64>(&db, "SELECT count(DISTINCT name) FROM tags"), 10);
        assert!(one::<i64>(&db, "SELECT count(*) FROM notes WHERE title IS NULL") > 0);
        assert!(one::<i64>(&db, "SELECT count(*) FROM notes WHERE score IS NULL") > 0);
        assert_eq!(
            one::<i64>(
                &db,
                "SELECT count(*) FROM sqlite_schema WHERE (type, name) IN \
                 (VALUES ('index', 'notes_by_score'), ('view', 'titled'))"
            ),
            2
        );

        let body: String = one(&db, "SELECT body FROM notes WHERE id = 1");
        assert!(body.len() > CUT && !body.is_char_boundary(CUT));
        let blob: Vec<u8> = one(&db, "SELECT data FROM notes WHERE id = 2");
        assert!(blob.len() > CUT);
        assert_eq!(blob, long_blob());
        let png: Vec<u8> = one(&db, "SELECT data FROM notes WHERE id = 3");
        assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));
        let head = std::fs::read(&t.path).unwrap();
        assert!(
            head.starts_with(b"SQLite format 3\0"),
            "the header the preview will look for"
        );
    }

    /// The browser's read-only guard for SQLite is SQLite's own, not only the UI's.
    #[test]
    fn a_read_only_connection_refuses_writes() {
        let t = sample();
        let db = Connection::open_with_flags(&t.path, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
        let e = db.execute("DELETE FROM notes", []).unwrap_err();
        assert_eq!(
            e.sqlite_error_code(),
            Some(rusqlite::ErrorCode::ReadOnly),
            "{e}"
        );
        assert_eq!(one::<i64>(&db, "SELECT count(*) FROM notes"), NOTES);
    }

    #[test]
    fn the_folder_goes_with_it() {
        let t = sample();
        let dir = t.path.parent().unwrap().to_path_buf();
        assert!(dir.exists());
        drop(t);
        assert!(!dir.exists());
    }
}
