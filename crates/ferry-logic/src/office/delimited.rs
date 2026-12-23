//! CSV, TSV and other delimited text as a sheet, to show as a table: fields split as RFC 4180
//! says (quoted fields may hold the separator, line breaks and doubled quotes), numbers on the
//! right. A .csv's separator is guessed from its first lines, as a comma, semicolon or tab.

use super::xlsx::{Cell, Kind, ROWS_MAX, Sheet, Workbook};

/// Columns read, and a field's text is cut here, as for a spreadsheet.
const COLS_MAX: usize = 1000;
const TEXT_MAX: usize = 4000;
/// The biggest file read as a table.
pub const DELIMITED_MAX: u64 = 64 * 1024 * 1024;

/// Whether a file of this extension (lower case) is delimited text that can be shown as a table.
pub fn is_delimited(ext: &str) -> bool {
    matches!(ext, "csv" | "tsv" | "tab" | "psv")
}

/// The table in `bytes`, a file with extension `ext`, as a sheet named `name`.
pub fn read_delimited(bytes: &[u8], ext: &str, name: &str) -> Workbook {
    let text = String::from_utf8_lossy(bytes);
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    let sep = separator(ext, text);
    let mut sheet = Sheet {
        name: name.to_string(),
        ..Default::default()
    };
    for record in Records::new(text, sep) {
        if sheet.rows.len() >= ROWS_MAX {
            sheet.more_rows += 1;
            continue;
        }
        let row: Vec<Cell> = record.into_iter().take(COLS_MAX).map(cell).collect();
        sheet.cols = sheet.cols.max(row.len());
        sheet.rows.push(row);
    }
    Workbook {
        sheets: vec![sheet],
    }
}

/// The separator a .csv most likely uses: of comma, semicolon and tab, the one found most often
/// outside quotes in its first lines, the same number of times on each. A comma if none is.
fn guess_separator(text: &str) -> char {
    let lines: Vec<&str> = text.lines().filter(|l| !l.is_empty()).take(10).collect();
    let count = |line: &str, sep: char| {
        let mut quoted = false;
        line.chars()
            .filter(|c| {
                if *c == '"' {
                    quoted = !quoted;
                }
                !quoted && *c == sep
            })
            .count()
    };
    let mut best = (',', 0usize, false);
    for sep in [',', ';', '\t'] {
        let counts: Vec<usize> = lines.iter().map(|l| count(l, sep)).collect();
        let first = counts.first().copied().unwrap_or(0);
        let steady = counts.iter().all(|c| *c == first);
        // A separator found the same number of times on every line beats one that isn't.
        if first > 0 && ((steady, first) > (best.2, best.1)) {
            best = (sep, first, steady);
        }
    }
    best.0
}

/// A field as a cell: a number (or percentage) lines up on the right.
fn cell(mut text: String) -> Cell {
    if text.len() > TEXT_MAX {
        let mut cut = TEXT_MAX;
        while !text.is_char_boundary(cut) {
            cut -= 1;
        }
        text.truncate(cut);
        text.push('…');
    }
    let t = text.trim();
    let number = |s: &str| {
        let s = s.replace(',', "");
        !s.is_empty()
            && s.chars().any(|c| c.is_ascii_digit())
            && s.chars().all(|c| c.is_ascii_digit() || "+-.eE".contains(c))
            && s.parse::<f64>().is_ok()
    };
    let kind = if number(t) {
        Kind::Number
    } else if t.strip_suffix('%').is_some_and(|n| number(n.trim_end())) {
        Kind::Percent
    } else {
        Kind::Text
    };
    Cell {
        right: kind != Kind::Text,
        kind,
        text,
        more: None,
    }
}

/// The records of delimited text, each its fields.
pub struct Records<I> {
    chars: I,
    ahead: Option<char>,
    sep: char,
}

impl<'a> Records<std::str::Chars<'a>> {
    fn new(text: &'a str, sep: char) -> Self {
        Records::of(text.chars(), sep)
    }
}

impl<I: Iterator<Item = char>> Records<I> {
    pub fn of(chars: I, sep: char) -> Self {
        Records {
            chars,
            ahead: None,
            sep,
        }
    }

    /// What the records are read from.
    pub fn source(&self) -> &I {
        &self.chars
    }

    fn take(&mut self) -> Option<char> {
        self.ahead.take().or_else(|| self.chars.next())
    }

    fn peek(&mut self) -> Option<char> {
        if self.ahead.is_none() {
            self.ahead = self.chars.next();
        }
        self.ahead
    }
}

impl<I: Iterator<Item = char>> Iterator for Records<I> {
    type Item = Vec<String>;

