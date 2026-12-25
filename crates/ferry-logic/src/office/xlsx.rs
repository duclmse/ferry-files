//! A workbook's sheets, with each cell as the text Excel would show (roughly): shared strings,
//! numbers by their format, dates, booleans and the result a formula last had.

use super::scan::{Ev, Scan, attr};
use super::{Budget, PART_MAX, SHEET_MAX, Zip, rels, resolve};
use crate::books::xml::unescape;
use std::collections::HashMap;

/// Rows read from each sheet; the rest are only counted.
pub const ROWS_MAX: usize = 10_000;
/// Columns read, and cells read in all sheets together.
const COLS_MAX: usize = 1000;
const CELLS_MAX: usize = 3_000_000;
/// A cell's text is cut here.
const TEXT_MAX: usize = 4000;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Cell {
    pub text: String,
    /// Numbers, dates and times line up on the right.
    pub right: bool,
    pub kind: Kind,
    /// What's stored, where it isn't what's shown; boxed, as most cells have neither.
    pub more: Option<Box<More>>,
}

/// What a cell holds.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Kind {
    #[default]
    Text,
    Number,
    Percent,
    Date,
    Time,
    Boolean,
    Error,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Kind::Text => "Text",
            Kind::Number => "Number",
            Kind::Percent => "Percent",
            Kind::Date => "Date",
            Kind::Time => "Time",
            Kind::Boolean => "Boolean",
            Kind::Error => "Error",
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct More {
    /// The value as stored, all its digits (a number shown rounded or grouped), when that's
    /// not the text shown.
    pub value: Option<String>,
    /// The formula that gave the value, without its "=" (a shared formula's other cells don't
    /// carry it).
    pub formula: Option<String>,
}

impl Cell {
    /// The value as stored: all its digits, else the text shown.
    pub fn value(&self) -> &str {
        self.more
            .as_ref()
            .and_then(|m| m.value.as_deref())
            .unwrap_or(&self.text)
    }

    pub fn formula(&self) -> Option<&str> {
        self.more.as_ref().and_then(|m| m.formula.as_deref())
    }
}

/// A merged range: first and last row and column, from 0.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Merge {
    pub r0: usize,
    pub c0: usize,
    pub r1: usize,
    pub c1: usize,
}

#[derive(Debug, Default)]
pub struct Sheet {
    pub name: String,
    /// The first `ROWS_MAX` rows. A row holds cells up to its last one with anything in it.
    pub rows: Vec<Vec<Cell>>,
    /// Columns in all the rows.
    pub cols: usize,
    /// Column widths in characters, where the sheet gives them.
    pub widths: Vec<Option<f32>>,
    pub merges: Vec<Merge>,
    /// Rows past those read.
    pub more_rows: usize,
}

#[derive(Debug, Default)]
pub struct Workbook {
    pub sheets: Vec<Sheet>,
}

/// How a style shows a number.
#[derive(Debug, Clone, PartialEq)]
enum Fmt {
    General,
    Number { dec: usize, thousands: bool },
    Percent { dec: usize },
    Date { month_name: bool, time: bool },
    Time { seconds: bool },
    Text,
}

