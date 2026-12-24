//! Reading SQL's words, outside its strings and comments: the warning for statements that destroy
//! data (`warnings`), whether a Postgres statement only reads (`reads`), and where each statement
//! of a script is (`places`). A heuristic over the words, not a parser: a warning to confirm, not
//! a security boundary.

use std::ops::Range;

#[derive(Clone, Debug, PartialEq)]
enum Kind {
    /// A keyword or a name as written: `text` is the word itself.
    Word,
    /// A quoted name ("…", `…` or […]): `text` is the name inside.
    Name,
    Open,
    Close,
    Semi,
    Comma,
    Dot,
    /// A string, a number or anything else.
    Other,
}

#[derive(Clone, Debug)]
struct Tok {
    kind: Kind,
    text: String,
    /// Where it is in the SQL, in bytes.
    at: Range<usize>,
}

impl Tok {
    fn is(&self, word: &str) -> bool {
        self.kind == Kind::Word && self.text.eq_ignore_ascii_case(word)
    }

    fn is_name(&self) -> bool {
        matches!(self.kind, Kind::Word | Kind::Name)
    }
}

fn tokens(sql: &str) -> Vec<Tok> {
    tokens_in(sql, false)
}

/// [`tokens`], with MySQL's own rules when `mysql`: `\` escapes in strings, `#` starts a comment.
fn tokens_in(sql: &str, mysql: bool) -> Vec<Tok> {
    let b: Vec<char> = sql.chars().collect();
    // Each character's byte, and the end.
    let bytes: Vec<usize> = sql
        .char_indices()
        .map(|(i, _)| i)
        .chain([sql.len()])
        .collect();
    let mut out = Vec::new();
    let mut i = 0;
    let tok = |kind, text: String| Tok {
        kind,
        text,
        at: 0..0,
    };
    // Up to the next `end` (doubled, it's part of the text); returns what's between and where
    // after it to go on.
    let quoted = |i: usize, end: char| -> (String, usize) {
        let mut s = String::new();
        let mut j = i + 1;
        while j < b.len() {
            if mysql && b[j] == '\\' && matches!(end, '\'' | '"') {
                s.extend(b.get(j + 1));
                j += 2;
                continue;
            }
            if b[j] == end {
                if end != ']' && b.get(j + 1) == Some(&end) {
                    s.push(end);
                    j += 2;
                    continue;
                }
                return (s, j + 1);
            }
            s.push(b[j]);
            j += 1;
        }
        (s, j.min(b.len()))
    };
    while i < b.len() {
        let c = b[i];
        let (start, had) = (i, out.len());
        match c {
            _ if c.is_whitespace() => i += 1,
            '#' if mysql => {
                while i < b.len() && b[i] != '\n' {
                    i += 1;
                }
            }
            '-' if b.get(i + 1) == Some(&'-') => {
                while i < b.len() && b[i] != '\n' {
                    i += 1;
                }
            }
            '/' if b.get(i + 1) == Some(&'*') => {
                i += 2;
                while i < b.len() && !(b[i] == '*' && b.get(i + 1) == Some(&'/')) {
                    i += 1;
                }
                i += 2;
            }
            '\'' => {
                let (_, j) = quoted(i, '\'');
                out.push(tok(Kind::Other, String::new()));
                i = j;
            }
            '"' | '`' | '[' => {
                let (s, j) = quoted(i, if c == '[' { ']' } else { c });
                out.push(tok(Kind::Name, s));
                i = j;
            }
            '$' => {
                // A Postgres dollar-quoted string ($$…$$, $tag$…$tag$), or a parameter ($1).
                let mut j = i + 1;
                while j < b.len() && (b[j].is_alphanumeric() || b[j] == '_') {
                    j += 1;
                }
                if b.get(j) == Some(&'$') && !b.get(i + 1).is_some_and(|c| c.is_ascii_digit()) {
                    let tag: String = b[i..=j].iter().collect();
                    let tag: Vec<char> = tag.chars().collect();
                    let mut k = j + 1;
                    while k < b.len() && b[k..].iter().take(tag.len()).ne(tag.iter()) {
                        k += 1;
                    }
                    i = (k + tag.len()).min(b.len());
                } else {
                    i = j;
                }
                out.push(tok(Kind::Other, String::new()));
            }
            '(' => {
                out.push(tok(Kind::Open, "(".into()));
                i += 1;
            }
            ')' => {
                out.push(tok(Kind::Close, ")".into()));
                i += 1;
            }
            ';' => {
                out.push(tok(Kind::Semi, ";".into()));
                i += 1;
            }
            ',' => {
                out.push(tok(Kind::Comma, ",".into()));
                i += 1;
            }
            '.' => {
                out.push(tok(Kind::Dot, ".".into()));
                i += 1;
            }
            _ if c.is_alphabetic() || c == '_' => {
                let mut j = i;
                while j < b.len() && (b[j].is_alphanumeric() || b[j] == '_' || b[j] == '$') {
                    j += 1;
                }
                // E'…' and the like: the letter is part of the string that follows.
                if b.get(j) == Some(&'\'') && j - i == 1 {
                    i = j;
                    continue;
                }
                out.push(tok(Kind::Word, b[i..j].iter().collect()));
                i = j;
            }
            _ => {
                let mut j = i + 1;
                if c.is_ascii_digit() {
                    while j < b.len() && (b[j].is_alphanumeric() || b[j] == '.') {
                        j += 1;
                    }
                }
                out.push(tok(Kind::Other, String::new()));
                i = j;
            }
        }
        if out.len() > had {
            out[had].at = bytes[start]..bytes[i];
        }
    }
    out
}

