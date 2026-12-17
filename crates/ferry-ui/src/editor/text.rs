//! Plain text helpers: a file's language, line endings, and where a byte sits on the screen.

use super::*;

/// Source files' languages, by name, then by extension, for the status bar.
const CODE_NAMES: &[(&str, &str)] = &[
    ("makefile", "Makefile"),
    ("gnumakefile", "Makefile"),
    ("dockerfile", "Dockerfile"),
    ("containerfile", "Dockerfile"),
    ("cmakelists.txt", "CMake"),
    ("gemfile", "Ruby"),
    ("rakefile", "Ruby"),
    ("podfile", "Ruby"),
    ("vagrantfile", "Ruby"),
    ("justfile", "Makefile"),
    ("cargo.lock", "TOML"),
    ("poetry.lock", "TOML"),
    ("uv.lock", "TOML"),
    ("pdm.lock", "TOML"),
    ("pipfile", "TOML"),
];
const CODE_EXTS: &[(&[&str], &str)] = &[
    (&["rs"], "Rust"),
    (&["c", "h"], "C"),
    (&["cpp", "cc", "cxx", "hpp", "hh", "hxx", "ino"], "C++"),
    (&["m", "mm"], "Objective-C"),
    (&["cs"], "C#"),
    (&["go"], "Go"),
    (&["swift"], "Swift"),
    (&["java"], "Java"),
    (&["kt", "kts"], "Kotlin"),
    (&["scala", "sc"], "Scala"),
    (&["groovy", "gradle"], "Groovy"),
    (&["dart"], "Dart"),
    (&["js", "mjs", "cjs", "jsx"], "JavaScript"),
    (&["ts", "mts", "cts", "tsx"], "TypeScript"),
    (&["vue", "svelte"], "Component"),
    (&["py", "pyw", "pyi"], "Python"),
    (&["rb", "rake", "gemspec"], "Ruby"),
    (&["php"], "PHP"),
    (&["pl", "pm"], "Perl"),
    (&["lua"], "Lua"),
    (&["r"], "R"),
    (&["jl"], "Julia"),
    (&["hs"], "Haskell"),
    (&["ml", "mli"], "OCaml"),
    (&["fs", "fsx"], "F#"),
    (&["ex", "exs"], "Elixir"),
    (&["erl", "hrl"], "Erlang"),
    (&["clj", "cljs", "edn"], "Clojure"),
    (&["lisp", "el", "scm"], "Lisp"),
    (&["zig"], "Zig"),
    (&["nim"], "Nim"),
    (&["d"], "D"),
    (&["pas"], "Pascal"),
    (&["sh", "bash", "zsh", "fish", "command"], "Shell"),
    (&["ps1", "psm1"], "PowerShell"),
    (&["bat", "cmd"], "Batch"),
    (&["sql"], "SQL"),
    (&["html", "htm", "xhtml"], "HTML"),
    (&["css", "scss", "sass", "less"], "CSS"),
    (&["json", "jsonc", "json5"], "JSON"),
    (&["xml", "plist", "xsd", "xsl"], "XML"),
    (&["yaml", "yml"], "YAML"),
    (&["toml"], "TOML"),
    (&["tex", "sty", "bib"], "LaTeX"),
    (&["diff", "patch"], "Diff"),
    (&["proto"], "Protobuf"),
    (&["graphql", "gql"], "GraphQL"),
    (&["tf"], "Terraform"),
    (&["cmake"], "CMake"),
    (&["mk"], "Makefile"),
];

/// The language of a source file, by its name or extension.
pub fn language(name: &str) -> Option<&'static str> {
    let lower = name.to_lowercase();
    if let Some((_, l)) = CODE_NAMES.iter().find(|(n, _)| *n == lower) {
        return Some(l);
    }
    // "Dockerfile.dev", "app.Dockerfile"
    if lower.starts_with("dockerfile.") || lower.ends_with(".dockerfile") {
        return Some("Dockerfile");
    }
    let x = lower.rsplit_once('.').map(|(_, e)| e).unwrap_or_default();
    CODE_EXTS
        .iter()
        .find(|(xs, _)| xs.contains(&x))
        .map(|(_, l)| *l)
}

