//! Colours for code in the text preview, with syntect's grammars.
//!
//! The preview reads a file a piece at a time, so the parser's state at the end of a piece is kept
//! (a few files' worth) and the next piece goes on from it: a comment or string that spans two
//! pieces stays coloured. Each piece comes back as runs of (kind, bytes); the frontend makes a
//! `<span>` per run, so nothing from the file is ever read as HTML. Kinds are classes, coloured by
//! CSS tokens that follow light and dark mode, not by a fixed theme.
//!
//! To stay quick: lines longer than `LONG_LINE` are left plain (minified files), colours stop after
//! `COLOUR_MAX` bytes or when a piece takes longer than `BUDGET`.
//!
//! Java, Go, Rust, JavaScript, TypeScript, Python and JSON are coloured from tree-sitter's
//! grammars instead (`tree`), many times faster.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use syntect::parsing::{ParseState, Scope, ScopeStack, SyntaxReference, SyntaxSet};

mod log;
mod tree;
pub use log::{colour_log, is_log};
pub use tree::{colour_tree, grammar, Grammar, Parsed, TreeColoured};

/// Lines longer than this stay plain.
const LONG_LINE: usize = 5_000;
/// Colours stop this far into a file.
pub const COLOUR_MAX: u64 = 2 * 1024 * 1024;
/// The most time a piece may take to colour; past it the rest of the file is plain.
const BUDGET: Duration = Duration::from_millis(400);
/// How many files' states are kept for their next piece.
const KEPT: usize = 8;

/// What a run of text is. Its number is what the frontend gets (`tok-…` classes there).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum Kind {
    Plain = 0,
    Comment = 1,
    Str = 2,
    Number = 3,
    Keyword = 4,
    Type = 5,
    Function = 6,
    Tag = 7,
    Attr = 8,
    Heading = 9,
    /// A link's text and brackets.
    Link = 10,
    /// A link's address.
    Url = 11,
    Bold = 12,
    Italic = 13,
    Quote = 14,
    /// A list's bullet or number.
    ListMark = 15,
    /// Code in prose: `inline`, fenced or indented.
    Code = 16,
    /// A log's level: ERROR, FATAL and the like.
    LogError = 17,
    LogWarn = 18,
    LogInfo = 19,
    /// DEBUG, TRACE.
    LogDebug = 20,
    /// A date and time, in a log.
    Time = 21,
}

/// Scope prefixes and their kinds, checked from the innermost scope out. `None` passes the scope
/// over (punctuation inside a comment is still the comment); `Some(Plain)` stops there.
const RULES: &[(&str, Option<Kind>)] = &[
    ("punctuation", None),
    // Markdown (and other markup): a heading's text is its heading, not a name.
    ("entity.name.section", None),
    ("markup.underline.link", Some(Kind::Url)),
    ("meta.link", Some(Kind::Link)),
    ("markup.list.unnumbered.bullet", Some(Kind::ListMark)),
    ("markup.list.numbered.bullet", Some(Kind::ListMark)),
    ("markup.bold", Some(Kind::Bold)),
    ("markup.italic", Some(Kind::Italic)),
    ("markup.quote", Some(Kind::Quote)),
    ("markup.raw", Some(Kind::Code)),
    ("meta.separator", Some(Kind::Comment)),
    ("comment", Some(Kind::Comment)),
    ("string", Some(Kind::Str)),
    ("constant.character.escape", Some(Kind::Str)),
    ("constant.numeric", Some(Kind::Number)),
    ("constant.language", Some(Kind::Number)),
    ("keyword.operator", Some(Kind::Plain)),
    ("keyword", Some(Kind::Keyword)),
    // `fn`, `let`, `class` are storage.type in many grammars: keywords to the eye. Primitive types
    // (`int`, `u8`) are types.
    ("storage.type.primitive", Some(Kind::Type)),
    ("storage", Some(Kind::Keyword)),
    ("entity.name.function", Some(Kind::Function)),
    ("support.function", Some(Kind::Function)),
    ("variable.function", Some(Kind::Function)),
    ("entity.name.tag", Some(Kind::Tag)),
    ("entity.other.attribute-name", Some(Kind::Attr)),
    ("support.type.property-name", Some(Kind::Attr)),
    ("entity.name", Some(Kind::Type)),
    ("support.type", Some(Kind::Type)),
    ("support.class", Some(Kind::Type)),
    ("markup.heading", Some(Kind::Heading)),
];

