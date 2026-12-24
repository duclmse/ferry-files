//! Changes to an Everything file list (`.efu`). A statement or the grid stages them ([`Stage`]);
//! [`ListFile::save`] then writes the whole list once through `Device::write`, which backs it up
//! first. Only the fields changed are written anew (`fs_protocol::efu::edit`).

use crate::db::fsid::index::{Index, Reader};
use crate::db::fsid::table::{LISTED, listed, quote, utc};
use ferry_core::db::Result;
use ferry_core::device::Device;
use fs_protocol::efu::{self, Change, Entry};
use rusqlite::types::Value;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

/// A list on the computer, opened for changes.
pub struct ListFile {
    dev: Arc<Device>,
    path: String,
    /// The file's version its open index was read from; empty when that isn't known, so no
    /// change is written over it.
    version: Mutex<String>,
}

/// What a statement or the grid is to change in the list `index` was read from.
pub struct Stage {
    pub index: Arc<Index>,
    reader: Reader,
    changed: BTreeMap<usize, Option<Change>>,
    added: Vec<Entry>,
}

impl ListFile {
    /// Opens the list at app path `path` of the computer, `dev`. Slow.
    pub fn open(dev: Arc<Device>, path: &str) -> Result<(ListFile, Index)> {
        // Before it's read: a change in between is refused later rather than missed.
        let version = dev
            .version(path)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| format!("{path} isn't there any more."))?;
        let index = Index::open(&ferry_core::platform::native(path))?;
        let file = ListFile {
            dev,
            path: path.into(),
            version: Mutex::new(version),
        };
        Ok((file, index))
    }

    /// Writes what's staged and reads the list again into `current`, which must still be the
    /// index it was staged on. Returns the backup's path; None when nothing changed. Slow.
    pub fn save(&self, stage: &Stage, current: &Mutex<Arc<Index>>) -> Result<Option<String>> {
        let mut version = lock(&self.version);
        if !Arc::ptr_eq(&stage.index, &lock(current)) {
            return Err(
                "The list was changed after these rows were read. Refresh, then make the change again."
                    .into(),
            );
        }
        if stage.changed.is_empty() && stage.added.is_empty() {
            return Ok(None);
        }
        let (bytes, now) = self.dev.read(&self.path).map_err(|e| e.to_string())?;
        if now != *version {
            return Err(
                "The list was changed by another program since it was opened, so nothing was saved. Open it again, then make the change again."
                    .into(),
            );
        }
        let text = String::from_utf8(bytes).map_err(|_| "The list isn't UTF-8 text.")?;
        let new = efu::edit(&text, &stage.changed, &stage.added)?;
        if new == text {
            return Ok(None);
        }
        let wrote = self
            .dev
            .write(&self.path, new.as_bytes(), Some(&version), false)
            .map_err(|e| e.to_string())?;
        // Until it's read again, the open index isn't the file's.
        version.clear();
        let index = Index::open(&ferry_core::platform::native(&self.path)).map_err(|e| {
            format!("The change is saved, but the list couldn't be read again: {e} Open it again.")
        })?;
        *lock(current) = Arc::new(index);
        *version = wrote.version;
        let app = |b: String| ferry_core::platform::app_path(std::path::Path::new(&b));
        Ok(wrote.backup.map(app))
    }
}