/// The statements, split at semicolons. In CREATE (a trigger's BEGIN … END, a CASE … END) the
/// semicolons inside don't end it; the END of a procedure's IF, LOOP and the like closes no BEGIN.
fn statements(toks: &[Tok]) -> Vec<&[Tok]> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut depth = 0i32;
    for (i, t) in toks.iter().enumerate() {
        let create = toks.get(start).is_some_and(|t| t.is("CREATE"));
        let after_end = i > start && toks[i - 1].is("END");
        let inner_end = || {
            toks.get(i + 1)
                .is_some_and(|n| ["IF", "LOOP", "WHILE", "REPEAT"].iter().any(|w| n.is(w)))
        };
        if create && (t.is("BEGIN") || t.is("CASE") && !after_end) {
            depth += 1;
        } else if create && t.is("END") && !inner_end() {
            depth -= 1;
        } else if t.kind == Kind::Semi && depth <= 0 {
            if i > start {
                out.push(&toks[start..i]);
            }
            start = i + 1;
            depth = 0;
        }
    }
    if start < toks.len() {
        out.push(&toks[start..]);
    }
    out
}

/// Where each statement of `sql` is, in bytes, its semicolon included and the comments before it
/// not. `mysql`: strings and comments are read by MySQL's rules.
pub fn places(sql: &str, mysql: bool) -> Vec<Range<usize>> {
    let toks = tokens_in(sql, mysql);
    statements(&toks)
        .into_iter()
        .map(|st| {
            let (start, end) = (st[0].at.start, st[st.len() - 1].at.end);
            let semi = toks
                .iter()
                .find(|t| t.at.start >= end)
                .filter(|t| t.kind == Kind::Semi);
            start..semi.map_or(end, |t| t.at.end)
        })
        .collect()
}

