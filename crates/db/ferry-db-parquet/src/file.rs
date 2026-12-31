//! An open Parquet file: what its footer says, and its columns read a piece at a time.

use crate::value::{self, Bytes as How};
use arrow_array::{Array, ArrayRef};
use arrow_schema::DataType;
use bytes::Bytes;
use ferry_db_protocol::Result;
use parquet::arrow::arrow_reader::statistics::StatisticsConverter;
use parquet::arrow::arrow_reader::{
    ArrowReaderMetadata, ArrowReaderOptions, ParquetRecordBatchReader,
    ParquetRecordBatchReaderBuilder,
};
use parquet::arrow::{ArrowBinaryType, ArrowStringType, ProjectionMask};
use parquet::basic::{ConvertedType, LogicalType, Type as Physical};
use parquet::errors::{ParquetError, Result as ParquetResult};
use parquet::file::metadata::ParquetMetaData;
use parquet::file::reader::{ChunkReader, Length};
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::SystemTime;

/// The most columns SQLite gives a table.
const COLUMNS_MAX: usize = 2000;
/// The most rows of a column decoded at once, and about how many bytes.
const ROWS: u64 = 8192;
const BYTES: u64 = 4 << 20;

pub fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Runs what reads the file: a damaged one may panic the reader, and SQLite's callbacks can't
/// pass a panic on.
fn guarded<T>(f: impl FnOnce() -> Result<T>) -> Result<T> {
    catch_unwind(AssertUnwindSafe(f))
        .unwrap_or_else(|_| Err("The file can't be read: it seems to be damaged.".into()))
}

fn unreadable(e: impl std::fmt::Display) -> String {
    let e = e.to_string();
    let e = e.strip_prefix("Parquet error: ").unwrap_or(&e);
    format!("The file can't be read: {e}")
}

/// The file, read from several places by turns.
#[derive(Clone)]
pub struct Input {
    file: Arc<Mutex<File>>,
    len: u64,
}

impl Input {
    fn read_at(&self, at: u64, buf: &mut [u8]) -> std::io::Result<usize> {
        let mut f = lock(&self.file);
        f.seek(SeekFrom::Start(at))?;
        f.read(buf)
    }
}

pub struct From {
    input: Input,
    at: u64,
}

impl Read for From {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.input.read_at(self.at, buf)?;
        self.at += n as u64;
        Ok(n)
    }
}

impl Length for Input {
    fn len(&self) -> u64 {
        self.len
    }
}

impl ChunkReader for Input {
    type T = BufReader<From>;

    fn get_read(&self, start: u64) -> ParquetResult<Self::T> {
        Ok(BufReader::new(From {
            input: self.clone(),
            at: start,
        }))
    }

    fn get_bytes(&self, start: u64, length: usize) -> ParquetResult<Bytes> {
        // The length is the file's word: no room is made for more than it has.
        if start
            .checked_add(length as u64)
            .is_none_or(|end| end > self.len)
        {
            return Err(ParquetError::EOF("a part of it is missing".into()));
        }
        let mut b = vec![0; length];
        From {
            input: self.clone(),
            at: start,
        }
        .read_exact(&mut b)?;
        Ok(b.into())
    }
}

/// A column of the table: one of the file's, nested ones whole.
pub struct Col {
    pub name: String,
    /// Its type as shown, and as SQLite compares it.
    pub shown: String,
    pub affinity: &'static str,
    pub how: How,
    pub nullable: bool,
    /// Its values that are numbers may be text.
    pub long_numbers: bool,
    /// The one leaf of a column that isn't nested.
    leaf: Option<usize>,
}

/// The file's length and time, to know when it changed.
type Stamp = (u64, Option<SystemTime>);

fn stamp(path: &Path) -> Option<Stamp> {
    let m = std::fs::metadata(path).ok()?;
    Some((m.len(), m.modified().ok()))
}

/// A column's least and greatest value in each row group.
type Bounds = Option<Arc<(ArrayRef, ArrayRef)>>;

pub struct ParquetFile {
    path: PathBuf,
    stamp: Option<Stamp>,
    input: Input,
    arrow: ArrowReaderMetadata,
    pub table: String,
    pub columns: Vec<Col>,
    /// Columns past SQLite's most, which the table leaves out.
    pub left_out: usize,
    /// The number of rows before each row group, and before the end.
    pub starts: Vec<u64>,
    bounds: Mutex<HashMap<usize, Bounds>>,
}