pub fn read(mut zip: Zip<'_>, packed: u64) -> Result<Workbook, String> {
    let mut b = Budget::new("spreadsheet", packed);
    let wb = b
        .text(&mut zip, "xl/workbook.xml", PART_MAX)?
        .ok_or("This spreadsheet can't be read; it has no sheets.")?;
    let wb_rels = b
        .text(&mut zip, "xl/_rels/workbook.xml.rels", PART_MAX)?
        .map(|x| rels(&x))
        .unwrap_or_default();
    let mut sheets: Vec<(String, String)> = vec![];
    let mut date1904 = false;
    for e in Scan::new(&wb) {
        if let Ev::Open { name, attrs, .. } = e {
            match name {
                "workbookPr" => {
                    date1904 = attr(attrs, "date1904").is_some_and(|v| v == "1" || v == "true")
                }
                "sheet" => {
                    let rid = attr(attrs, "id").unwrap_or_default();
                    let name = attr(attrs, "name").unwrap_or_default();
                    if let Some((_, t, _)) = wb_rels.iter().find(|r| r.0 == rid) {
                        sheets.push((name, resolve("xl", t)));
                    }
                }
                _ => {}
            }
        }
    }
    if sheets.is_empty() {
        return Err("This spreadsheet has no sheets to show.".into());
    }
    let strings = match b.text(&mut zip, "xl/sharedStrings.xml", SHEET_MAX)? {
        Some(x) => shared_strings(&x),
        None => vec![],
    };
    let fmts = match b.text(&mut zip, "xl/styles.xml", PART_MAX)? {
        Some(x) => styles(&x),
        None => vec![],
    };
    let mut budget = CELLS_MAX;
    let mut out = Workbook::default();
    for (name, path) in sheets {
        let Some(xml) = b.text(&mut zip, &path, SHEET_MAX)? else {
            continue;
        };
        let mut sheet = sheet(&xml, &strings, &fmts, date1904, &mut budget);
        sheet.name = name;
        out.sheets.push(sheet);
    }
    if out.sheets.is_empty() {
        return Err("This spreadsheet has no sheets to show.".into());
    }
    Ok(out)
}

/// The shared strings, in order: each `<si>`'s text, its runs joined, phonetic hints left out.
fn shared_strings(xml: &str) -> Vec<String> {
    let mut out = vec![];
    let mut cur = String::new();
    let (mut in_t, mut phonetic) = (false, 0);
    for e in Scan::new(xml) {
        match e {
            Ev::Open { name: "si", .. } => cur.clear(),
            Ev::Open {
                name: "rPh",
                empty: false,
                ..
            } => phonetic += 1,
            Ev::Open {
                name: "t",
                empty: false,
                ..
            } => in_t = true,
            Ev::Close("t") => in_t = false,
            Ev::Close("rPh") => phonetic -= 1,
            Ev::Close("si") => out.push(clip(std::mem::take(&mut cur))),
            Ev::Text(t) if in_t && phonetic == 0 => cur.push_str(&unescape(t)),
            Ev::Raw(t) if in_t && phonetic == 0 => cur.push_str(t),
            _ => {}
        }
    }
    out
}

fn clip(mut s: String) -> String {
    if s.len() > TEXT_MAX {
        let mut k = TEXT_MAX;
        while !s.is_char_boundary(k) {
            k -= 1;
        }
        s.truncate(k);
        s.push('…');
    }
    s
}

/// The format of each cell style (`s` of a cell indexes this).
fn styles(xml: &str) -> Vec<Fmt> {
    let mut custom: HashMap<u32, String> = HashMap::new();
    let mut xfs = vec![];
    let mut in_xfs = false;
    for e in Scan::new(xml) {
        match e {
            Ev::Open {
                name: "numFmt",
                attrs,
                ..
            } => {
                if let (Some(id), Some(code)) = (attr(attrs, "numFmtId"), attr(attrs, "formatCode"))
                    && let Ok(id) = id.parse()
                {
                    custom.insert(id, code);
                }
            }
            Ev::Open {
                name: "cellXfs",
                empty: false,
                ..
            } => in_xfs = true,
            Ev::Close("cellXfs") => in_xfs = false,
            Ev::Open {
                name: "xf", attrs, ..
            } if in_xfs => {
                let id: u32 = attr(attrs, "numFmtId")
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(0);
                xfs.push(match custom.get(&id) {
                    Some(code) => parse_code(code),
                    None => builtin(id),
                });
            }
            _ => {}
        }
    }
    xfs
}

fn builtin(id: u32) -> Fmt {
    match id {
        1 => Fmt::Number {
            dec: 0,
            thousands: false,
        },
        2 => Fmt::Number {
            dec: 2,
            thousands: false,
        },
        3 | 37 | 38 => Fmt::Number {
            dec: 0,
            thousands: true,
        },
        4 | 39 | 40 => Fmt::Number {
            dec: 2,
            thousands: true,
        },
        9 => Fmt::Percent { dec: 0 },
        10 => Fmt::Percent { dec: 2 },
        14..=17 => Fmt::Date {
            month_name: id != 14,
            time: false,
        },
        18..=21 | 45..=47 => Fmt::Time { seconds: id != 18 },
        22 => Fmt::Date {
            month_name: false,
            time: true,
        },
        49 => Fmt::Text,
        _ => Fmt::General,
    }
}

