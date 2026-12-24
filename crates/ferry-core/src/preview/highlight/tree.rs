//! Colours from tree-sitter grammars, for the languages where it was measured many times faster
//! than syntect: 300 KB of Java, Go, Rust, JavaScript, TypeScript, Python or JSON parses and
//! colours in 20–70 ms, where syntect took 60 ms to 1 s. An edit parses again only what it touched.
//! PowerShell is here because the syntect grammars Ferry has (two-face's) leave it out.
//! SQL and XML stay with syntect: the SQL grammar fails on much real SQL, and XML was as quick.
//!
//! A capture's colour is the last pattern of the query that matches its node, as in
//! tree-sitter-highlight; captures inside a node colour over it (an escape in a string).

use std::cell::RefCell;
use std::ops::Range;
use std::sync::OnceLock;

use streaming_iterator::StreamingIterator;
use tree_sitter::{InputEdit, Language, Parser, Point, Query, QueryCursor, Tree};

use super::Kind;

/// A language's grammar, its highlight query, and the kind each of the query's captures paints
/// (None: it paints nothing, as punctuation, so a string's quotes stay the string's).
pub struct Grammar {
    lang: Language,
    query: Query,
    kinds: Vec<Option<Kind>>,
}

#[derive(Clone, Copy)]
enum Which {
    Java,
    Go,
    Rust,
    Js,
    Ts,
    Tsx,
    Python,
    Json,
    Toml,
    PowerShell,
}

const ALL: [Which; 10] = [
    Which::Java,
    Which::Go,
    Which::Rust,
    Which::Js,
    Which::Ts,
    Which::Tsx,
    Which::Python,
    Which::Json,
    Which::Toml,
    Which::PowerShell,
];

/// TOML's colours: the crate's own query gives a quoted key a value's colour, and dates none.
const TOML: &str = r#"
(table [(bare_key) (quoted_key) (dotted_key)] @type)
(table_array_element [(bare_key) (quoted_key) (dotted_key)] @type)
(pair [(bare_key) (quoted_key) (dotted_key)] @attribute)
(string) @string
(comment) @comment
[(integer) (float) (boolean)] @number
[(offset_date_time) (local_date_time) (local_date) (local_time)] @number
"#;

/// PowerShell's colours, over the crate's own query. The grammar gives the words `class` and
/// `enum` no node: the whole statement is a keyword, with everything else in it painted over.
const POWERSHELL: &str = r#"
[(class_statement) (enum_statement)] @keyword
(class_statement (_) @variable)
(class_statement ["{" "}" ":" "," ";"] @variable)
(enum_statement (_) @variable)
(enum_statement ["{" "}"] @variable)
(class_statement . (simple_name) @type)
(enum_statement . (simple_name) @type)
(class_method_definition (simple_name) @function)
(attribute_name) @attribute
(type_literal) @type
["in" "-parallel"] @keyword
"#;

/// The language of a file by its extension (only its own: a Kotlin file isn't parsed as Java), or
/// by its name, for files whose name says nothing else of what's in them.
fn which(name: &str) -> Option<Which> {
    let file = name.rsplit('/').next().unwrap_or(name);
    // In capitals only: a "build" is as likely a shell script.
    if matches!(file, "BUILD" | "WORKSPACE") {
        return Some(Which::Python);
    }
    let file = file.to_ascii_lowercase();
    match file.as_str() {
        "cargo.lock" | "poetry.lock" | "uv.lock" | "pdm.lock" | "pipfile" => {
            return Some(Which::Toml);
        }
        "composer.lock" | "pipfile.lock" | "flake.lock" | "deno.lock" | "bun.lock"
        | "package.resolved" | ".babelrc" | ".eslintrc" | ".jshintrc" | ".swcrc" => {
            return Some(Which::Json);
        }
        _ => {}
    }
    // JavaScript with Flow's types; a `.flow` alone is a flow of requests.
    if file.ends_with(".js.flow") {
        return Some(Which::Js);
    }
    let ext = file.rsplit_once('.')?.1;
    Some(match ext {
        "java" => Which::Java,
        "go" => Which::Go,
        "rs" => Which::Rust,
        "js" | "mjs" | "cjs" | "jsx" => Which::Js,
        "ts" | "mts" | "cts" => Which::Ts,
        "tsx" => Which::Tsx,
        "py" | "pyi" | "pyw" | "bzl" | "bazel" | "star" => Which::Python,
        "json" | "jsonc" | "jsonl" | "ndjson" | "geojson" | "ipynb" | "webmanifest" | "map"
        | "har" | "tfstate" | "code-workspace" => Which::Json,
        "toml" => Which::Toml,
        "ps1" | "psm1" | "psd1" => Which::PowerShell,
        _ => return None,
    })
}