impl ParquetFile {
    pub fn open(path: &Path) -> Result<ParquetFile> {
        let shown = path.display();
        let stamp = stamp(path);
        let mut file = File::open(path).map_err(|e| format!("Couldn't open {shown}: {e}"))?;
        let len = file.metadata().map_or(0, |m| m.len());
        let mut end = [0; 4];
        let marked = file
            .seek(SeekFrom::End(-4))
            .and_then(|_| file.read_exact(&mut end));
        match &end {
            b"PAR1" => {}
            b"PARE" => return Err(format!("{shown} is encrypted, which Ferry can't read.")),
            _ if marked.is_err() || &end != b"PAR1" => {
                return Err(format!(
                    "{shown} isn't a Parquet file, or its end is missing."
                ));
            }
            _ => {}
        }
        let input = Input {
            file: Arc::new(Mutex::new(file)),
            len,
        };
        // Types as Parquet has them, not the Arrow ones a writer may have kept beside them. Views,
        // so a long value repeated in a column is in memory once.
        let options = ArrowReaderOptions::new()
            .with_skip_arrow_metadata(true)
            .with_arrow_string_type(Some(ArrowStringType::Utf8View))
            .with_arrow_binary_type(Some(ArrowBinaryType::BinaryView));
        let arrow = guarded(|| ArrowReaderMetadata::load(&input, options).map_err(unreadable))?;
        let mut starts = vec![0u64];
        for g in arrow.metadata().row_groups() {
            let rows = u64::try_from(g.num_rows()).ok();
            let next = rows
                .and_then(|n| starts[starts.len() - 1].checked_add(n))
                .filter(|n| i64::try_from(*n).is_ok())
                .ok_or("The file can't be read: its number of rows is wrong.")?;
            starts.push(next);
        }
        let (columns, left_out) = columns(&arrow)?;
        Ok(ParquetFile {
            path: path.to_path_buf(),
            stamp,
            input,
            table: table_name(path),
            columns,
            left_out,
            starts,
            arrow,
            bounds: Mutex::default(),
        })
    }

    /// Whether the file on disk is another one now.
    pub fn changed(&self) -> bool {
        stamp(&self.path) != self.stamp
    }

    pub fn meta(&self) -> &ParquetMetaData {
        self.arrow.metadata()
    }

    pub fn rows(&self) -> u64 {
        self.starts.last().copied().unwrap_or(0)
    }

    /// The least and greatest value of column `c` in each row group, when the file says them and
    /// they can be trusted.
    pub fn bounds(&self, c: usize) -> Bounds {
        if let Some(b) = lock(&self.bounds).get(&c) {
            return b.clone();
        }
        let found = guarded(|| Ok(self.read_bounds(c))).ok().flatten();
        lock(&self.bounds).insert(c, found.clone());
        found
    }

    fn read_bounds(&self, c: usize) -> Bounds {
        let leaf = self.columns.get(c)?.leaf?;
        let descr = self.arrow.parquet_schema();
        // INT96's order was never defined.
        if descr.column(leaf).physical_type() == Physical::INT96 {
            return None;
        }
        let groups = self.meta().row_groups();
        // Old writers compared text's bytes as signed ones.
        let old = groups.iter().any(|g| {
            g.column(leaf)
                .statistics()
                .is_some_and(|s| s.is_min_max_deprecated())
        });
        if old && self.columns[c].affinity == "TEXT" {
            return None;
        }
        let by = StatisticsConverter::from_column_index(leaf, self.arrow.schema().field(c), descr)
            .ok()?;
        let min = by.row_group_mins(groups).ok()?;
        let max = by.row_group_maxes(groups).ok()?;
        (min.len() == groups.len() && max.len() == groups.len()).then(|| Arc::new((min, max)))
    }

    /// Starts reading column `c` at `row` of row group `g`.
    fn reader(&self, c: usize, g: usize, row: u64) -> Result<ParquetRecordBatchReader> {
        let group = self.meta().row_group(g);
        let descr = self.arrow.parquet_schema();
        let size: u64 = (0..group.num_columns())
            .filter(|l| descr.get_column_root_idx(*l) == c)
            .map(|l| u64::try_from(group.column(l).uncompressed_size()).unwrap_or(0))
            .fold(0, u64::saturating_add);
        let rows = u64::try_from(group.num_rows()).unwrap_or(0).max(1);
        let at_once = (BYTES / (size / rows).max(1)).clamp(1, ROWS);
        ParquetRecordBatchReaderBuilder::new_with_metadata(self.input.clone(), self.arrow.clone())
            .with_row_groups(vec![g])
            .with_projection(ProjectionMask::roots(descr, [c]))
            .with_batch_size(at_once as usize)
            .with_offset(usize::try_from(row).map_err(unreadable)?)
            .build()
            .map_err(unreadable)
    }
}

