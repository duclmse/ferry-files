//! Colours from tree-sitter grammars, for the languages where it was measured many times faster
//! than syntect: 300 KB of Java, Go, Rust, JavaScript, TypeScript, Python or JSON parses and
//! colours in 20–70 ms, where syntect took 60 ms to 1 s. An edit parses again only what it touched.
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
}

const ALL: [Which; 8] = [
    Which::Java,
    Which::Go,
    Which::Rust,
    Which::Js,
    Which::Ts,
    Which::Tsx,
    Which::Python,
    Which::Json,
];

/// The language of a file by its extension (only its own: a Kotlin file isn't parsed as Java).
fn which(name: &str) -> Option<Which> {
    let file = name.rsplit('/').next().unwrap_or(name);
    let ext = file.rsplit_once('.')?.1.to_ascii_lowercase();
    Some(match ext.as_str() {
        "java" => Which::Java,
        "go" => Which::Go,
        "rs" => Which::Rust,
        "js" | "mjs" | "cjs" | "jsx" => Which::Js,
        "ts" | "mts" | "cts" => Which::Ts,
        "tsx" => Which::Tsx,
        "py" | "pyi" | "pyw" => Which::Python,
        "json" | "jsonc" => Which::Json,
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
            "a.java", "a.go", "a.rs", "a.js", "a.jsx", "a.ts", "a.tsx", "a.py", "a.json",
        ] {
            assert!(grammar(name).is_some(), "{name}");
        }
        for name in ["a.sql", "a.xml", "Main.kt", "notes.txt", "Makefile"] {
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