/// The grammars are let go of after this long unused: they grow by tens of MB as languages are
/// coloured (each grammar's regexes are compiled when first used), and load again in a few ms.
const IDLE: Duration = Duration::from_secs(60);

fn syntaxes() -> Arc<SyntaxSet> {
    static SET: crate::idle::Slot<Arc<SyntaxSet>> = Mutex::new(None);
    let mut s = SET.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((set, used)) = s.as_mut() {
        *used = Instant::now();
        return set.clone();
    }
    let set = Arc::new(SyntaxSet::load_defaults_newlines());
    *s = Some((set.clone(), Instant::now()));
    // Files' parser states go with the grammars; their next pieces start afresh.
    crate::idle::drop_when_idle(&SET, IDLE, || {
        kept().lock().unwrap_or_else(|e| e.into_inner()).clear()
    });
    set
}

/// The grammar for a file, by its name, then its extension, then its first line (`#!/bin/sh`).
/// None for plain text.
fn syntax_for<'a>(ss: &'a SyntaxSet, name: &str, first_line: &str) -> Option<&'a SyntaxReference> {
    let file = name.rsplit('/').next().unwrap_or(name);
    let lower = file.to_ascii_lowercase();
    // Files known by name that no grammar lists.
    let by_name = match lower.as_str() {
        "podfile" | "fastfile" => Some("rb"),
        "justfile" | "gnumakefile" => Some("mk"),
        ".zshrc" | ".zprofile" | ".zshenv" | ".envrc" => Some("sh"),
        n if n == "dockerfile"
            || n == "containerfile"
            || n.starts_with("dockerfile.")
            || n.ends_with(".dockerfile") =>
        {
            Some("sh")
        }
        n if n == ".env" || n.starts_with(".env.") => Some("sh"),
        _ => None,
    };
    let ext = file.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase());
    // Languages without a grammar of their own take the closest one there is: comments, strings and
    // numbers come out right, and most keywords.
    let ext = ext.map(|e| match e.as_str() {
        "ts" | "tsx" | "mts" | "cts" | "jsx" | "mjs" | "cjs" => "js".to_string(),
        "jsonc" | "json5" | "webmanifest" => "json".to_string(),
        "kt" | "kts" | "dart" | "proto" => "java".to_string(),
        "swift" => "go".to_string(),
        "zig" => "rs".to_string(),
        "nim" | "jl" => "py".to_string(),
        "ex" | "exs" => "rb".to_string(),
        "fs" | "fsx" | "fsi" => "ml".to_string(),
        "cljs" | "cljc" | "edn" => "clj".to_string(),
        "sc" => "scala".to_string(),
        "ino" => "cpp".to_string(),
        "zsh" | "fish" | "command" | "ps1" | "psm1" | "env" => "sh".to_string(),
        "scss" | "less" => "css".to_string(),
        "htm" | "xhtml" | "vue" | "svelte" => "html".to_string(),
        "opf" | "ncx" | "svg" | "plist" | "xsl" => "xml".to_string(),
        "toml" | "ini" | "cfg" => "properties".to_string(),
        _ => e,
    });
    by_name
        .and_then(|e| ss.find_syntax_by_extension(e))
        .or_else(|| ss.find_syntax_by_extension(file))
        .or_else(|| ss.find_syntax_by_extension(&lower))
        .or_else(|| ext.and_then(|e| ss.find_syntax_by_extension(&e)))
        .or_else(|| ss.find_syntax_by_first_line(first_line))
        .filter(|s| s.name != "Plain Text")
}