/// The extension in `LANGUAGES` of the language tree-sitter colours the file `name` as.
pub(super) fn language(name: &str) -> Option<&'static str> {
    Some(match which(name)? {
        Which::Java => "java",
        Which::Go => "go",
        Which::Rust => "rs",
        Which::Js => "js",
        Which::Ts => "ts",
        Which::Tsx => "tsx",
        Which::Python => "py",
        Which::Json => "json",
        Which::Toml => "toml",
        Which::PowerShell => "ps1",
    })
}

/// The grammar for the file `name`, made the first time it's asked for; None when tree-sitter
/// doesn't colour it (syntect does).
pub fn grammar(name: &str) -> Option<&'static Grammar> {
    static MADE: [OnceLock<Option<Grammar>>; ALL.len()] = [const { OnceLock::new() }; ALL.len()];
    let w = which(name)?;
    MADE[w as usize].get_or_init(|| make(w)).as_ref()
}

fn make(w: Which) -> Option<Grammar> {
    let js = tree_sitter_javascript::HIGHLIGHT_QUERY;
    let jsx = tree_sitter_javascript::JSX_HIGHLIGHT_QUERY;
    let ts = tree_sitter_typescript::HIGHLIGHTS_QUERY;
    // The last pattern that matches wins, so the general queries go first.
    let (lang, query): (Language, String) = match w {
        Which::Java => (
            tree_sitter_java::LANGUAGE.into(),
            tree_sitter_java::HIGHLIGHTS_QUERY.into(),
        ),
        Which::Go => (
            tree_sitter_go::LANGUAGE.into(),
            tree_sitter_go::HIGHLIGHTS_QUERY.into(),
        ),
        Which::Rust => (
            tree_sitter_rust::LANGUAGE.into(),
            tree_sitter_rust::HIGHLIGHTS_QUERY.into(),
        ),
        Which::Js => (
            tree_sitter_javascript::LANGUAGE.into(),
            format!("{js}\n{jsx}"),
        ),
        Which::Ts => (
            tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
            format!("{js}\n{ts}"),
        ),
        Which::Tsx => (
            tree_sitter_typescript::LANGUAGE_TSX.into(),
            format!("{js}\n{jsx}\n{ts}"),
        ),
        Which::Python => (
            tree_sitter_python::LANGUAGE.into(),
            tree_sitter_python::HIGHLIGHTS_QUERY.into(),
        ),
        // Its `(string) @string` comes after the keys' pattern and would win over it: it goes first.
        Which::Json => (
            tree_sitter_json::LANGUAGE.into(),
            format!(
                "(string) @string\n{}",
                tree_sitter_json::HIGHLIGHTS_QUERY.replace("(string) @string", "")
            ),
        ),
        Which::Toml => (tree_sitter_toml_ng::LANGUAGE.into(), TOML.into()),
        Which::PowerShell => (
            tree_sitter_powershell::LANGUAGE.into(),
            format!("{POWERSHELL}\n{}", tree_sitter_powershell::HIGHLIGHTS_QUERY),
        ),
    };
    let query = Query::new(&lang, &query).ok()?;
    let kinds = query.capture_names().iter().map(|n| kind_of(n)).collect();
    Some(Grammar { lang, query, kinds })
}

/// The kind a capture paints, by its name.
fn kind_of(name: &str) -> Option<Kind> {
    let first = name.split('.').next().unwrap_or(name);
    Some(match first {
        "comment" => Kind::Comment,
        "string" if name == "string.special.key" => Kind::Attr,
        "string" | "escape" | "character" => Kind::Str,
        "number" | "float" | "boolean" => Kind::Number,
        "constant" if name == "constant.builtin" || name.starts_with("constant.numeric") => {
            Kind::Number
        }
        "keyword" | "conditional" | "repeat" | "include" | "exception" | "storage" => Kind::Keyword,
        "type" | "constructor" => Kind::Type,
        "function" | "method" => Kind::Function,
        "tag" => Kind::Tag,
        "attribute" => Kind::Attr,
        // Names and code inside a string (`${x}`): plain, over whatever is under them.
        "variable" | "property" | "constant" | "label" | "module" | "embedded" | "parameter"
        | "field" => Kind::Plain,
        _ => return None,
    })
}