/// The file's columns as the table's, and how many are left out.
fn columns(arrow: &ArrowReaderMetadata) -> Result<(Vec<Col>, usize)> {
    let descr = arrow.parquet_schema();
    let fields = arrow.schema().fields();
    if fields.len() != descr.root_schema().get_fields().len() {
        return Err("The file can't be read: it has a column with nothing in it.".into());
    }
    if fields.is_empty() {
        return Err("The file has no columns.".into());
    }
    let mut leaves: HashMap<usize, Vec<usize>> = HashMap::new();
    for l in 0..descr.num_columns() {
        leaves
            .entry(descr.get_column_root_idx(l))
            .or_default()
            .push(l);
    }
    // SQLite takes no two names that differ only in their case.
    let mut taken = HashSet::new();
    let mut out = vec![];
    for (i, f) in fields.iter().take(COLUMNS_MAX).enumerate() {
        let base = match f.name().replace('\0', "") {
            n if n.is_empty() => format!("column{}", i + 1),
            n => n,
        };
        let mut name = base.clone();
        let mut n = 2;
        while !taken.insert(name.to_ascii_lowercase()) {
            name = format!("{base}_{n}");
            n += 1;
        }
        let t = f.data_type();
        let leaf = match leaves.get(&i).map(Vec::as_slice) {
            Some([l]) if !t.is_nested() => Some(*l),
            _ => None,
        };
        let how = leaf.map_or(How::Plain, |l| {
            let c = descr.column(l);
            match (c.logical_type_ref(), c.converted_type()) {
                (Some(LogicalType::Uuid), _) => How::Uuid,
                (Some(LogicalType::Enum), _) | (None, ConvertedType::ENUM) => How::Name,
                _ => How::Plain,
            }
        });
        let json = leaf.is_some_and(|l| {
            let c = descr.column(l);
            matches!(c.logical_type_ref(), Some(LogicalType::Json))
                || c.converted_type() == ConvertedType::JSON
        });
        out.push(Col {
            name,
            shown: if json {
                "JSON".into()
            } else {
                value::type_name(t, how)
            },
            affinity: value::affinity(t, how),
            how,
            nullable: f.is_nullable(),
            long_numbers: value::long_numbers(t),
            leaf: leaf.filter(|_| !matches!(t, DataType::Interval(_))),
        });
    }
    Ok((out, fields.len().saturating_sub(COLUMNS_MAX)))
}

/// The file's name without its extension, as a name SQL takes without quotes.
fn table_name(path: &Path) -> String {
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or_default();
    let name: String = stem
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    let name = name.trim_matches('_');
    let low = name.to_ascii_lowercase();
    if name.is_empty() {
        "data".into()
    } else if name.starts_with(|c: char| c.is_ascii_digit())
        // SQLite keeps these names for itself, and `parquet_` is the tables about the file.
        || low.starts_with("sqlite_")
        || low.starts_with("parquet_")
    {
        format!("t_{name}")
    } else {
        name.into()
    }
}

/// One column as a cursor reads it: only once it's asked for, and only ever forwards.
#[derive(Default)]
pub struct Reading {
    group: usize,
    /// The row of the group the batch starts at.
    start: u64,
    batch: Option<ArrayRef>,
    from: Option<ParquetRecordBatchReader>,
}

impl Reading {
    /// Column `c`'s values with `row` of row group `g` among them, and where in them it is.
    pub fn at(
        &mut self,
        file: &ParquetFile,
        (c, g, row): (usize, usize, u64),
        stop: &AtomicBool,
    ) -> Result<(&ArrayRef, usize)> {
        if self.from.is_none() || self.group != g || row < self.start {
            *self = Reading {
                group: g,
                start: row,
                batch: None,
                from: Some(guarded(|| file.reader(c, g, row))?),
            };
        }
        loop {
            let len = self.batch.as_ref().map_or(0, |b| b.len() as u64);
            if row - self.start < len {
                break;
            }
            self.start += len;
            self.batch = None;
            if stop.load(Ordering::Relaxed) {
                return Err("Stopped.".into());
            }
            let Some(from) = &mut self.from else {
                break;
            };
            let next = guarded(|| from.next().transpose().map_err(unreadable));
            match next {
                Ok(Some(b)) if b.num_columns() == 1 && b.num_rows() > 0 => {
                    self.batch = Some(b.column(0).clone());
                }
                Ok(_) => {
                    self.from = None;
                    return Err(format!(
                        "The file can't be read: column “{}” ends too soon.",
                        file.columns[c].name
                    ));
                }
                Err(e) => {
                    self.from = None;
                    return Err(e);
                }
            }
        }
        let b = self.batch.as_ref().ok_or("The file can't be read.")?;
        Ok((b, (row - self.start) as usize))
    }
}