/// What a format code says to do with a number: its first section only, with quoted text,
/// colours and conditions taken out.
fn parse_code(code: &str) -> Fmt {
    let mut plain = String::new();
    let mut chars = code.chars().peekable();
    let mut sections = 0;
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                for q in chars.by_ref() {
                    if q == '"' {
                        break;
                    }
                }
            }
            '[' => {
                let mut inner = String::new();
                for q in chars.by_ref() {
                    if q == ']' {
                        break;
                    }
                    inner.push(q);
                }
                // [h] and [mm] are elapsed time: they count as time.
                if matches!(
                    inner.to_lowercase().as_str(),
                    "h" | "hh" | "m" | "mm" | "s" | "ss"
                ) {
                    plain.push_str(&inner);
                }
            }
            '\\' | '_' | '*' => {
                chars.next();
            }
            ';' => {
                sections += 1;
                if sections == 1 {
                    break;
                }
            }
            c => plain.push(c),
        }
    }
    let low = plain.to_lowercase();
    if low == "general" || low.is_empty() {
        return Fmt::General;
    }
    if low == "@" {
        return Fmt::Text;
    }
    let time = low.contains('h') || low.contains('s');
    let date = low.contains('y') || low.contains('d') || (low.contains('m') && !time);
    if date {
        return Fmt::Date {
            month_name: low.contains("mmm"),
            time,
        };
    }
    if time {
        return Fmt::Time {
            seconds: low.contains('s'),
        };
    }
    let dec = low.split_once('.').map_or(0, |(_, after)| {
        after
            .chars()
            .take_while(|c| matches!(c, '0' | '#' | '?'))
            .count()
    });
    if low.contains('%') {
        return Fmt::Percent { dec };
    }
    if low.contains('e') && low.contains('0') {
        return Fmt::General;
    }
    Fmt::Number {
        dec,
        thousands: low.contains(",#") || low.contains(",0") || low.contains("#,"),
    }
}

/// Column letters to a number from 0: "A" 0, "AB" 27.
fn col_of(r: &str) -> Option<usize> {
    let letters: Vec<u8> = r
        .bytes()
        .take_while(|b| b.is_ascii_alphabetic())
        .map(|b| b.to_ascii_uppercase())
        .collect();
    if letters.is_empty() || letters.len() > 3 {
        return None;
    }
    let n = letters
        .iter()
        .fold(0usize, |n, b| n * 26 + (b - b'A') as usize + 1);
    Some(n - 1)
}

/// A reference like "B7": its column and row, both from 0.
fn at(r: &str) -> Option<(usize, usize)> {
    let col = col_of(r)?;
    let row: usize = r
        .trim_start_matches(|c: char| c.is_ascii_alphabetic())
        .parse()
        .ok()?;
    Some((col, row.checked_sub(1)?))
}