/// A file's line ending.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Eol {
    #[default]
    Lf,
    Crlf,
    Cr,
}

impl Eol {
    pub fn as_str(self) -> &'static str {
        match self {
            Eol::Lf => "\n",
            Eol::Crlf => "\r\n",
            Eol::Cr => "\r",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Eol::Lf => "LF",
            Eol::Crlf => "CRLF",
            Eol::Cr => "CR",
        }
    }
}

/// `t` without the byte order mark it may start with, and whether it had one.
pub fn without_bom(t: String) -> (String, bool) {
    match t.strip_prefix('\u{feff}') {
        Some(rest) => (rest.to_string(), true),
        None => (t, false),
    }
}

/// The text with every line ending as LF, the more common ending (LF when they tie), and whether
/// the text had more than one kind. Saving puts the more common one back on every line.
pub fn to_lf(t: String) -> (String, Eol, bool) {
    if !t.contains('\r') {
        return (t, Eol::Lf, false);
    }
    let crlf = t.matches("\r\n").count();
    let cr = t.matches('\r').count() - crlf;
    let lf = t.matches('\n').count() - crlf;
    let eol = if crlf > lf && crlf >= cr {
        Eol::Crlf
    } else if cr > lf && cr > crlf {
        Eol::Cr
    } else {
        Eol::Lf
    };
    let kinds = [crlf, cr, lf].iter().filter(|n| **n > 0).count();
    (t.replace("\r\n", "\n").replace('\r', "\n"), eol, kinds > 1)
}

/// `p` moved to a place that exists: a line, and a character's start in it.
pub(super) fn clamp_pos(lines: &[String], (l, b): Pos) -> Pos {
    let l = l.min(lines.len().saturating_sub(1));
    let Some(line) = lines.get(l) else {
        return (0, 0);
    };
    let mut b = b.min(line.len());
    while !line.is_char_boundary(b) {
        b -= 1;
    }
    (l, b)
}

/// Indents lines `lo..=hi` by one step, or takes one step off (a tab, or up to `TAB` spaces).
/// Blank lines aren't indented. How many bytes each line grew by.
pub(super) fn shift_lines(lines: &mut [String], lo: usize, hi: usize, out: bool) -> Vec<isize> {
    let hi = hi.min(lines.len().saturating_sub(1));
    let mut deltas = vec![];
    for line in lines.iter_mut().take(hi + 1).skip(lo) {
        if out {
            let n = if line.starts_with('\t') {
                1
            } else {
                line.bytes().take(TAB).take_while(|b| *b == b' ').count()
            };
            line.drain(..n);
            deltas.push(-(n as isize));
        } else if line.is_empty() {
            deltas.push(0);
        } else {
            line.insert_str(0, &" ".repeat(TAB));
            deltas.push(TAB as isize);
        }
    }
    deltas
}

/// Where `p` is after `shift_lines` from line `lo` gave `deltas`.
pub(super) fn shift_pos((l, b): Pos, lo: usize, deltas: &[isize]) -> Pos {
    match l.checked_sub(lo).and_then(|i| deltas.get(i)) {
        Some(d) if *d >= 0 => (l, b + *d as usize),
        Some(d) => (l, b.saturating_sub(d.unsigned_abs())),
        None => (l, b),
    }
}