/// The languages a file can be shown as, whatever its name says: each one's name, and an
/// extension that picks its grammar. Plain text first.
pub const LANGUAGES: &[(&str, &str)] = &[
    ("Plain text", "txt"),
    ("Bash", "sh"),
    ("Batch", "bat"),
    ("C", "c"),
    ("C#", "cs"),
    ("C++", "cpp"),
    ("Clojure", "clj"),
    ("CSS", "css"),
    ("D", "d"),
    ("Diff", "diff"),
    ("Erlang", "erl"),
    ("Go", "go"),
    ("Groovy", "groovy"),
    ("Haskell", "hs"),
    ("HTML", "html"),
    ("Java", "java"),
    ("JavaScript", "js"),
    ("JSON", "json"),
    ("LaTeX", "tex"),
    ("Lisp", "lisp"),
    ("Lua", "lua"),
    ("Makefile", "mk"),
    ("Markdown", "md"),
    ("Objective-C", "m"),
    ("OCaml", "ml"),
    ("Pascal", "pas"),
    ("Perl", "pl"),
    ("PHP", "php"),
    ("Properties, TOML, INI", "properties"),
    ("Python", "py"),
    ("R", "r"),
    ("Ruby", "rb"),
    ("Rust", "rs"),
    ("Scala", "scala"),
    ("SQL", "sql"),
    ("TypeScript", "ts"),
    ("TSX", "tsx"),
    ("XML", "xml"),
    ("YAML", "yaml"),
];

/// The name to colour a file named `name` by when it's shown as the language with extension
/// `lang` (from `LANGUAGES`): a name with that extension alone. None: its own.
pub fn named_as(name: &str, lang: Option<&str>) -> String {
    match lang {
        Some(ext) => format!("as-language.{ext}"),
        None => name.to_string(),
    }
}

/// Which of `LANGUAGES` a file named `name` is coloured as, by its name, then its first line
/// (its extension in `LANGUAGES`); "txt" when it's plain, or its language isn't listed.
pub fn language_of(name: &str, first_line: &str) -> &'static str {
    if let Some(ext) = tree::language(name) {
        return ext;
    }
    let ss = syntaxes();
    let Some(found) = syntax_for(&ss, name, first_line) else {
        return "txt";
    };
    LANGUAGES
        .iter()
        .find(|(_, ext)| {
            ss.find_syntax_by_extension(ext)
                .is_some_and(|s| s.name == found.name)
        })
        .map_or("txt", |(_, ext)| ext)
}

/// A file's parser where its last piece stopped.
struct Carry {
    key: String,
    at: u64,
    state: ParseState,
    stack: ScopeStack,
    /// Colours stopped (too far in, or too slow): the rest is plain.
    stopped: bool,
}

fn kept() -> &'static Mutex<Vec<Carry>> {
    static KEPT_STATES: Mutex<Vec<Carry>> = Mutex::new(Vec::new());
    &KEPT_STATES
}

/// A piece's colours.
#[derive(Debug, Default, PartialEq)]
pub struct Colours {
    /// (kind, bytes) runs covering the whole piece; None when it's plain.
    pub runs: Option<Vec<(u8, u32)>>,
    /// Colours stopped in this piece; the rest of the file is plain.
    pub stopped: bool,
}