pub fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Stage {
    pub fn new(index: Arc<Index>) -> Stage {
        Stage {
            index,
            reader: Reader::new(),
            changed: BTreeMap::new(),
            added: vec![],
        }
    }

    /// Entry `row`'s values, as `files` shows them.
    pub fn shown(&mut self, row: i64) -> Result<[Value; 5]> {
        let e = match u32::try_from(row) {
            Ok(i) if (i as usize) < self.index.len() => self.index.get(&mut self.reader, i)?,
            _ => None,
        }
        .ok_or("That row isn't in the list.")?;
        let path = self.index.path(&mut self.reader, &e)?;
        Ok([
            Value::Text(path),
            listed(&e, 1),
            listed(&e, 2),
            listed(&e, 3),
            listed(&e, 4),
        ])
    }

    /// Sets columns of entry `row`. A value it shows already is left as the file has it: a
    /// date's ticks, a folder's last `\`.
    pub fn update(
        &mut self,
        row: i64,
        set: impl IntoIterator<Item = (usize, Value)>,
    ) -> Result<()> {
        let shown = self.shown(row)?;
        let mut change = match self.changed.get(&(row as usize)) {
            None => Change::default(),
            Some(Some(c)) => c.clone(),
            Some(None) => return Err("That row is being deleted.".into()),
        };
        for (col, value) in set {
            let value = emptied(col, value);
            if shown.get(col) != Some(&value) {
                put(&mut change, col, &value)?;
            }
        }
        if change != Change::default() {
            self.changed.insert(row as usize, Some(change));
        }
        Ok(())
    }

    pub fn delete(&mut self, row: i64) -> Result<()> {
        self.shown(row)?;
        self.changed.insert(row as usize, None);
        Ok(())
    }

    /// Adds an entry; returns the number it will have, if nothing is deleted.
    pub fn insert(&mut self, set: impl IntoIterator<Item = (usize, Value)>) -> Result<i64> {
        let mut c = Change::default();
        for (col, value) in set {
            let value = emptied(col, value);
            if value != Value::Null {
                put(&mut c, col, &value)?;
            }
        }
        self.added.push(Entry {
            path: c.path.ok_or(NO_NAME)?,
            size: c.size.flatten(),
            mtime: c.mtime.flatten(),
            ctime: c.ctime.flatten(),
            attributes: c.attributes.flatten(),
        });
        Ok((self.index.len() + self.added.len() - 1) as i64)
    }
}

const NO_NAME: &str = "Every row of a file list needs a Filename.";

/// Empty text typed for a number or a date is no value.
fn emptied(col: usize, v: Value) -> Value {
    match v {
        Value::Text(s) if col > 0 && s.trim().is_empty() => Value::Null,
        v => v,
    }
}

/// Sets column `col` of `LISTED` in `change`.
fn put(change: &mut Change, col: usize, v: &Value) -> Result<()> {
    match col {
        0 => change.path = Some(name(v)?),
        1 => change.size = Some(number(v, "Size", i64::MAX as u64)?),
        2 => change.mtime = Some(date(v, "Date Modified")?),
        3 => change.ctime = Some(date(v, "Date Created")?),
        4 => {
            let n = number(v, "Attributes", u64::from(u32::MAX))?;
            change.attributes = Some(n.map(|n| n as u32));
        }
        _ => return Err("That column isn't there any more. Open the table again.".into()),
    }
    Ok(())
}

fn name(v: &Value) -> Result<String> {
    let s = match v {
        Value::Text(s) => s.clone(),
        Value::Integer(i) => i.to_string(),
        Value::Null => String::new(),
        _ => return Err("Filename is text.".into()),
    };
    if s.trim().is_empty() {
        return Err(NO_NAME.into());
    }
    if s.trim() != s {
        return Err(
            "A Filename can't start or end with a space: programs reading the list drop it.".into(),
        );
    }
    Ok(s)
}

fn number(v: &Value, column: &str, most: u64) -> Result<Option<u64>> {
    let n = match v {
        Value::Null => return Ok(None),
        Value::Integer(i) => u64::try_from(*i).ok(),
        // What SQL's round() gives.
        Value::Real(f) if f.fract() == 0. && (0. ..9e15).contains(f) => Some(*f as u64),
        Value::Text(s) => s.trim().parse().ok(),
        _ => None,
    };
    match n.filter(|n| *n <= most) {
        Some(n) => Ok(Some(n)),
        None => Err(format!("{column} is a whole number from 0 to {most}.")),
    }
}