fn sheet(xml: &str, strings: &[String], fmts: &[Fmt], date1904: bool, budget: &mut usize) -> Sheet {
    let mut s = Sheet::default();
    let mut dim_rows = 0;
    // The row and cell being read.
    let mut row = 0usize;
    let mut seen_rows = 0usize;
    let mut next_row = 0usize;
    struct Open {
        col: usize,
        ty: String,
        style: usize,
        v: String,
        has_v: bool,
        f: String,
    }
    let mut cell: Option<Open> = None;
    let (mut in_v, mut in_t, mut in_f, mut phonetic) = (false, false, false, 0);
    let mut max_cols = 0;
    for e in Scan::new(xml) {
        match e {
            Ev::Open {
                name: "dimension",
                attrs,
                ..
            } => {
                if let Some(r) = attr(attrs, "ref") {
                    let last = r.rsplit(':').next().unwrap_or("");
                    dim_rows = at(last).map_or(0, |(_, r)| r + 1);
                }
            }
            Ev::Open {
                name: "col", attrs, ..
            } => {
                let num = |k| attr(attrs, k).and_then(|v| v.parse::<usize>().ok());
                if let (Some(min), Some(max), Some(w)) = (
                    num("min"),
                    num("max"),
                    attr(attrs, "width").and_then(|v| v.parse::<f32>().ok()),
                ) {
                    let hidden = attr(attrs, "hidden").is_some_and(|v| v == "1" || v == "true");
                    for c in min.saturating_sub(1)..max.min(COLS_MAX) {
                        if s.widths.len() <= c {
                            s.widths.resize(c + 1, None);
                        }
                        s.widths[c] = Some(if hidden { 0.0 } else { w });
                    }
                }
            }
            Ev::Open {
                name: "row", attrs, ..
            } => {
                row = attr(attrs, "r")
                    .and_then(|r| r.parse::<usize>().ok())
                    .map_or(next_row, |r| r.saturating_sub(1));
                next_row = row + 1;
                seen_rows = seen_rows.max(next_row);
                if row < ROWS_MAX && s.rows.len() <= row {
                    s.rows.resize(row + 1, vec![]);
                }
            }
            Ev::Open {
                name: "c",
                attrs,
                empty,
                ..
            } => {
                let col = attr(attrs, "r")
                    .and_then(|r| at(&r))
                    .map(|(c, _)| c)
                    .unwrap_or_else(|| s.rows.get(row).map_or(0, |r| r.len()));
                let open = Open {
                    col,
                    ty: attr(attrs, "t").unwrap_or_default(),
                    style: attr(attrs, "s").and_then(|v| v.parse().ok()).unwrap_or(0),
                    v: String::new(),
                    has_v: false,
                    f: String::new(),
                };
                if empty {
                    cell = None;
                } else {
                    cell = Some(open);
                }
            }
            Ev::Open {
                name: "v",
                empty: false,
                ..
            } => in_v = true,
            Ev::Open {
                name: "f",
                empty: false,
                ..
            } => in_f = true,
            Ev::Open {
                name: "t",
                empty: false,
                ..
            } => in_t = true,
            Ev::Open {
                name: "rPh",
                empty: false,
                ..
            } => phonetic += 1,
            Ev::Close("v") => in_v = false,
            Ev::Close("f") => in_f = false,
            Ev::Close("t") => in_t = false,
            Ev::Close("rPh") => phonetic -= 1,
            Ev::Text(t) | Ev::Raw(t) if in_f => {
                if let Some(c) = cell.as_mut() {
                    if matches!(e, Ev::Raw(_)) {
                        c.f.push_str(t);
                    } else {
                        c.f.push_str(&unescape(t));
                    }
                }
            }
            Ev::Text(t) | Ev::Raw(t) if in_v || (in_t && phonetic == 0) => {
                if let Some(c) = cell.as_mut() {
                    let raw = matches!(e, Ev::Raw(_));
                    if raw {
                        c.v.push_str(t);
                    } else {
                        c.v.push_str(&unescape(t));
                    }
                    c.has_v = true;
                }
            }
            Ev::Close("c") => {
                let Some(c) = cell.take() else { continue };
                if row >= ROWS_MAX || c.col >= COLS_MAX || !c.has_v || *budget == 0 {
                    continue;
                }
                let mut out = shown(&c.ty, &c.v, fmts.get(c.style), strings, date1904);
                if out.text.is_empty() {
                    continue;
                }
                let f = c.f.trim();
                if !f.is_empty() {
                    out.more.get_or_insert_default().formula = Some(clip(f.to_string()));
                }
                *budget -= 1;
                // A cell outside any row is only in a damaged sheet: it goes in the first.
                if s.rows.len() <= row {
                    s.rows.resize(row + 1, vec![]);
                }
                let r = &mut s.rows[row];
                if r.len() <= c.col {
                    r.resize(c.col + 1, Cell::default());
                }
                max_cols = max_cols.max(c.col + 1);
                r[c.col] = out;
            }
            Ev::Open {
                name: "mergeCell",
                attrs,
                ..
            } => {
                if let Some(r) = attr(attrs, "ref") {
                    let (a, b) = r.split_once(':').unwrap_or((&r, &r));
                    if let (Some((c0, r0)), Some((c1, r1))) = (at(a), at(b))
                        && r0 < ROWS_MAX
                        && c0 < COLS_MAX
                        && (r0, c0) != (r1, c1)
                    {
                        s.merges.push(Merge {
                            r0,
                            c0,
                            r1: r1.min(ROWS_MAX - 1),
                            c1: c1.min(COLS_MAX - 1),
                        });
                    }
                }
            }
            _ => {}
        }
    }
    // Rows past the cap: what the sheet says it has, or what was counted.
    s.more_rows = dim_rows.max(seen_rows).saturating_sub(ROWS_MAX);
    s.cols = s.merges.iter().map(|m| m.c1 + 1).fold(max_cols, usize::max);
    s
}