/// Colours `text`, the piece of the file `name` from byte `start`; `next` is where the next piece
/// starts, if there is one. `key` names the file (device, path), to find the state its last piece
/// left.
pub fn colour(key: &str, name: &str, start: u64, text: &str, next: Option<u64>) -> Colours {
    if let Some(g) = tree::grammar(name) {
        return colour_with_tree(g, key, start, text, next);
    }
    let ss = &*syntaxes();
    let carried = {
        let mut kept = kept().lock().unwrap_or_else(|e| e.into_inner());
        kept.iter()
            .position(|c| c.key == key && c.at == start)
            .map(|i| kept.remove(i))
    };
    let (mut state, mut stack) = match carried {
        Some(c) if c.stopped => {
            keep(
                Carry {
                    at: next.unwrap_or(c.at),
                    ..c
                },
                next.is_some(),
            );
            return Colours::default();
        }
        Some(c) => (c.state, c.stack),
        None => {
            // From the start; or, when the state was let go of, from here, which may colour this
            // piece wrong until the next line that starts afresh.
            let first = if start == 0 {
                text.lines().next().unwrap_or("")
            } else {
                ""
            };
            let Some(syntax) = syntax_for(ss, name, first) else {
                return Colours::default();
            };
            (ParseState::new(syntax), ScopeStack::new())
        }
    };
    let deadline = Instant::now() + BUDGET;
    let mut kinds = std::collections::HashMap::<Scope, Option<Kind>>::new();
    let mut runs: Vec<(u8, u32)> = Vec::new();
    let mut push = |kind: Kind, len: usize| {
        if len == 0 {
            return;
        }
        match runs.last_mut() {
            Some((k, n)) if *k == kind as u8 => *n += len as u32,
            _ => runs.push((kind as u8, len as u32)),
        }
    };
    let mut at = 0usize;
    let mut stopped = false;
    for line in text.split_inclusive('\n') {
        if start + at as u64 >= COLOUR_MAX || Instant::now() > deadline {
            stopped = true;
            break;
        }
        if line.len() > LONG_LINE {
            push(Kind::Plain, line.len());
            at += line.len();
            continue;
        }
        let Ok(ops) = state.parse_line(line, ss) else {
            stopped = true;
            break;
        };
        let mut from = 0;
        for (pos, op) in ops {
            if pos > from {
                push(kind_of(&stack, &mut kinds), pos - from);
                from = pos;
            }
            if stack.apply(&op).is_err() {
                stack = ScopeStack::new();
            }
        }
        push(kind_of(&stack, &mut kinds), line.len() - from);
        at += line.len();
    }
    if stopped {
        push(Kind::Plain, text.len() - at);
    }
    if let Some(n) = next {
        keep(
            Carry {
                key: key.to_string(),
                at: n,
                state,
                stack,
                stopped,
            },
            true,
        );
    }
    let plain = runs.iter().all(|(k, _)| *k == Kind::Plain as u8);
    Colours {
        runs: (!plain).then_some(runs),
        stopped,
    }
}

/// A parser's state at the start of a line. The editor keeps one for each line, so after an edit
/// it colours from the edited line on, and stops at the first line whose state is what it was:
/// the lines after it keep their colours.
#[derive(Clone, Debug, PartialEq)]
pub struct LineState {
    state: ParseState,
    stack: ScopeStack,
}

/// The state before the first line of the file `name`; None for plain text.
pub fn first_state(name: &str, first_line: &str) -> Option<LineState> {
    let ss = syntaxes();
    let syntax = syntax_for(&ss, name, first_line)?;
    Some(LineState {
        state: ParseState::new(syntax),
        stack: ScopeStack::new(),
    })
}

/// Lines coloured by `colour_lines`.
#[derive(Debug, Default)]
pub struct LinesColoured {
    /// Each line's (kind, bytes) runs, covering the line without its break.
    pub runs: Vec<Vec<(u8, u32)>>,
    /// The state after each line coloured: the one before the next line.
    pub after: Vec<LineState>,
    /// Stopped early: after the last line coloured, the state is the one `old` had there, so
    /// the lines below are coloured as they were.
    pub met: bool,
}