/// `sql` without its comments and with one space where it had white space, or none beside a comma,
/// a semicolon or inside brackets. Hints (`/*+ … */`, `/*! … */`) stay. `mysql`: whether it's read
/// by MySQL's rules; None: it isn't known, so SQL the two read differently is refused, as leaving
/// out a comment could then leave out code.
pub fn squeezed(sql: &str, mysql: Option<bool>) -> std::result::Result<String, String> {
    let toks = tokens_in(sql, mysql.unwrap_or(false));
    let line = |at: usize| sql[..at].matches('\n').count() + 1;
    if mysql.is_none() {
        let other = tokens_in(sql, true);
        let differs = (0..toks.len().max(other.len()))
            .find(|&i| toks.get(i).map(|t| &t.at) != other.get(i).map(|t| &t.at));
        if let Some(i) = differs {
            let at = [&toks, &other]
                .iter()
                .filter_map(|t| Some(t.get(i)?.at.start))
                .min()
                .unwrap_or(0);
            return Err(format!(
                "Line {}: databases read this differently (a # comment, or a \\ in quotes). \
                 Minify it in a query tab of its database.",
                line(at)
            ));
        }
    }
    let mut out = String::with_capacity(sql.len());
    let mut end = 0;
    for (i, t) in toks.iter().enumerate() {
        let gap = &sql[end..t.at.start];
        let text = &sql[t.at.clone()];
        let tight = |k: &Kind| matches!(k, Kind::Comma | Kind::Semi);
        let before = i.checked_sub(1).map(|i| &toks[i].kind);
        if keeps(gap)? {
            out.push_str(gap);
        } else if gap.is_empty()
            || before.is_none_or(|k| tight(k) || *k == Kind::Open)
            || tight(&t.kind)
            || t.kind == Kind::Close
        {
        } else if gap.contains('\n') && out.ends_with('\'') && text.starts_with('\'') {
            // Postgres joins two strings only when a line break is between them.
            out.push('\n');
        } else {
            out.push(' ');
        }
        out.push_str(text);
        end = t.at.end;
    }
    let rest = &sql[end..];
    if keeps(rest)? {
        out.push_str(rest);
    }
    Ok(out)
}

/// Whether the white space and comments `gap` stay as they are: they hold a hint, or a `--` with
/// no space after it, which MySQL reads as two minus signs.
fn keeps(gap: &str) -> std::result::Result<bool, String> {
    let mut rest = gap;
    while let Some(i) = rest.find(['-', '/', '#']) {
        rest = &rest[i..];
        if let Some(c) = rest.strip_prefix("/*") {
            if c.starts_with(['!', '+']) {
                return Ok(true);
            }
            let n = c
                .find("*/")
                .ok_or("A comment has no closing */.".to_string())?;
            if c[..n].contains("/*") {
                return Err("There's a comment inside a comment, which databases read \
                            differently. Take one out, and minify again."
                    .into());
            }
            rest = &c[n + 2..];
        } else {
            if let Some(c) = rest.strip_prefix("--")
                && !c.is_empty()
                && !c.starts_with(char::is_whitespace)
            {
                return Ok(true);
            }
            rest = &rest[rest.find('\n').unwrap_or(rest.len())..];
        }
    }
    Ok(false)
}

/// A name at `t`, with its schema (`main.notes`), and what follows it.
fn name(t: &[Tok]) -> (String, &[Tok]) {
    let mut parts = Vec::new();
    let mut i = 0;
    while i < t.len() && t[i].is_name() {
        parts.push(t[i].text.clone());
        if t.get(i + 1).is_some_and(|d| d.kind == Kind::Dot) {
            i += 2;
        } else {
            i += 1;
            break;
        }
    }
    (parts.join("."), &t[i.min(t.len())..])
}

/// The names in a list (`a, b, main.c`), stopping at the first thing that isn't one.
fn names(mut t: &[Tok]) -> Vec<String> {
    let mut out = Vec::new();
    loop {
        let (n, rest) = name(t);
        if n.is_empty() {
            break;
        }
        out.push(n);
        match rest.first() {
            Some(c) if c.kind == Kind::Comma => t = &rest[1..],
            _ => break,
        }
    }
    out
}

/// Skips the words given, in order, where they're there.
fn skip<'a>(mut t: &'a [Tok], words: &[&str]) -> &'a [Tok] {
    for w in words {
        if t.first().is_some_and(|x| x.is(w)) {
            t = &t[1..];
        }
    }
    t
}

/// The tokens outside parentheses, with the index of each.
fn top(t: &[Tok]) -> impl Iterator<Item = (usize, &Tok)> {
    let mut depth = 0i32;
    t.iter().enumerate().filter(move |(_, x)| {
        match x.kind {
            Kind::Open => depth += 1,
            Kind::Close => depth -= 1,
            _ => return depth == 0,
        }
        false
    })
}

fn quoted_list(names: &[String]) -> String {
    let q: Vec<String> = names.iter().map(|n| format!("“{n}”")).collect();
    match q.len() {
        0 => String::new(),
        1 => q[0].clone(),
        _ => format!("{} and {}", q[..q.len() - 1].join(", "), q[q.len() - 1]),
    }
}