/// A date as `files` shows it, in UTC; its time may be left out.
fn date(v: &Value, column: &str) -> Result<Option<i64>> {
    let secs = match v {
        Value::Null => return Ok(None),
        Value::Text(s) => {
            let s = s.trim().replacen('T', " ", 1);
            let s = s.strip_suffix('Z').unwrap_or(&s);
            ["%Y-%m-%d %H:%M:%S", "%Y-%m-%d %H:%M"]
                .iter()
                .find_map(|f| chrono::NaiveDateTime::parse_from_str(s, f).ok())
                .or_else(|| {
                    chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d")
                        .ok()?
                        .and_hms_opt(0, 0, 0)
                })
                .map(|d| d.and_utc().timestamp())
        }
        _ => None,
    };
    match secs {
        Some(s) if utc(s).is_some() && efu::unix_to_filetime(s).is_some() => Ok(Some(s)),
        Some(_) => Err(format!("{column} is a date from 1601 to 9999.")),
        None => Err(format!(
            "{column} is a date in UTC, such as 2026-12-16 03:46:33."
        )),
    }
}

/// `v` for column `col`, as SQL has it.
fn literal(col: usize, v: &Value) -> String {
    match v {
        Value::Integer(i) => i.to_string(),
        Value::Text(s)
            if matches!(col, 1 | 4) && !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()) =>
        {
            s.clone()
        }
        Value::Text(s) => format!("'{}'", s.replace('\'', "''")),
        _ => "NULL".into(),
    }
}

fn column(col: usize) -> String {
    LISTED.get(col).map(|c| quote(c.0)).unwrap_or_default()
}

/// The statement that sets `set` in the row whose Filename is `path`.
pub fn update_sql(path: &Value, set: &[(usize, Value)]) -> String {
    let set: Vec<String> = set
        .iter()
        .map(|(c, v)| format!("{} = {}", column(*c), literal(*c, &emptied(*c, v.clone()))))
        .collect();
    format!(
        "UPDATE files SET {} WHERE Filename = {}",
        set.join(", "),
        literal(0, path)
    )
}

pub fn delete_sql(path: &Value) -> String {
    format!("DELETE FROM files WHERE Filename = {}", literal(0, path))
}

pub fn insert_sql(set: &[(usize, Value)]) -> String {
    let columns: Vec<String> = set.iter().map(|(c, _)| column(*c)).collect();
    let values: Vec<String> = set
        .iter()
        .map(|(c, v)| literal(*c, &emptied(*c, v.clone())))
        .collect();
    format!(
        "INSERT INTO files ({}) VALUES ({})",
        columns.join(", "),
        values.join(", ")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_and_numbers_are_checked() {
        let text = |s: &str| Value::Text(s.into());
        for s in [
            "2023-09-24 03:33:20",
            "2023-09-24T03:33:20Z",
            " 2023-09-24 03:33:20 ",
        ] {
            assert_eq!(date(&text(s), "D"), Ok(Some(1_695_526_400)), "{s}");
        }
        assert_eq!(date(&text("1970-01-02"), "D"), Ok(Some(86_400)));
        assert_eq!(date(&text("1970-01-02 00:01"), "D"), Ok(Some(86_460)));
        for s in [
            "2023-02-30",
            "yesterday",
            "12:00",
            "1600-12-31",
            "12000-01-01",
        ] {
            assert!(date(&text(s), "D").is_err(), "{s}");
        }
        assert!(date(&Value::Integer(5), "D").is_err());
        assert_eq!(number(&Value::Real(5.), "N", 9), Ok(Some(5)));
        assert_eq!(number(&text(" 7 "), "N", 9), Ok(Some(7)));
        for v in [
            Value::Integer(-1),
            Value::Integer(10),
            Value::Real(1.5),
            text("x"),
        ] {
            assert!(number(&v, "N", 9).is_err(), "{v:?}");
        }
    }
}