/// Colours `lines` (without their breaks) from `state`, the one before the first. `old[i]` is the
/// state kept before `lines[i + 1]` by an earlier colouring; once past `lines[changed]` (the last
/// line that may have changed), colouring stops at the first line whose state after it is the
/// same as the old one.
pub fn colour_lines(
    state: LineState,
    lines: &[String],
    old: &[Option<LineState>],
    changed: usize,
) -> LinesColoured {
    let ss = &*syntaxes();
    let LineState {
        mut state,
        mut stack,
    } = state;
    let mut kinds = std::collections::HashMap::<Scope, Option<Kind>>::new();
    let mut out = LinesColoured::default();
    let mut buf = String::new();
    for (i, line) in lines.iter().enumerate() {
        let mut runs: Vec<(u8, u32)> = Vec::new();
        let mut push = |kind: Kind, len: usize| {
            if len == 0 {
                return;
            }
            match runs.last_mut() {
                Some((k, n)) if *k == kind as u8 => *n += len as u32,
                _ => runs.push((kind as u8, len as u32)),
            }
        };
        if line.len() > LONG_LINE {
            push(Kind::Plain, line.len());
        } else {
            // The grammars are the ones for lines with their breaks.
            buf.clear();
            buf.push_str(line);
            buf.push('\n');
            match state.parse_line(&buf, ss) {
                Ok(ops) => {
                    let mut from = 0;
                    for (pos, op) in ops {
                        let pos = pos.min(line.len());
                        if pos > from {
                            push(kind_of(&stack, &mut kinds), pos - from);
                            from = pos;
                        }
                        if stack.apply(&op).is_err() {
                            stack = ScopeStack::new();
                        }
                    }
                    push(kind_of(&stack, &mut kinds), line.len() - from);
                }
                Err(_) => push(Kind::Plain, line.len()),
            }
        }
        out.runs.push(runs);
        let after = LineState {
            state: state.clone(),
            stack: stack.clone(),
        };
        let met = i >= changed && old.get(i).and_then(|o| o.as_ref()) == Some(&after);
        out.after.push(after);
        if met {
            out.met = true;
            break;
        }
    }
    out
}

/// A file's text so far and its tree where its last piece stopped; None when colours stopped.
type TreeCarry = (String, u64, Option<tree::Carried>);

/// How many files' trees are kept for their next piece: each holds the text read so far.
const KEPT_TREES: usize = 3;

/// `colour` for a language tree-sitter parses: each piece is parsed after the text before it.
fn colour_with_tree(
    g: &'static Grammar,
    key: &str,
    start: u64,
    text: &str,
    next: Option<u64>,
) -> Colours {
    static KEPT: Mutex<Vec<TreeCarry>> = Mutex::new(Vec::new());
    let keep = |at: u64, c: Option<tree::Carried>| {
        let mut kept = KEPT.lock().unwrap_or_else(|e| e.into_inner());
        kept.retain(|k| k.0 != key);
        if kept.len() >= KEPT_TREES {
            kept.remove(0);
        }
        kept.push((key.to_string(), at, c));
    };
    let found = {
        let mut kept = KEPT.lock().unwrap_or_else(|e| e.into_inner());
        kept.iter()
            .position(|k| k.0 == key && k.1 == start)
            .map(|i| kept.remove(i))
    };
    let carried = match found {
        Some((_, _, None)) => {
            if let Some(n) = next {
                keep(n, None);
            }
            return Colours::default();
        }
        Some((_, _, c)) => c,
        None => None,
    };
    if start >= COLOUR_MAX {
        if let Some(n) = next {
            keep(n, None);
        }
        return Colours {
            runs: None,
            stopped: true,
        };
    }
    let Some((runs, c)) = tree::colour_piece(g, carried, text) else {
        return Colours::default();
    };
    if let Some(n) = next {
        keep(n, Some(c));
    }
    let plain = runs.iter().all(|(k, _)| *k == Kind::Plain as u8);
    Colours {
        runs: (!plain).then_some(runs),
        stopped: false,
    }
}

fn keep(c: Carry, more: bool) {
    if !more {
        return;
    }
    let mut kept = kept().lock().unwrap_or_else(|e| e.into_inner());
    kept.retain(|k| k.key != c.key);
    if kept.len() >= KEPT {
        kept.remove(0);
    }
    kept.push(c);
}