/// A cell's text as shown.
fn shown(ty: &str, v: &str, fmt: Option<&Fmt>, strings: &[String], date1904: bool) -> Cell {
    let left = |t: String, kind| Cell {
        text: clip(t),
        kind,
        ..Cell::default()
    };
    let text = |t: String| left(t, Kind::Text);
    match ty {
        "s" => text(
            v.trim()
                .parse::<usize>()
                .ok()
                .and_then(|i| strings.get(i))
                .cloned()
                .unwrap_or_default(),
        ),
        "str" | "inlineStr" => text(v.to_string()),
        "d" => left(v.to_string(), Kind::Date),
        "b" => left(
            if v.trim() == "1" { "TRUE" } else { "FALSE" }.to_string(),
            Kind::Boolean,
        ),
        "e" => left(v.to_string(), Kind::Error),
        _ => match v.trim().parse::<f64>() {
            Ok(n) if n.is_finite() => {
                let fmt = fmt.unwrap_or(&Fmt::General);
                let kind = match fmt {
                    Fmt::Percent { .. } => Kind::Percent,
                    Fmt::Date { .. } => Kind::Date,
                    Fmt::Time { .. } => Kind::Time,
                    _ => Kind::Number,
                };
                let shown = number(n, fmt, date1904);
                // As Excel's formula bar has it: a number with all its digits, a percent as
                // one; a date or time as shown.
                let value = match kind {
                    Kind::Number => full(n),
                    Kind::Percent => format!("{}%", full(n * 100.0)),
                    _ => shown.clone(),
                };
                Cell {
                    more: (value != shown).then(|| {
                        Box::new(More {
                            value: Some(value),
                            formula: None,
                        })
                    }),
                    text: shown,
                    right: true,
                    kind,
                }
            }
            _ => text(v.to_string()),
        },
    }
}

/// A number as its format shows it.
fn number(n: f64, fmt: &Fmt, date1904: bool) -> String {
    match fmt {
        Fmt::General | Fmt::Text => general(n),
        Fmt::Number { dec, thousands } => grouped(n, *dec, *thousands),
        Fmt::Percent { dec } => format!("{}%", grouped(n * 100.0, *dec, false)),
        Fmt::Date { month_name, time } => date(
            n,
            date1904,
            if *month_name { "%d %b %Y" } else { "%Y-%m-%d" },
            *time,
        ),
        Fmt::Time { seconds } => {
            let secs = ((n - n.floor()) * 86400.0).round() as i64;
            let (h, m, s) = (secs / 3600 % 24, secs / 60 % 60, secs % 60);
            if *seconds {
                format!("{h:02}:{m:02}:{s:02}")
            } else {
                format!("{h:02}:{m:02}")
            }
        }
    }
}

/// Excel's General: up to about 10 digits, no trailing zeros.
fn general(n: f64) -> String {
    if n == 0.0 {
        return "0".into();
    }
    let rounded: f64 = format!("{:.9e}", n).parse().unwrap_or(n);
    let a = rounded.abs();
    if !(1e-4..1e11).contains(&a) {
        return format!("{rounded:e}").replace("e", "E");
    }
    format!("{rounded}")
}

