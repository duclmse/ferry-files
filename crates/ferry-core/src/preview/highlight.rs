//! Colours for code in the text preview, with syntect's grammars.
//!
//! The preview reads a file a piece at a time, so the parser's state at the end of a piece is kept
//! (a few files' worth) and the next piece goes on from it: a comment or string that spans two
//! pieces stays coloured. Each piece comes back as runs of (kind, bytes), and the UI colours each
//! kind from its theme, so the colours follow light and dark mode.
//!
//! To stay quick: lines longer than `LONG_LINE` are left plain (minified files), colours stop after
//! `COLOUR_MAX` bytes or when a piece takes longer than `BUDGET`. The text is shown before its
//! colours, so the budget only bounds the work.
//!
//! Java, Go, Rust, JavaScript, TypeScript, Python, JSON, TOML and PowerShell are coloured from tree-sitter's
//! grammars instead (`tree`), many times faster. The other languages' are two-face's, the ones
//! `bat` uses, except request files', whose parts are told apart here (`http`, `bruno`,
//! `curl`, `flow`).

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use syntect::parsing::{ParseState, Scope, ScopeStack, SyntaxReference, SyntaxSet};

mod bruno;
mod curl;
mod flow;
mod http;
mod log;
mod tree;
pub use log::{colour_log, is_log};
pub(crate) use tree::parse;
pub use tree::{Grammar, Parsed, TreeColoured, colour_tree, grammar};

/// Lines longer than this stay plain.
const LONG_LINE: usize = 5_000;
/// Colours stop this far into a file.
pub const COLOUR_MAX: u64 = 2 * 1024 * 1024;
/// The most time a piece may take to colour; past it the rest of the file is plain. A grammar's
/// first use compiles its regexes (a Vue file's took 250 ms), and SCSS colours about 80 KB a
/// second, so a 64 KB piece needs most of it.
///
/// Tests get longer: on a busy computer that first use alone took over a second.
const BUDGET: Duration = Duration::from_secs(if cfg!(test) { 60 } else { 1 });
/// How many files' states are kept for their next piece.
const KEPT: usize = 8;