/// What one statement, from its verb on, destroys.
fn destroys(t: &[Tok], out: &mut Vec<String>) {
    let Some(verb) = t.first() else { return };
    let has_where = || top(t).any(|(_, x)| x.is("WHERE"));
    if verb.is("DROP") {
        const KINDS: &[&str] = &[
            "TABLE",
            "VIEW",
            "INDEX",
            "TRIGGER",
            "SCHEMA",
            "DATABASE",
            "MATERIALIZED",
            "SEQUENCE",
            "FUNCTION",
            "PROCEDURE",
            "TYPE",
            "DOMAIN",
            "EXTENSION",
            "FOREIGN",
            "POLICY",
            "RULE",
        ];
        let mut kind = Vec::new();
        let mut rest = &t[1..];
        while let Some(w) = rest.first().filter(|w| KINDS.iter().any(|k| w.is(k))) {
            kind.push(w.text.to_lowercase());
            rest = &rest[1..];
        }
        let rest = skip(rest, &["CONCURRENTLY"]);
        let rest = skip(rest, &["IF", "EXISTS"]);
        let n = names(rest);
        let kind = if kind.is_empty() {
            "it".to_string()
        } else {
            kind.join(" ")
        };
        out.push(match kind.as_str() {
            "table" => format!(
                "DROP removes table {} and every row in it.",
                quoted_list(&n)
            ),
            "schema" | "database" => format!(
                "DROP removes {kind} {} and everything in it.",
                quoted_list(&n)
            ),
            _ => format!("DROP removes {kind} {}.", quoted_list(&n)),
        });
    } else if verb.is("TRUNCATE") {
        let n = names(skip(&t[1..], &["TABLE", "ONLY"]));
        out.push(format!(
            "TRUNCATE deletes every row of {}.",
            quoted_list(&n)
        ));
    } else if verb.is("DELETE") && !has_where() {
        let (n, _) = name(skip(&t[1..], &["FROM", "ONLY"]));
        out.push(format!("DELETE without WHERE deletes every row of “{n}”."));
    } else if verb.is("UPDATE") && !has_where() {
        let mut rest = &t[1..];
        if rest.first().is_some_and(|w| w.is("OR")) {
            rest = &rest[rest.len().min(2)..];
        }
        let (n, _) = name(skip(rest, &["ONLY"]));
        out.push(format!("UPDATE without WHERE changes every row of “{n}”."));
    } else if verb.is("ALTER") && t.get(1).is_some_and(|w| w.is("TABLE")) {
        let (table, _) = name(skip(&t[2..], &["IF", "EXISTS", "ONLY"]));
        for (i, _) in top(t).filter(|(_, x)| x.is("DROP")) {
            let rest = &t[i + 1..];
            let first = rest.first();
            // ALTER COLUMN … DROP DEFAULT / NOT NULL / EXPRESSION / IDENTITY lose no data.
            if first.is_some_and(|w| {
                w.is("DEFAULT") || w.is("NOT") || w.is("EXPRESSION") || w.is("IDENTITY")
            }) {
                continue;
            }
            if first.is_some_and(|w| w.is("CONSTRAINT")) {
                let (c, _) = name(skip(&rest[1..], &["IF", "EXISTS"]));
                out.push(format!(
                    "ALTER TABLE removes constraint “{c}” from “{table}”."
                ));
            } else {
                let (c, _) = name(skip(rest, &["COLUMN", "IF", "EXISTS"]));
                out.push(format!(
                    "ALTER TABLE removes column “{c}” and its values from “{table}”."
                ));
            }
        }
    }
}