/// A parsed text, kept so an edit parses again only what it touched.
#[derive(Clone)]
pub struct Parsed {
    g: &'static Grammar,
    tree: Tree,
}

impl Parsed {
    /// Tells the tree about an edit to whole lines, the text being each line followed by a
    /// break: `removed` lines from line `start` (at byte `at`), `old_bytes` with their breaks,
    /// were replaced by `added` lines of `new_bytes`.
    pub fn edit_lines(
        &mut self,
        start: usize,
        at: usize,
        removed: usize,
        old_bytes: usize,
        added: usize,
        new_bytes: usize,
    ) {
        self.tree.edit(&InputEdit {
            start_byte: at,
            old_end_byte: at + old_bytes,
            new_end_byte: at + new_bytes,
            start_position: Point::new(start, 0),
            old_end_position: Point::new(start + removed, 0),
            new_end_position: Point::new(start + added, 0),
        });
    }

    /// Tells the tree that `text` was put after its end, `len` bytes and ending at `end`.
    fn appended(&mut self, len: usize, end: Point, added: &str) {
        let mut new_end = end;
        for (i, part) in added.split('\n').enumerate() {
            if i == 0 {
                new_end.column += part.len();
            } else {
                new_end.row += 1;
                new_end.column = part.len();
            }
        }
        self.tree.edit(&InputEdit {
            start_byte: len,
            old_end_byte: len,
            new_end_byte: len + added.len(),
            start_position: end,
            old_end_position: end,
            new_end_position: new_end,
        });
    }

    /// The text's parts, as the grammar has them.
    pub fn root(&self) -> tree_sitter::Node<'_> {
        self.tree.root_node()
    }

    fn same_grammar(&self, g: &Grammar) -> bool {
        std::ptr::eq(self.g, g)
    }
}

/// Parses `text`, going on from `old` (already told of the edits since) when it's given and for
/// the same grammar.
pub fn parse(g: &'static Grammar, text: &str, old: Option<&Parsed>) -> Option<Parsed> {
    thread_local! {
        static PARSER: RefCell<Parser> = RefCell::new(Parser::new());
    }
    let old = old.filter(|o| o.same_grammar(g)).map(|o| &o.tree);
    PARSER.with(|p| {
        let mut p = p.borrow_mut();
        p.set_language(&g.lang).ok()?;
        let tree = p.parse(text, old)?;
        Some(Parsed { g, tree })
    })
}

/// The kind of each byte of `text` in `range`, from its tree.
fn paint(p: &Parsed, text: &str, range: Range<usize>) -> Vec<u8> {
    let mut out = vec![Kind::Plain as u8; range.len()];
    let mut c = QueryCursor::new();
    c.set_byte_range(range.clone());
    // (start, end, pattern, node, capture): sorted so outer nodes come before what's in them, and
    // a node's patterns in the query's order; the last of a node's is the one it gets.
    let mut caps: Vec<(usize, usize, usize, usize, u32)> = vec![];
    let mut it = c.captures(&p.g.query, p.tree.root_node(), text.as_bytes());
    while let Some((m, i)) = it.next() {
        let cap = m.captures()[*i];
        let n = cap.node;
        caps.push((
            n.start_byte(),
            n.end_byte(),
            m.pattern_index,
            n.id(),
            cap.index,
        ));
    }
    caps.sort_by_key(|&(s, e, pat, ..)| (s, std::cmp::Reverse(e), pat));
    for (i, &(s, e, _, id, cap)) in caps.iter().enumerate() {
        if caps.get(i + 1).is_some_and(|next| next.3 == id) {
            continue;
        }
        let Some(k) = p.g.kinds[cap as usize] else {
            continue;
        };
        let (a, b) = (s.max(range.start), e.min(range.end));
        if a < b {
            out[a - range.start..b - range.start].fill(k as u8);
        }
    }
    out
}