/// What a run of text is, for the UI to colour.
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
    // A fence's backticks and language.
    ("meta.code-fence", Some(Kind::Code)),
    // A diff's lines.
    ("markup.inserted", Some(Kind::Str)),
    ("markup.deleted", Some(Kind::LogError)),
    ("meta.diff.range", Some(Kind::Keyword)),
    ("meta.diff.header", Some(Kind::Comment)),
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
    let set = Arc::new(two_face::syntax::extra_newlines());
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
    let plain = |s: &&SyntaxReference| s.name != "Plain Text";
    // A script with no extension is what its first line says: many grammars list plain words
    // ("build", "help") that are as likely a script's name.
    if !file.contains('.')
        && first_line.starts_with("#!")
        && let Some(s) = ss.find_syntax_by_first_line(first_line).filter(plain)
    {
        return Some(s);
    }
    // Files known by a name that no grammar lists, or lists as another language.
    let by_name = match lower.as_str() {
        "podfile" | "fastfile" => Some("rb"),
        "justfile" | "gnumakefile" => Some("mk"),
        // direnv's, a shell script.
        ".envrc" => Some("sh"),
        ".clang-format" | ".clang-tidy" | ".clangd" | ".prettierrc" | ".yamllint"
        | "pubspec.lock" => Some("yaml"),
        ".npmrc" | ".yarnrc" | ".flake8" | ".pypirc" | ".wslconfig" => Some("ini"),
        ".dockerignore" | ".npmignore" | ".prettierignore" | ".eslintignore" | ".ignore"
        | ".rgignore" | ".fdignore" | "codeowners" => Some("gitignore"),
        n if n == "dockerfile"
            || n == "containerfile"
            || n.starts_with("dockerfile.")
            || n.ends_with(".dockerfile") =>
        {
            Some("Dockerfile")
        }
        n if n == ".env" || n.starts_with(".env.") => Some("env"),
        n if n.starts_with("requirements") && n.ends_with(".txt") => Some("pip"),
        _ => None,
    };
    let ext = file.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase());
    // Extensions no grammar lists, or lists as another language (F#'s .fs is also a shader's).
    // Those without a grammar of their own take the closest one there is: comments, strings and
    // numbers come out right, and most keywords.
    let ext = ext.and_then(|e| {
        Some(match e.as_str() {
            "jsx" | "mjs" | "cjs" => "js".to_string(),
            "json5" => "json".to_string(),
            "fs" => "fsx".to_string(),
            // Objective-C++ has the words of C, C++ and Objective-C.
            "h" => "mm".to_string(),
            "ino" | "cu" | "cuh" | "metal" => "cpp".to_string(),
            "hlsl" | "fx" | "shader" => "glsl".to_string(),
            "s" => "asm".to_string(),
            "vb" | "vbs" | "bas" => "asa".to_string(),
            "command" | "bats" | "ksh" | "mksh" => "sh".to_string(),
            "htm" | "xhtml" | "hbs" | "mustache" | "astro" | "cshtml" | "razor" => {
                "html".to_string()
            }
            "ejs" => "erb".to_string(),
            "eex" | "heex" | "leex" => "html.eex".to_string(),
            "liquid" | "njk" => "twig".to_string(),
            "mdx" | "rmd" | "qmd" => "md".to_string(),
            "opf" | "ncx" | "plist" | "xsl" | "csproj" | "fsproj" | "vbproj" | "vcxproj"
            | "props" | "targets" | "nuspec" | "resx" | "xib" | "storyboard" | "entitlements"
            | "wsdl" | "fb2" | "kml" | "gpx" | "atom" | "xliff" | "xlf" | "iml" => {
                "xml".to_string()
            }
            "cff" | "ksy" => "yaml".to_string(),
            "service" | "socket" | "timer" | "mount" => "ini".to_string(),
            "psql" | "pgsql" | "plsql" => "sql".to_string(),
            "wat" | "wast" => "lisp".to_string(),
            // A manual page, or an old copy ("notes.1"): a page starts with a command.
            n if n.len() == 1
                && n.as_bytes()[0].is_ascii_digit()
                && !first_line.starts_with(['.', '\'']) =>
            {
                return None;
            }
            _ => e,
        })
    });
    by_name
        .and_then(|e| ss.find_syntax_by_extension(e))
        .or_else(|| ss.find_syntax_by_extension(file))
        .or_else(|| ss.find_syntax_by_extension(&lower))
        .or_else(|| ext.and_then(|e| ss.find_syntax_by_extension(&e)))
        .or_else(|| ss.find_syntax_by_first_line(first_line))
        .filter(plain)
}