/// What the statements in `sql` would destroy, a sentence each; empty when none would.
pub fn warnings(sql: &str) -> Vec<String> {
    let toks = tokens(sql);
    let mut out = Vec::new();
    for st in statements(&toks) {
        let st = if st[0].is("EXPLAIN") {
            if !st.iter().any(|t| t.is("ANALYZE")) {
                continue;
            }
            match st
                .iter()
                .position(|t| ["DELETE", "UPDATE", "WITH"].iter().any(|w| t.is(w)))
            {
                Some(i) => &st[i..],
                None => continue,
            }
        } else {
            st
        };
        if st[0].is("WITH") {
            // Each part in parentheses that changes rows (Postgres), then the statement itself.
            let mut depth = 0;
            for (i, t) in st.iter().enumerate() {
                match t.kind {
                    Kind::Open => {
                        depth += 1;
                        if st
                            .get(i + 1)
                            .is_some_and(|w| w.is("DELETE") || w.is("UPDATE"))
                        {
                            let mut d = 0;
                            let end = st[i..]
                                .iter()
                                .position(|x| {
                                    match x.kind {
                                        Kind::Open => d += 1,
                                        Kind::Close => d -= 1,
                                        _ => {}
                                    }
                                    d == 0
                                })
                                .map_or(st.len(), |e| i + e);
                            destroys(&st[i + 1..end], &mut out);
                        }
                    }
                    Kind::Close => depth -= 1,
                    _ if depth == 0
                        && ["SELECT", "INSERT", "UPDATE", "DELETE", "MERGE", "VALUES"]
                            .iter()
                            .any(|w| t.is(w)) =>
                    {
                        destroys(&st[i..], &mut out);
                        break;
                    }
                    _ => {}
                }
            }
        } else {
            destroys(st, &mut out);
        }
    }
    out
}