/// The text in `range`, counted in UTF-16 units as input methods count (a line break is one), and
/// the range clamped to the text; only the lines it touches are encoded.
pub(super) fn slice_utf16(lines: &[String], range: Range<usize>) -> (String, Range<usize>) {
    let mut at = 0;
    let mut units: Vec<u16> = vec![];
    for (i, line) in lines.iter().enumerate() {
        let n = line.encode_utf16().count();
        let last = i + 1 == lines.len();
        let end = at + n + usize::from(!last);
        if end > range.start && at < range.end {
            let u: Vec<u16> = line.encode_utf16().collect();
            let from = range.start.saturating_sub(at).min(n);
            let to = (range.end - at).min(n);
            units.extend_from_slice(&u[from..to.max(from)]);
            if !last && range.end > at + n {
                units.push(10);
            }
        }
        at = end;
    }
    (
        String::from_utf16_lossy(&units),
        range.start.min(at)..range.end.min(at),
    )
}

/// (lines, characters) in a selection; (0, 0) when it's empty. A last line break doesn't start a
/// line of its own. (`selection_counts` counts a selection without copying it; this is the same
/// count of a string, kept as its check.)
#[cfg(test)]
pub fn selected(s: &str) -> (usize, usize) {
    if s.is_empty() {
        return (0, 0);
    }
    let breaks = s.matches('\n').count();
    (
        breaks + 1 - usize::from(s.ends_with('\n')),
        s.chars().count(),
    )
}

/// The bytes of `line` drawn when the view starts `from` columns across and is `cols` wide: from
/// the first character at or past `from` to past the last one in view, and the column that first
/// one is at. A minified file's line of megabytes is drawn a screen's width at a time.
pub(super) fn visible(line: &str, from: usize, cols: usize) -> (Range<usize>, usize) {
    let (mut col, mut start, mut start_col) = (0, None, 0);
    for (i, c) in line.char_indices() {
        if start.is_none() && col >= from {
            (start, start_col) = (Some(i), col);
        }
        if col > from + cols {
            return (start.unwrap_or(i)..i, start_col);
        }
        col += if c == '\t' { TAB - col % TAB } else { 1 };
    }
    match start {
        Some(s) => (s..line.len(), start_col),
        None => (line.len()..line.len(), col),
    }
}

/// Keeps each line's colours with its line after an edit replaced `removed` lines from `start`
/// with `added`: the lines below move with their text, and the new ones are plain until the
/// colours are made again.
pub(super) fn shift_colours<T: Default>(
    colours: &mut Vec<T>,
    start: usize,
    removed: usize,
    added: usize,
) {
    if colours.len() <= start {
        return;
    }
    if added > removed {
        let at = (start + removed).min(colours.len());
        colours.splice(at..at, (0..added - removed).map(|_| T::default()));
    } else if removed > added {
        let from = (start + added).min(colours.len());
        let to = (start + removed).min(colours.len());
        colours.drain(from..to);
    }
}

/// How many bytes of text each piece of colouring takes, at most: each is shown as it's done.
pub(super) const PIECE: usize = 64 * 1024;

/// The end (not included) of the piece of lines from `from` that holds about `max` bytes: at
/// least one line, and a line is never split.
pub(super) fn piece_end(lines: &[String], from: usize, max: usize) -> usize {
    let mut at = 0;
    for (i, l) in lines.iter().enumerate().skip(from) {
        at += l.len() + 1;
        if at >= max {
            return i + 1;
        }
    }
    lines.len()
}

/// (lines, characters) in the selection from `a` to `b` (`a` first), as `selected` counts them in
/// its text, without making the text.
pub(super) fn selection_counts(lines: &[String], (l0, b0): Pos, (l1, b1): Pos) -> (usize, usize) {
    if l0 == l1 {
        let n = lines[l0][b0..b1].chars().count();
        return (usize::from(n > 0), n);
    }
    let mut chars = lines[l0][b0..].chars().count() + 1;
    for l in &lines[l0 + 1..l1] {
        chars += l.chars().count() + 1;
    }
    chars += lines[l1][..b1].chars().count();
    // A last line break doesn't start a line of its own.
    (l1 - l0 + usize::from(b1 > 0), chars)
}