    fn next(&mut self) -> Option<Vec<String>> {
        self.peek()?;
        let mut fields = vec![];
        let mut field = String::new();
        let mut quoted = false;
        // Whether the field so far is only its opening quote's content (a quote there opens it).
        let mut fresh = true;
        while let Some(c) = self.take() {
            if quoted {
                if c == '"' {
                    if self.peek() == Some('"') {
                        self.take();
                        field.push('"');
                    } else {
                        quoted = false;
                    }
                } else {
                    field.push(c);
                }
                continue;
            }
            match c {
                '"' if fresh => {
                    quoted = true;
                    fresh = false;
                }
                '\r' | '\n' => {
                    if c == '\r' && self.peek() == Some('\n') {
                        self.take();
                    }
                    fields.push(field);
                    return Some(fields);
                }
                c if c == self.sep => {
                    fields.push(std::mem::take(&mut field));
                    fresh = true;
                }
                c => {
                    field.push(c);
                    fresh = false;
                }
            }
        }
        fields.push(field);
        Some(fields)
    }
}

/// The characters of text read a line at a time, as UTF-8 (a byte that isn't is read as U+FFFD),
/// without a byte-order mark at its start: a file of any size is never held whole.
pub struct LineChars<R> {
    from: R,
    line: Vec<char>,
    at: usize,
    started: bool,
    /// Why reading stopped early, if it did.
    pub failed: Option<std::io::Error>,
}

impl<R: std::io::BufRead> LineChars<R> {
    pub fn new(from: R) -> Self {
        LineChars {
            from,
            line: vec![],
            at: 0,
            started: false,
            failed: None,
        }
    }
}

impl<R: std::io::BufRead> Iterator for LineChars<R> {
    type Item = char;

    fn next(&mut self) -> Option<char> {
        while self.at == self.line.len() {
            if self.failed.is_some() {
                return None;
            }
            let mut bytes = vec![];
            match self.from.read_until(b'\n', &mut bytes) {
                Ok(0) => return None,
                Ok(_) => {}
                Err(e) => {
                    self.failed = Some(e);
                    return None;
                }
            }
            let text = String::from_utf8_lossy(&bytes);
            let text = match std::mem::replace(&mut self.started, true) {
                false => text.strip_prefix('\u{feff}').unwrap_or(&text),
                true => &text,
            };
            self.line = text.chars().collect();
            self.at = 0;
        }
        self.at += 1;
        Some(self.line[self.at - 1])
    }
}

/// The separator of a file with extension `ext` (lower case) that starts with `text`.
pub fn separator(ext: &str, text: &str) -> char {
    match ext {
        "tsv" | "tab" => '\t',
        "psv" => '|',
        _ => guess_separator(text),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(text: &str, sep: char) -> Vec<Vec<String>> {
        Records::new(text, sep).collect()
    }

    #[test]
    fn fields_are_split_as_rfc_4180_says() {
        assert_eq!(
            rows("a,b\r\n\"x, y\",\"say \"\"hi\"\"\"\n\"two\nlines\",\n", ','),
            [
                vec!["a", "b"],
                vec!["x, y", "say \"hi\""],
                vec!["two\nlines", ""]
            ]
        );
        // No line break at the end, and a quote inside a field is kept.
        assert_eq!(rows("1,2 \"in\"", ','), [vec!["1", "2 \"in\""]]);
        assert_eq!(rows("", ','), Vec::<Vec<String>>::new());
        // Read from a file a line at a time, the same.
        let bytes = b"\xef\xbb\xbfa;\"b\nc\"\r\n\xff;2\n";
        let read: Vec<_> = Records::of(LineChars::new(&bytes[..]), ';').collect();
        assert_eq!(read, [vec!["a", "b\nc"], vec!["\u{fffd}", "2"]]);
    }

    #[test]
    fn the_separator_is_guessed() {
        assert_eq!(guess_separator("a;b;c\n1;2,5;3\n"), ';');
        assert_eq!(guess_separator("a,b\n\"x;y\",2\n"), ',');
        assert_eq!(guess_separator("a\tb\n1\t2\n"), '\t');
        assert_eq!(guess_separator("one column\n"), ',');
    }

    #[test]
    fn a_file_is_a_sheet_with_numbers_on_the_right() {
        let wb = read_delimited(
            b"\xef\xbb\xbfname\tsize\nx\t1,024\ny\t50 %\n",
            "tsv",
            "a.tsv",
        );
        let s = &wb.sheets[0];
        assert_eq!((s.name.as_str(), s.cols, s.rows.len()), ("a.tsv", 2, 3));
        assert_eq!(s.rows[0][0].text, "name");
        assert!(!s.rows[0][1].right);
        assert_eq!(
            (s.rows[1][1].kind, s.rows[1][1].right),
            (Kind::Number, true)
        );
        assert_eq!(s.rows[2][1].kind, Kind::Percent);
    }
}