/// Whether a statement only reads, so it can run in a read-only transaction: SELECT, VALUES,
/// TABLE, SHOW and EXPLAIN without ANALYZE, with no word that changes rows anywhere in it (a
/// WITH part that deletes, SELECT … INTO, FOR UPDATE).
pub fn reads(sql: &str) -> bool {
    let toks = tokens(sql);
    let Some(first) = toks.first() else {
        return true;
    };
    let reading = ["SELECT", "VALUES", "TABLE", "SHOW", "EXPLAIN", "WITH"]
        .iter()
        .any(|w| first.is(w));
    let writes = toks.iter().any(|t| {
        [
            "INSERT", "UPDATE", "DELETE", "MERGE", "INTO", "ANALYZE", "CALL",
        ]
        .iter()
        .any(|w| t.is(w))
    });
    reading && !writes
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(sql: &str) -> String {
        let w = warnings(sql);
        assert_eq!(w.len(), 1, "{sql}: {w:?}");
        w[0].clone()
    }

    #[test]
    fn sql_is_squeezed_without_changing_what_it_says() {
        let is = |sql: &str, want: &str| assert_eq!(squeezed(sql, None).unwrap(), want, "{sql}");
        is(
            "-- all\nSELECT a ,  b -- why\nFROM t /* x */ WHERE ( a = 'x  -- y' ) ;\n\nselect 1 ;\n",
            "SELECT a,b FROM t WHERE (a = 'x  -- y');select 1;",
        );
        is("select count (x), 1 - -1", "select count (x),1 - -1");
        is("select 'a'\n  'b'", "select 'a'\n'b'");
        is("select /*+ full(t) */  a", "select /*+ full(t) */  a");
        is("select 5--3\n+1", "select 5--3\n+1");
        is(
            "select $$ -- a\n $$  , 'C:\\dir'",
            "select $$ -- a\n $$,'C:\\dir'",
        );
        is("select a/**/from t", "select a from t");
        is("", "");
        assert_eq!(
            squeezed("select 'it\\'s' # it's\n, 2", Some(true)).unwrap(),
            "select 'it\\'s',2"
        );
        let e = squeezed("select 1,\n'it\\'s', 2 -- '", None).unwrap_err();
        assert!(e.starts_with("Line 2:"), "{e}");
        assert!(squeezed("select 1 # one", None).is_err());
        assert!(squeezed("select /* a /* b */ c */ 1", None).is_err());
        assert!(squeezed("select 1 /* a", None).is_err());
    }

    #[test]
    fn statements_that_destroy_data_are_named() {
        assert_eq!(
            one("drop table if exists main.notes"),
            "DROP removes table “main.notes” and every row in it."
        );
        assert_eq!(
            one("DROP TABLE a, \"b c\";"),
            "DROP removes table “a” and “b c” and every row in it."
        );
        assert_eq!(one("drop index i"), "DROP removes index “i”.");
        assert_eq!(
            one("DROP MATERIALIZED VIEW v"),
            "DROP removes materialized view “v”."
        );
        assert_eq!(
            one("truncate table only t"),
            "TRUNCATE deletes every row of “t”."
        );
        assert_eq!(
            one("DELETE FROM notes"),
            "DELETE without WHERE deletes every row of “notes”."
        );
        assert_eq!(
            one("update or ignore notes set a = (select 1 where true)"),
            "UPDATE without WHERE changes every row of “notes”."
        );
        assert_eq!(
            one("ALTER TABLE t DROP COLUMN c"),
            "ALTER TABLE removes column “c” and its values from “t”."
        );
        assert_eq!(
            one("alter table t drop constraint k"),
            "ALTER TABLE removes constraint “k” from “t”."
        );
        assert_eq!(
            one("WITH gone AS (DELETE FROM t RETURNING *) SELECT * FROM gone"),
            "DELETE without WHERE deletes every row of “t”."
        );
        assert_eq!(
            one("with x as (select 1) delete from t"),
            "DELETE without WHERE deletes every row of “t”."
        );
        assert_eq!(warnings("DELETE FROM a; DROP TABLE b").len(), 2);
    }

    #[test]
    fn statements_that_keep_data_pass() {
        for sql in [
            "DELETE FROM notes WHERE id = 1",
            "UPDATE notes SET title = 'DROP TABLE x' WHERE id = 2",
            "-- DROP TABLE notes\nSELECT 1",
            "/* truncate t */ select 'delete from t'",
            "SELECT $$DROP TABLE x$$",
            "ALTER TABLE t ALTER COLUMN c DROP DEFAULT",
            "ALTER TABLE t ADD COLUMN c TEXT",
            "EXPLAIN DELETE FROM t",
            "CREATE TRIGGER k AFTER INSERT ON t BEGIN DELETE FROM u WHERE id = new.id; END;",
            "INSERT INTO t VALUES (1)",
        ] {
            assert!(warnings(sql).is_empty(), "{sql}: {:?}", warnings(sql));
        }
    }

    #[test]
    fn each_statements_place_is_found() {
        let at = |sql: &str, mysql| -> Vec<String> {
            places(sql, mysql)
                .into_iter()
                .map(|r| sql[r].to_string())
                .collect()
        };
        assert_eq!(
            at(
                "-- é; one\nSELECT 'a;é' ;\n\n;select \"b;\" /* ; */ from t",
                false
            ),
            ["SELECT 'a;é' ;", "select \"b;\" /* ; */ from t"]
        );
        assert_eq!(at("do $x$ a; b $x$; select 1", false).len(), 2);
        let proc = "CREATE PROCEDURE p() BEGIN IF a THEN SELECT 1; END IF; \
                    CASE a WHEN 1 THEN SELECT 2; END CASE; SELECT 3; END;";
        assert_eq!(at(&format!("{proc} SELECT 4"), true), [proc, "SELECT 4"]);
        // MySQL's escapes and comments.
        assert_eq!(
            at(r"select 'it\'s; x'; select 2 # a; b", true),
            [r"select 'it\'s; x';", "select 2"]
        );
        assert!(at("  -- nothing\n", false).is_empty());
        // Never closed.
        assert_eq!(at("select 'a; b", false).len(), 1);
        assert_eq!(at(r"select 'a\", true).len(), 1);
    }

    #[test]
    fn statements_that_only_read_are_known() {
        assert!(reads("select * from t"));
        assert!(reads("  WITH x AS (SELECT 1) SELECT * FROM x"));
        assert!(reads("explain select 1"));
        assert!(reads("select 'insert into'"));
        assert!(!reads("explain analyze delete from t"));
        assert!(!reads(
            "WITH d AS (DELETE FROM t RETURNING *) SELECT * FROM d"
        ));
        assert!(!reads("select * into copy from t"));
        assert!(!reads("select * from t for update"));
        assert!(!reads("insert into t values (1)"));
        assert!(!reads("create table t (a int)"));
    }
}