/// A number with the 15 significant digits Excel keeps, no trailing zeros.
fn full(n: f64) -> String {
    let rounded: f64 = format!("{:.14e}", n).parse().unwrap_or(n);
    format!("{rounded}")
}

fn grouped(n: f64, dec: usize, thousands: bool) -> String {
    let s = format!("{:.*}", dec, n);
    if !thousands {
        return s;
    }
    let (neg, s) = match s.strip_prefix('-') {
        Some(r) => (true, r.to_string()),
        None => (false, s),
    };
    let (int, frac) = match s.split_once('.') {
        Some((i, f)) => (i.to_string(), format!(".{f}")),
        None => (s, String::new()),
    };
    let mut out = String::new();
    for (k, c) in int.chars().enumerate() {
        if k > 0 && (int.len() - k).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    format!("{}{out}{frac}", if neg { "-" } else { "" })
}

/// A date serial (days since 1899-12-30, or 1904-01-01) as text: the date by `pattern` (none: no
/// date part), then the time if asked.
fn date(n: f64, date1904: bool, pattern: &str, time: bool) -> String {
    use chrono::{Duration, NaiveDate};
    let base = if date1904 {
        NaiveDate::from_ymd_opt(1904, 1, 1)
    } else {
        NaiveDate::from_ymd_opt(1899, 12, 30)
    };
    let days = n.floor();
    let secs = ((n - days) * 86400.0).round() as i64;
    // `Duration::days` panics on what a damaged file can say.
    let on = Duration::try_days(days as i64);
    let Some(d) = base.zip(on).and_then(|(b, on)| b.checked_add_signed(on)) else {
        return general(n);
    };
    let (h, m, s) = (secs / 3600 % 24, secs / 60 % 60, secs % 60);
    let mut out = String::new();
    if !pattern.is_empty() {
        out = d.format(pattern).to_string();
    }
    if time {
        if !out.is_empty() {
            out.push(' ');
        }
        // Times with seconds in the format show them; a date's time is hours and minutes.
        if pattern.is_empty() {
            out.push_str(&format!("{h:02}:{m:02}:{s:02}"));
        } else if secs != 0 {
            out.push_str(&format!("{h:02}:{m:02}"));
        } else {
            out.truncate(out.trim_end().len());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_by_their_format() {
        assert_eq!(general(0.1 + 0.2), "0.3");
        assert_eq!(general(1234.0), "1234");
        assert_eq!(full(0.1 + 0.2), "0.3");
        assert_eq!(full(1234.5678912345), "1234.5678912345");
        assert_eq!(grouped(1234567.891, 2, true), "1,234,567.89");
        assert_eq!(grouped(-1234.0, 0, true), "-1,234");
        assert_eq!(parse_code("0.00%"), Fmt::Percent { dec: 2 });
        assert_eq!(
            parse_code("#,##0.0"),
            Fmt::Number {
                dec: 1,
                thousands: true
            }
        );
        assert_eq!(
            parse_code("\"day\" yyyy-mm-dd"),
            Fmt::Date {
                month_name: false,
                time: false
            }
        );
        assert_eq!(parse_code("hh:mm:ss"), Fmt::Time { seconds: true });
        assert_eq!(col_of("AB"), Some(27));
        assert_eq!(at("C5"), Some((2, 4)));
    }

    #[test]
    fn dates_from_serials() {
        // Found by fuzzing: no date is that far off.
        for n in [1e300, -1e300, f64::NAN, 1e15] {
            date(n, false, "%Y-%m-%d", true);
        }
        // 2024-01-15 is 45306; and half a day more is noon.
        assert_eq!(date(45306.0, false, "%Y-%m-%d", false), "2024-01-15");
        assert_eq!(date(45306.5, false, "%Y-%m-%d", true), "2024-01-15 12:00");
        assert_eq!(date(0.75, false, "", true), "18:00:00");
    }
}
