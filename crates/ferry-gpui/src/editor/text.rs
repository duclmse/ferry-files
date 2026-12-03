//! Plain text helpers: a file's language, line endings, and where a byte sits on the screen.

use super::*;

/// Source files' languages, by name, then by extension (the Tauri app's `util.rs`), for the
/// status bar.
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
/// line of its own.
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

/// `line` as shown, tabs as spaces, and where each byte of it is in what's shown.
pub(super) fn shown(line: &str) -> (String, Vec<usize>) {
    let mut out = String::with_capacity(line.len());
    let mut at = Vec::with_capacity(line.len() + 1);
    let mut col = 0;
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