/// The kind of text under `stack`: the innermost scope a rule names.
fn kind_of(stack: &ScopeStack, cache: &mut std::collections::HashMap<Scope, Option<Kind>>) -> Kind {
    for scope in stack.as_slice().iter().rev() {
        let rule = *cache.entry(*scope).or_insert_with(|| {
            let name = scope.build_string();
            RULES
                .iter()
                .find(|(p, _)| name == *p || name.starts_with(&format!("{p}.")))
                .and_then(|(_, k)| *k)
        });
        if let Some(k) = rule {
            return k;
        }
    }
    Kind::Plain
}

#[cfg(test)]
mod tests {
    #[test]
    fn every_language_listed_has_its_colours() {
        for (label, ext) in LANGUAGES.iter().skip(1) {
            let name = named_as("whatever.txt", Some(ext));
            let coloured = tree::grammar(&name).is_some() || first_state(&name, "").is_some();
            assert!(coloured, "{label} (.{ext}) has no grammar");
            assert_eq!(language_of(&name, ""), *ext, "{label}");
        }
        assert_eq!(language_of("notes.txt", ""), "txt");
        assert_eq!(language_of("run", "#!/bin/sh"), "sh");
        assert_eq!(named_as("a.rs", None), "a.rs");
    }

    use super::*;

    /// The text of each run of a kind.
    fn of_kind(text: &str, c: &Colours, kind: Kind) -> Vec<String> {
        let mut at = 0;
        let mut out = vec![];
        for (k, n) in c.runs.as_ref().expect("coloured") {
            let s = &text[at..at + *n as usize];
            if *k == kind as u8 {
                out.push(s.to_string());
            }
            at += *n as usize;
        }
        assert_eq!(at, text.len(), "runs cover the piece");
        out
    }

    #[test]
    fn colours_by_name_extension_and_first_line() {
        let ss = &*syntaxes();
        assert_eq!(
            syntax_for(ss, "a/main.rs", "").map(|s| s.name.as_str()),
            Some("Rust")
        );
        assert_eq!(
            syntax_for(ss, "App.TSX", "").map(|s| s.name.as_str()),
            Some("JavaScript")
        );
        assert_eq!(
            syntax_for(ss, "Makefile", "").map(|s| s.name.as_str()),
            Some("Makefile")
        );
        assert_eq!(
            syntax_for(ss, "run", "#!/usr/bin/env python3").map(|s| s.name.as_str()),
            Some("Python")
        );
        assert!(syntax_for(ss, "notes.txt", "hello").is_none());
        let name = |n: &str| syntax_for(ss, n, "").map(|s| s.name.clone());
        assert_eq!(name("gnumakefile").as_deref(), Some("Makefile"));
        assert_eq!(
            name("Dockerfile.dev").as_deref(),
            Some("Bourne Again Shell (bash)")
        );
        assert_eq!(
            name(".env.local").as_deref(),
            Some("Bourne Again Shell (bash)")
        );
        assert_eq!(name("Podfile").as_deref(), Some("Ruby"));
        assert_eq!(name("Main.kt").as_deref(), Some("Java"));
        assert_eq!(name("lib.zig").as_deref(), Some("Rust"));
        assert_eq!(name("App.vue").as_deref(), Some("HTML"));
        assert_eq!(name("Cargo.toml").as_deref(), Some("Java Properties"));
        assert_eq!(name("main.c").as_deref(), Some("C"));
        assert_eq!(name("x.go").as_deref(), Some("Go"));
        assert_eq!(
            colour("t1", "notes.txt", 0, "hello\n", None),
            Colours::default()
        );
    }

    #[test]
    fn a_comment_goes_on_into_the_next_piece() {
        // In C, which syntect colours; tree-sitter's languages have the test in `tree`.
        let a = "int main() {\n/* one\n";
        let b = "two */ int x = 1;\n}\n";
        let ca = colour("t2", "x.c", 0, a, Some(a.len() as u64));
        assert_eq!(of_kind(a, &ca, Kind::Comment), ["/* one\n"]);
        let cb = colour("t2", "x.c", a.len() as u64, b, None);
        assert_eq!(of_kind(b, &cb, Kind::Comment), ["two */"]);
        assert_eq!(of_kind(b, &cb, Kind::Number), ["1"]);
    }