/// The languages a file can be shown as, whatever its name says: each one's name, and an
/// extension that picks its grammar. Plain text first.
pub const LANGUAGES: &[(&str, &str)] = &[
    ("Plain text", "txt"),
    ("Assembly", "asm"),
    ("AWK", "awk"),
    ("Bash", "sh"),
    ("Batch", "bat"),
    ("BibTeX", "bib"),
    ("Bruno request", "bru"),
    ("C", "c"),
    ("C#", "cs"),
    ("C++", "cpp"),
    ("Clojure", "clj"),
    ("CMake", "cmake"),
    ("CoffeeScript", "coffee"),
    ("Crystal", "cr"),
    ("CSS", "css"),
    ("CSV", "csv"),
    ("curl commands", "curl"),
    ("D", "d"),
    ("Dart", "dart"),
    ("Diff", "diff"),
    ("Dockerfile", "Dockerfile"),
    ("Elixir", "ex"),
    ("Elm", "elm"),
    ("Erlang", "erl"),
    ("F#", "fsx"),
    ("Fish", "fish"),
    ("Fortran", "f90"),
    ("GLSL", "glsl"),
    ("Go", "go"),
    ("GraphQL", "graphql"),
    ("Groovy", "groovy"),
    ("Haskell", "hs"),
    ("HTML", "html"),
    ("HTTP", "http"),
    ("INI", "ini"),
    ("Java", "java"),
    ("JavaScript", "js"),
    ("Jinja", "j2"),
    ("JSON", "json"),
    ("Julia", "jl"),
    ("Kotlin", "kt"),
    ("LaTeX", "tex"),
    ("Less", "less"),
    ("Lisp", "lisp"),
    ("Lua", "lua"),
    ("Makefile", "mk"),
    ("Markdown", "md"),
    ("MATLAB", "matlab"),
    ("nginx", "conf"),
    ("Nim", "nim"),
    ("Nix", "nix"),
    ("Objective-C", "m"),
    ("Objective-C++", "mm"),
    ("OCaml", "ml"),
    ("Pascal", "pas"),
    ("Perl", "pl"),
    ("PHP", "php"),
    ("PowerShell", "ps1"),
    ("Properties", "properties"),
    ("Protobuf", "proto"),
    ("Python", "py"),
    ("R", "r"),
    ("Request flow", "flow"),
    ("reStructuredText", "rst"),
    ("Ruby", "rb"),
    ("Rust", "rs"),
    ("Sass", "sass"),
    ("Scala", "scala"),
    ("SCSS", "scss"),
    ("Solidity", "sol"),
    ("SQL", "sql"),
    ("Svelte", "svelte"),
    ("Swift", "swift"),
    ("Terraform", "tf"),
    ("TOML", "toml"),
    ("TypeScript", "ts"),
    ("TSX", "tsx"),
    ("Vim script", "vim"),
    ("Vue", "vue"),
    ("XML", "xml"),
    ("YAML", "yaml"),
    ("Zig", "zig"),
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
    if let Some((ext, _)) = request_file(name) {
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
    state: LineState,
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
    let mut state = match carried {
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
        Some(c) => c.state,
        None => {
            // From the start; or, when the state was let go of, from here, which may colour this
            // piece wrong until the next line that starts afresh.
            let first = if start == 0 {
                text.lines().next().unwrap_or("")
            } else {
                ""
            };
            let Some(state) = first_state(name, first) else {
                return Colours::default();
            };
            state
        }
    };
    let deadline = Instant::now() + BUDGET;
    let mut kinds = Kinds::new();
    let mut runs: Vec<(u8, u32)> = Vec::new();
    let mut at = 0usize;
    let mut stopped = false;
    for line in text.split_inclusive('\n') {
        if start + at as u64 >= COLOUR_MAX || Instant::now() > deadline {
            stopped = true;
            break;
        }
        if line.len() > LONG_LINE {
            push(&mut runs, Kind::Plain, line.len());
            at += line.len();
            continue;
        }
        if !state.line(line, ss, &mut kinds, &mut runs) {
            stopped = true;
            break;
        }
        at += line.len();
    }
    if stopped {
        push(&mut runs, Kind::Plain, text.len() - at);
    }
    if let Some(n) = next {
        keep(
            Carry {
                key: key.to_string(),
                at: n,
                state,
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
pub struct LineState(Reads);

#[derive(Clone, Debug, PartialEq)]
enum Reads {
    Code(Code),
    Http(Box<http::State>),
    Bruno(Box<bruno::State>),
    Curl(Box<curl::State>),
    Flow(Box<flow::State>),
}

/// For a request file: its extension in `LANGUAGES`, and the state before its first line.
fn request_file(name: &str) -> Option<(&'static str, Reads)> {
    let ext = name.rsplit('/').next()?.rsplit_once('.')?.1;
    Some(match ext.to_ascii_lowercase().as_str() {
        "http" | "rest" => ("http", Reads::Http(Box::default())),
        "bru" => ("bru", Reads::Bruno(Box::default())),
        "curl" => ("curl", Reads::Curl(Box::default())),
        "flow" => ("flow", Reads::Flow(Box::default())),
        _ => return None,
    })
}

/// Where one of syntect's grammars is in a text.
#[derive(Clone, Debug, PartialEq)]
struct Code {
    state: ParseState,
    stack: ScopeStack,
}

/// The kinds of the scopes met so far.
type Kinds = std::collections::HashMap<Scope, Option<Kind>>;

impl LineState {
    /// Colours the next line, given with its break; false when its grammar failed on it, and
    /// nothing was added to `runs`.
    fn line(
        &mut self,
        line: &str,
        ss: &SyntaxSet,
        kinds: &mut Kinds,
        runs: &mut Vec<(u8, u32)>,
    ) -> bool {
        match &mut self.0 {
            Reads::Code(c) => return c.line(line, ss, kinds, runs),
            Reads::Http(r) => r.line(line, ss, kinds, runs),
            Reads::Bruno(r) => r.line(line, ss, kinds, runs),
            Reads::Curl(r) => r.line(line, ss, kinds, runs),
            Reads::Flow(r) => r.line(line, ss, kinds, runs),
        }
        true
    }
}

impl Code {
    fn new(syntax: &SyntaxReference) -> Self {
        Code {
            state: ParseState::new(syntax),
            stack: ScopeStack::new(),
        }
    }

    /// As `LineState::line`.
    fn line(
        &mut self,
        line: &str,
        ss: &SyntaxSet,
        kinds: &mut Kinds,
        runs: &mut Vec<(u8, u32)>,
    ) -> bool {
        let Ok(ops) = self.state.parse_line(line, ss) else {
            return false;
        };
        let mut from = 0;
        for (pos, op) in ops {
            if pos > from {
                push(runs, kind_of(&self.stack, kinds), pos - from);
                from = pos;
            }
            if self.stack.apply(&op).is_err() {
                self.stack = ScopeStack::new();
            }
        }
        push(runs, kind_of(&self.stack, kinds), line.len() - from);
        true
    }
}

/// Adds `len` bytes of `kind` to a line's runs.
fn push(runs: &mut Vec<(u8, u32)>, kind: Kind, len: usize) {
    if len == 0 {
        return;
    }
    match runs.last_mut() {
        Some((k, n)) if *k == kind as u8 => *n += len as u32,
        _ => runs.push((kind as u8, len as u32)),
    }
}

/// Takes the last `len` bytes off a line's runs.
fn cut(runs: &mut Vec<(u8, u32)>, mut len: u32) {
    while len > 0
        && let Some((_, n)) = runs.last_mut()
    {
        let off = len.min(*n);
        *n -= off;
        len -= off;
        if *n == 0 {
            runs.pop();
        }
    }
}

/// The state before the first line of the file `name`; None for plain text.
pub fn first_state(name: &str, first_line: &str) -> Option<LineState> {
    if let Some((_, state)) = request_file(name) {
        return Some(LineState(state));
    }
    let ss = syntaxes();
    let syntax = syntax_for(&ss, name, first_line)?;
    Some(LineState(Reads::Code(Code::new(syntax))))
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
    mut state: LineState,
    lines: &[String],
    old: &[Option<LineState>],
    changed: usize,
) -> LinesColoured {
    let ss = &*syntaxes();
    let mut kinds = Kinds::new();
    let mut out = LinesColoured::default();
    let mut buf = String::new();
    for (i, line) in lines.iter().enumerate() {
        let mut runs: Vec<(u8, u32)> = Vec::new();
        if line.len() > LONG_LINE {
            push(&mut runs, Kind::Plain, line.len());
        } else {
            // The grammars are the ones for lines with their breaks.
            buf.clear();
            buf.push_str(line);
            buf.push('\n');
            if state.line(&buf, ss, &mut kinds, &mut runs) {
                cut(&mut runs, 1);
            } else {
                push(&mut runs, Kind::Plain, line.len());
            }
        }
        out.runs.push(runs);
        let after = state.clone();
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
fn kind_of(stack: &ScopeStack, cache: &mut Kinds) -> Kind {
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
        // Flow's JavaScript, not a flow of requests.
        assert_eq!(language_of("index.js.flow", ""), "js");
        assert_eq!(named_as("a.rs", None), "a.rs");
    }

    use super::*;

    /// Each line's (kind, text) runs.
    pub(super) fn lines_of(name: &str, text: &str) -> Vec<Vec<(Kind, String)>> {
        const KINDS: [Kind; 12] = [
            Kind::Plain,
            Kind::Comment,
            Kind::Str,
            Kind::Number,
            Kind::Keyword,
            Kind::Type,
            Kind::Function,
            Kind::Tag,
            Kind::Attr,
            Kind::Heading,
            Kind::Link,
            Kind::Url,
        ];
        let lines: Vec<String> = text.lines().map(String::from).collect();
        let first = first_state(name, "").expect("coloured");
        let got = colour_lines(first, &lines, &[], usize::MAX);
        let mut out = vec![];
        for (l, runs) in lines.iter().zip(got.runs) {
            let mut at = 0;
            let mut line = vec![];
            for (k, n) in runs {
                let k = *KINDS.iter().find(|x| **x as u8 == k).expect("a kind used");
                line.push((k, l[at..at + n as usize].to_string()));
                at += n as usize;
            }
            assert_eq!(at, l.len(), "{l:?} is covered");
            out.push(line);
        }
        out
    }

    pub(super) fn has(line: &[(Kind, String)], kind: Kind, text: &str) {
        assert!(
            line.iter().any(|(k, t)| *k == kind && t.trim() == text),
            "{text:?} isn't {kind:?} in {line:?}"
        );
    }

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
            Some("TypeScriptReact")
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
        let cases = [
            ("gnumakefile", "Makefile"),
            ("Dockerfile.dev", "Dockerfile"),
            (".env.local", "DotENV"),
            (".envrc", "Bourne Again Shell (bash)"),
            ("Podfile", "Ruby"),
            ("Main.kt", "Kotlin"),
            ("App.swift", "Swift"),
            ("lib.zig", "Zig"),
            ("App.vue", "Vue Component"),
            ("setup.cfg", "INI"),
            (".npmrc", "INI"),
            ("x.service", "INI"),
            ("main.c", "C"),
            ("x.go", "Go"),
            ("x.fs", "F#"),
            ("x.h", "Objective-C++"),
            ("a.scss", "SCSS"),
            ("CMakeLists.txt", "CMake"),
            ("main.tf", "Terraform"),
            ("api.proto", "Protocol Buffer"),
            ("q.graphql", "GraphQL"),
            ("x.jl", "Julia"),
            (".clang-format", "YAML"),
            ("App.csproj", "XML"),
            ("CODEOWNERS", "Git Ignore"),
            ("requirements-dev.txt", "Requirements.txt"),
            ("Jenkinsfile", "Groovy"),
            ("boot.s", "x86_64 Assembly"),
        ];
        for (file, grammar) in cases {
            assert_eq!(name(file).as_deref(), Some(grammar), "{file}");
        }
        // A script's first line says what it is, whatever a grammar lists its name as.
        assert_eq!(
            syntax_for(ss, "a/build", "#!/bin/sh").map(|s| s.name.as_str()),
            Some("Bourne Again Shell (bash)")
        );
        // A digit for an extension is a manual page only when it starts like one.
        assert!(syntax_for(ss, "notes.1", "old notes").is_none());
        assert!(syntax_for(ss, "ls.1", ".TH LS 1").is_some());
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
    fn diffs_scss_and_shell_comments() {
        let diff = "--- a/x\n+++ b/x\n@@ -1 +1 @@\n ctx\n-old\n+new\n";
        let c = colour("t6", "a.diff", 0, diff, None);
        assert_eq!(of_kind(diff, &c, Kind::Comment), ["--- a/x\n+++ b/x\n"]);
        assert_eq!(of_kind(diff, &c, Kind::Keyword), ["@@ -1 +1 @@\n"]);
        assert_eq!(of_kind(diff, &c, Kind::LogError), ["-old\n"]);
        assert_eq!(of_kind(diff, &c, Kind::Str), ["+new\n"]);
        // As CSS, `//` wasn't a comment and its apostrophe opened a string.
        let scss = "// it's\n$c: #fff;\n.a { &:hover { margin: 1px; } }\n";
        let c = colour("t7", "a.scss", 0, scss, None);
        assert_eq!(of_kind(scss, &c, Kind::Comment), ["// it's\n"]);
        assert!(of_kind(scss, &c, Kind::Str).is_empty());
        let fish = "# c\nfunction go\n  echo 'x'\nend\n";
        let c = colour("t8", "a.fish", 0, fish, None);
        assert_eq!(of_kind(fish, &c, Kind::Keyword), ["function", "end"]);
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