/// `line` as shown, tabs as spaces, and where each byte of it is in what's shown, for a piece of
/// a line that starts `col` columns across (tab stops count from the line's start).
pub(super) fn shown(line: &str, mut col: usize) -> (String, Vec<usize>) {
    let mut out = String::with_capacity(line.len());
    let mut at = Vec::with_capacity(line.len() + 1);
    for (i, c) in line.char_indices() {
        for _ in 0..c.len_utf8() {
            at.push(out.len());
        }
        let _ = i;
        if c == '\t' {
            let n = TAB - col % TAB;
            out.extend(std::iter::repeat_n(' ', n));
            col += n;
        } else {
            out.push(c);
            col += 1;
        }
    }
    at.push(out.len());
    (out, at)
}

/// A line's colour runs after an edit at byte `at` that made it `delta` bytes longer: runs past
/// it move with the text, a run across it grows or shrinks, and runs in what was deleted go.
pub(super) fn shift_runs<T>(runs: &mut Vec<(Range<usize>, T)>, at: usize, delta: isize) {
    if delta == 0 {
        return;
    }
    let shift = |b: usize| {
        if b < at {
            b
        } else if delta > 0 {
            b + delta as usize
        } else {
            b.saturating_sub(delta.unsigned_abs()).max(at)
        }
    };
    for (r, _) in runs.iter_mut() {
        // A run that ends where text was typed doesn't take it in.
        let end = if r.end == at { r.end } else { shift(r.end) };
        *r = shift(r.start)..end;
    }
    runs.retain(|(r, _)| r.start < r.end);
}

/// Where a run of characters of one kind (word, space, or other) is in `line` around byte `b`:
/// what a double click selects.
pub(super) fn word_range(line: &str, b: usize) -> Range<usize> {
    let kind = |c: char| {
        if c.is_alphanumeric() || c == '_' {
            0
        } else if c.is_whitespace() {
            1
        } else {
            2
        }
    };
    let Some(k) = line[b..]
        .chars()
        .next()
        .or_else(|| line[..b].chars().next_back())
        .map(kind)
    else {
        return b..b;
    };
    let start = line[..b]
        .char_indices()
        .rev()
        .take_while(|(_, c)| kind(*c) == k)
        .last()
        .map_or(b, |(i, _)| i);
    let end = line[b..]
        .char_indices()
        .find(|(_, c)| kind(*c) != k)
        .map_or(line.len(), |(i, _)| b + i);
    start..end
}

/// The column of byte `b` of `line`, counted on from byte `from` at column `col` (tab stops still
/// count from the line's start), so a place on a long line costs only the bytes between.
pub(super) fn column_from(line: &str, from: usize, col: usize, b: usize) -> usize {
    let mut col = col;
    let mut b = b.min(line.len());
    while !line.is_char_boundary(b) {
        b -= 1;
    }
    for c in line[from.min(b)..b].chars() {
        col += if c == '\t' { TAB - col % TAB } else { 1 };
    }
    col
}

/// How many characters across byte `b` of `line` is shown (tabs as spaces).
pub(super) fn column(line: &str, b: usize) -> usize {
    let mut b = b.min(line.len());
    while !line.is_char_boundary(b) {
        b -= 1;
    }
    let mut col = 0;
    for c in line[..b].chars() {
        col += if c == '\t' { TAB - col % TAB } else { 1 };
    }
    col
}

/// The byte of `line` nearest `col` characters across.
pub(super) fn byte_at_column(line: &str, col: usize) -> usize {
    let mut c = 0;
    for (i, ch) in line.char_indices() {
        let w = if ch == '\t' { TAB - c % TAB } else { 1 };
        if c + w / 2 >= col && c >= col.saturating_sub(w / 2) {
            return i;
        }
        if c + w > col {
            return if col - c > w / 2 {
                i + ch.len_utf8()
            } else {
                i
            };
        }
        c += w;
    }
    line.len()
}