    #[test]
    fn markdown_lists_links_and_code() {
        let md = "# Title\n\n- item **bold** and *it*\n1. one `code` x\n\n[text](http://a.b) <http://c.d>\n\n```\nfn x() {}\n```\n\n> said\n";
        // Once first, so the grammar's first use (its regexes compiled) isn't counted against
        // the time a piece may take.
        colour("t5-warm", "a.md", 0, md, None);
        let c = colour("t5", "a.md", 0, md, None);
        assert_eq!(of_kind(md, &c, Kind::Heading), ["# Title\n"]);
        assert_eq!(of_kind(md, &c, Kind::ListMark), ["-", "1."]);
        assert_eq!(of_kind(md, &c, Kind::Bold), ["**bold**"]);
        assert_eq!(of_kind(md, &c, Kind::Italic), ["*it*"]);
        assert_eq!(
            of_kind(md, &c, Kind::Code),
            ["`code`", "```\nfn x() {}\n```\n"]
        );
        assert_eq!(of_kind(md, &c, Kind::Link), ["[text](", ")", "<", ">"]);
        assert_eq!(of_kind(md, &c, Kind::Url), ["http://a.b", "http://c.d"]);
        assert_eq!(of_kind(md, &c, Kind::Quote), ["> said\n"]);
    }

    #[test]
    fn long_lines_stay_plain_and_colours_stop_far_in() {
        let long = format!("s = \"{}\"\nn = 2\n", "x".repeat(LONG_LINE));
        let c = colour("t3", "x.rb", 0, &long, None);
        let first = long.find('\n').unwrap() + 1;
        let (k, n) = c.runs.as_ref().unwrap()[0];
        assert_eq!(k, Kind::Plain as u8);
        assert!(n as usize >= first);
        assert_eq!(of_kind(&long, &c, Kind::Number), ["2"]);
        // Past the limit: plain, said once, and later pieces plain too.
        let c = colour(
            "t4",
            "x.js",
            COLOUR_MAX,
            "let n = 2;\n",
            Some(COLOUR_MAX + 11),
        );
        assert_eq!(
            c,
            Colours {
                runs: None,
                stopped: true
            }
        );
        assert_eq!(
            colour("t4", "x.js", COLOUR_MAX + 11, "let n = 2;\n", None),
            Colours::default()
        );
    }

    #[test]
    fn lines_are_coloured_again_only_as_far_as_an_edit_reaches() {
        let mut lines: Vec<String> = ["fn a() {}", "let x = 1;", "let y = 2;", "let z = 3;"]
            .iter()
            .map(|l| l.to_string())
            .collect();
        let first = first_state("a.rs", &lines[0]).expect("Rust has a grammar");
        // (The editor colours Rust with tree-sitter; syntect's states are tested here with it.)
        assert!(first_state("a.txt", "hello").is_none());
        let all = colour_lines(first.clone(), &lines, &[], usize::MAX);
        assert!(!all.met);
        assert_eq!(all.runs.len(), 4);
        // Each line's runs cover it, without its break.
        for (l, r) in lines.iter().zip(&all.runs) {
            assert_eq!(r.iter().map(|(_, n)| *n as usize).sum::<usize>(), l.len());
        }
        let old: Vec<Option<LineState>> = all.after.iter().cloned().map(Some).collect();
        // A change inside line 1 leaves the state after it as it was: one line is coloured.
        lines[1] = "let x = 42;".into();
        let again = colour_lines(all.after[0].clone(), &lines[1..], &old[1..], 0);
        assert!(again.met);
        assert_eq!(again.runs.len(), 1);
        // Opening a comment changes the lines below it, so they're coloured too.
        lines[1] = "/* let x = 42;".into();
        let again = colour_lines(all.after[0].clone(), &lines[1..], &old[1..], 0);
        assert!(!again.met);
        assert_eq!(again.runs.len(), 3);
        assert!(again.runs[2].iter().all(|(k, _)| *k == Kind::Comment as u8));
    }
}