/// Runs of (kind, bytes) for a slice of kinds.
fn runs_of(kinds: &[u8]) -> Vec<(u8, u32)> {
    let mut runs: Vec<(u8, u32)> = vec![];
    for &k in kinds {
        match runs.last_mut() {
            Some((kk, n)) if *kk == k => *n += 1,
            _ => runs.push((k, 1)),
        }
    }
    runs
}

/// Lines coloured from a tree by `colour_tree`.
pub struct TreeColoured {
    /// The text's tree, to go on from at the next edit.
    pub parsed: Parsed,
    /// The first line coloured.
    pub from: usize,
    /// Each line's (kind, bytes) runs from `from`, covering the line without its break.
    pub runs: Vec<Vec<(u8, u32)>>,
}

/// Parses `lines` (going on from `old`, told of the edits since) and colours the lines that
/// changed: those in `edited` and any whose meaning the edit changed (all, without `old`).
pub fn colour_tree(
    g: &'static Grammar,
    old: Option<Parsed>,
    lines: &[String],
    edited: Range<usize>,
) -> Option<TreeColoured> {
    let mut text = String::with_capacity(lines.iter().map(|l| l.len() + 1).sum());
    let mut starts = Vec::with_capacity(lines.len() + 1);
    for l in lines {
        starts.push(text.len());
        text.push_str(l);
        text.push('\n');
    }
    starts.push(text.len());
    let old = old.filter(|o| o.same_grammar(g));
    let parsed = parse(g, &text, old.as_ref())?;
    let n = lines.len();
    let (mut a, mut b) = match &old {
        None => (0, n),
        Some(_) => (edited.start.min(n), edited.end.min(n)),
    };
    if let Some(o) = &old {
        for r in o.tree.changed_ranges(&parsed.tree) {
            a = a.min(r.start_point.row.min(n));
            // An end at a line's start doesn't take in that line.
            let end = r.end_point.row + usize::from(r.end_point.column > 0);
            b = b.max(end.max(r.start_point.row + 1).min(n));
        }
    }
    if a >= b {
        return Some(TreeColoured {
            parsed,
            from: a,
            runs: vec![],
        });
    }
    let kinds = paint(&parsed, &text, starts[a]..starts[b]);
    let base = starts[a];
    let runs = (a..b)
        .map(|i| runs_of(&kinds[starts[i] - base..starts[i + 1] - 1 - base]))
        .collect();
    Some(TreeColoured {
        parsed,
        from: a,
        runs,
    })
}

/// What the preview keeps of a file between its pieces: the text so far and its tree.
pub(super) struct Carried {
    text: String,
    end: Point,
    parsed: Parsed,
}

/// Colours a piece of the preview, going on from the pieces before it (`carried`); gives its
/// runs and what to carry to the next piece.
pub(super) fn colour_piece(
    g: &'static Grammar,
    carried: Option<Carried>,
    piece: &str,
) -> Option<(Vec<(u8, u32)>, Carried)> {
    let (mut text, old) = match carried {
        Some(mut c) => {
            c.parsed.appended(c.text.len(), c.end, piece);
            (c.text, Some(c.parsed))
        }
        None => (String::new(), None),
    };
    let from = text.len();
    text.push_str(piece);
    let parsed = parse(g, &text, old.as_ref())?;
    let runs = runs_of(&paint(&parsed, &text, from..text.len()));
    let end = end_point(&text);
    Some((runs, Carried { text, end, parsed }))
}

/// The row and column just past the end of `text`.
fn end_point(text: &str) -> Point {
    match text.rfind('\n') {
        Some(i) => Point::new(text.matches('\n').count(), text.len() - i - 1),
        None => Point::new(0, text.len()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The text of each run of a kind in one line.
    fn of_kind(line: &str, runs: &[(u8, u32)], kind: Kind) -> Vec<String> {
        let mut at = 0;
        let mut out = vec![];
        for (k, n) in runs {
            if *k == kind as u8 {
                out.push(line[at..at + *n as usize].to_string());
            }
            at += *n as usize;
        }
        assert_eq!(at, line.len(), "runs cover the line");
        out
    }

    fn lines(s: &[&str]) -> Vec<String> {
        s.iter().map(|l| l.to_string()).collect()
    }

    #[test]
    fn every_grammar_and_its_query_load() {
        for name in [
            "a.java",
            "a.go",
            "a.rs",
            "a.js",
            "a.jsx",
            "a.ts",
            "a.tsx",
            "a.py",
            "a.json",
            "Cargo.toml",
            "Cargo.lock",
            "Pipfile",
            "a.ps1",
            "composer.lock",
            "x.geojson",
            "BUILD",
        ] {
            assert!(grammar(name).is_some(), "{name}");
        }
        for name in [
            "a.sql",
            "a.xml",
            "Main.kt",
            "notes.txt",
            "Makefile",
            "build",
        ] {
            assert!(grammar(name).is_none(), "{name}");
        }
    }

    #[test]
    fn languages_are_coloured_by_kind() {
        let cases: &[(&str, &str, Kind, &str)] = &[
            (
                "a.rs",
                "fn main() { let s = \"hi\"; } // c",
                Kind::Keyword,
                "fn",
            ),
            (
                "a.rs",
                "fn main() { let s = \"hi\"; } // c",
                Kind::Str,
                "\"hi\"",
            ),
            (
                "a.rs",
                "fn main() { let s = \"hi\"; } // c",
                Kind::Comment,
                "// c",
            ),
            (
                "a.rs",
                "fn main() { let s = \"hi\"; } // c",
                Kind::Function,
                "main",
            ),
            ("a.go", "func f() int { return 42 }", Kind::Number, "42"),
            ("a.java", "class A { int x = 1; }", Kind::Keyword, "class"),
            ("a.py", "def f():\n    return 'x'", Kind::Keyword, "def"),
            ("a.ts", "let x: number = f(1);", Kind::Type, "number"),
            ("a.js", "const s = `a${b}c`;", Kind::Keyword, "const"),
            ("a.json", "{\"k\": \"v\", \"n\": 1}", Kind::Attr, "\"k\""),
            ("a.json", "{\"k\": \"v\", \"n\": 1}", Kind::Str, "\"v\""),
        ];
        for (name, text, kind, want) in cases {
            let g = grammar(name).unwrap();
            let ls: Vec<String> = text.lines().map(String::from).collect();
            let c = colour_tree(g, None, &ls, 0..0).unwrap();
            assert_eq!(c.from, 0);
            let got: Vec<String> = ls
                .iter()
                .zip(&c.runs)
                .flat_map(|(l, r)| of_kind(l, r, *kind))
                .collect();
            assert!(
                got.iter().any(|g| g == want),
                "{name}: {want:?} as {kind:?} in {got:?}"
            );
        }
    }

    #[test]
    fn toml_is_coloured_by_kind() {
        let g = grammar("a.toml").unwrap();
        let of = |text: &str, kind: Kind| -> Vec<String> {
            let ls: Vec<String> = text.split('\n').map(String::from).collect();
            let c = colour_tree(g, None, &ls, 0..0).unwrap();
            ls.iter()
                .zip(&c.runs)
                .flat_map(|(l, r)| of_kind(l, r, kind))
                .collect()
        };
        let text = r##"# top
[package.metadata]
name = "a # b" # why
"quoted key" = 'x'
a.b.c = [1, 0xff, 2.5e3, true]
on = 1979-05-27T07:32:00Z
serde = { version = "1\n", features = [] }
long = """
[not a table]
# not a comment"""
[[bin]]
path = "m"
"##;
        assert_eq!(of(text, Kind::Comment), ["# top", "# why"]);
        assert_eq!(of(text, Kind::Type), ["package.metadata", "bin"]);
        assert_eq!(
            of(text, Kind::Attr),
            [
                "name",
                "\"quoted key\"",
                "a.b.c",
                "on",
                "serde",
                "version",
                "features",
                "long",
                "path"
            ]
        );
        assert_eq!(
            of(text, Kind::Number),
            ["1", "0xff", "2.5e3", "true", "1979-05-27T07:32:00Z"]
        );
        assert_eq!(
            of(text, Kind::Str),
            [
                "\"a # b\"",
                "'x'",
                "\"1\\n\"",
                "\"\"\"",
                "[not a table]",
                "# not a comment\"\"\"",
                "\"m\""
            ]
        );
        // TOML 1.1's inline table over several lines, which the grammar doesn't know, and a line
        // half typed: what's around them keeps its colours.
        let odd = "a = {\n  b = 1,\n}\nc =\n[next]\nd = \"e\"";
        assert_eq!(of(odd, Kind::Type), ["next"]);
        assert_eq!(of(odd, Kind::Str), ["\"e\""]);
    }

    #[test]
    fn powershell_is_coloured_by_kind() {
        let g = grammar("a.ps1").unwrap();
        let of = |text: &str, kind: Kind| -> Vec<String> {
            let ls: Vec<String> = text.split('\n').map(String::from).collect();
            let c = colour_tree(g, None, &ls, 0..0).unwrap();
            ls.iter()
                .zip(&c.runs)
                .flat_map(|(l, r)| of_kind(l, r, kind))
                .collect()
        };
        // As shell script, `<#` wasn't a comment and its apostrophe opened a string to the end.
        let text = r#"<# it's
#>
function Go-It([int]$N = 1) { if ($N -eq 1) { Write-Host 'a' } else { return "b $N" } }
class Foo : Base {
  [string] Name() { return "x" }
}"#;
        assert_eq!(of(text, Kind::Comment), ["<# it's", "#>"]);
        // (The spaces between a class's parts are the statement's, a keyword: they don't show.)
        let words: Vec<String> = of(text, Kind::Keyword)
            .iter()
            .map(|w| w.trim().to_string())
            .filter(|w| !w.is_empty())
            .collect();
        assert_eq!(
            words,
            ["function", "if", "else", "return", "class", "return"]
        );
        assert_eq!(of(text, Kind::Function), ["Go-It", "Write-Host", "Name"]);
        assert_eq!(of(text, Kind::Str), ["'a'", "\"b ", "\"", "\"x\""]);
        assert_eq!(of(text, Kind::Type), ["[int]", "Foo", "[string]"]);
    }

    #[test]
    fn an_edit_colours_the_lines_it_changed() {
        let g = grammar("a.rs").unwrap();
        let mut ls = lines(&["fn a() {}", "let x = 1;", "let y = 2;", "let z = 3;"]);
        let all = colour_tree(g, None, &ls, 0..0).unwrap();
        assert_eq!((all.from, all.runs.len()), (0, 4));
        // A number changed in line 1: that line alone.
        let mut p = all.parsed;
        let at = ls[0].len() + 1;
        let old_bytes = ls[1].len() + 1;
        ls[1] = "let x = 42;".into();
        p.edit_lines(1, at, 1, old_bytes, 1, ls[1].len() + 1);
        let one = colour_tree(g, Some(p), &ls, 1..2).unwrap();
        assert_eq!((one.from, one.runs.len()), (1, 1));
        assert_eq!(of_kind(&ls[1], &one.runs[0], Kind::Number), ["42"]);
        // A comment opened in line 1 changes the lines after it too.
        let mut p = one.parsed;
        let old_bytes = ls[1].len() + 1;
        ls[1] = "/* let x = 42;".into();
        p.edit_lines(1, at, 1, old_bytes, 1, ls[1].len() + 1);
        let more = colour_tree(g, Some(p), &ls, 1..2).unwrap();
        assert_eq!(more.from, 1);
        assert_eq!(more.runs.len(), 3);
        assert!(more.runs[2].iter().all(|(k, _)| *k == Kind::Comment as u8));
    }

    #[test]
    fn preview_pieces_go_on_from_the_one_before() {
        let g = grammar("a.rs").unwrap();
        let a = "fn main() {\n/* one\n";
        let b = "two */ let x = 1;\n}\n";
        let (_, carried) = colour_piece(g, None, a).unwrap();
        let (runs, _) = colour_piece(g, Some(carried), b).unwrap();
        let mut at = 0;
        let mut comment = vec![];
        let mut number = vec![];
        for (k, n) in runs {
            let s = &b[at..at + n as usize];
            if k == Kind::Comment as u8 {
                comment.push(s);
            }
            if k == Kind::Number as u8 {
                number.push(s);
            }
            at += n as usize;
        }
        assert_eq!(comment, ["two */"]);
        assert_eq!(number, ["1"]);
    }
}
