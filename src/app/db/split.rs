//! Splitting typed SQL into statements, for Run (the statement at the cursor) and Run all. It
//! knows enough SQL to find the `;`s that end statements: not those in quotes ('…', "…", `…`,
//! […], Postgres's $tag$…$tag$), in comments (-- and /* */), or inside a trigger's BEGIN … END.

use std::ops::Range;

/// The statements in `sql`, as byte ranges without their `;` and the space around them. Empty
/// statements (`;;`, only comments) are left out.
pub(crate) fn statements(sql: &str) -> Vec<Range<usize>> {
    let b = sql.as_bytes();
    let mut out = vec![];
    let mut start = 0;
    let mut i = 0;
    // In a CREATE TRIGGER: how deep in BEGIN/CASE … END, so its inner `;`s don't end it.
    let mut words: Vec<String> = vec![];
    let mut depth = 0usize;
    let push = |out: &mut Vec<Range<usize>>, from: usize, to: usize| {
        if let Some(r) = trimmed(sql, from, to) {
            out.push(r);
        }
    };
    while i < b.len() {
        let c = b[i];
        match c {
            b'\'' | b'"' | b'`' => i = past_quote(b, i, c),
            b'[' => {
                i = b[i..]
                    .iter()
                    .position(|&x| x == b']')
                    .map_or(b.len(), |n| i + n + 1)
            }
            b'-' if b.get(i + 1) == Some(&b'-') => {
                i = b[i..]
                    .iter()
                    .position(|&x| x == b'\n')
                    .map_or(b.len(), |n| i + n + 1)
            }
            b'/' if b.get(i + 1) == Some(&b'*') => {
                i = sql[i + 2..].find("*/").map_or(b.len(), |n| i + 2 + n + 2)
            }
            b'$' => i = past_dollar(sql, i),
            b';' if depth == 0 => {
                push(&mut out, start, i);
                start = i + 1;
                words.clear();
                i += 1;
            }
            c if c.is_ascii_alphabetic() || c == b'_' => {
                let end = b[i..]
                    .iter()
                    .position(|&x| !(x.is_ascii_alphanumeric() || x == b'_' || x == b'$'))
                    .map_or(b.len(), |n| i + n);
                let w = sql[i..end].to_ascii_uppercase();
                if words.len() < 4 {
                    words.push(w.clone());
                }
                if is_trigger(&words) {
                    match w.as_str() {
                        "BEGIN" | "CASE" => depth += 1,
                        "END" => depth = depth.saturating_sub(1),
                        _ => {}
                    }
                }
                i = end;
            }
            _ => i += 1,
        }
    }
    push(&mut out, start, b.len());
    out
}

/// The statement to run for a cursor at byte `at`: the one it's in, or else the one before it
/// (just after its `;`, or on the blank lines after it), or else the first after it.
pub(crate) fn statement_at(sql: &str, at: usize) -> Option<Range<usize>> {
    let all = statements(sql);
    all.iter()
        .find(|r| r.start <= at && at <= r.end)
        .or_else(|| all.iter().rev().find(|r| r.end <= at))
        .or_else(|| all.first())
        .cloned()
}

/// The line `at` is on, from 1.
pub(crate) fn line_of(sql: &str, at: usize) -> usize {
    sql[..at.min(sql.len())].matches('\n').count() + 1
}

/// CREATE [TEMP|TEMPORARY] TRIGGER.
fn is_trigger(words: &[String]) -> bool {
    match words {
        [c, t, ..] if c == "CREATE" && t == "TRIGGER" => true,
        [c, tmp, t, ..] if c == "CREATE" && (tmp == "TEMP" || tmp == "TEMPORARY") => t == "TRIGGER",
        _ => false,
    }
}

/// Past a quote that opens at `i`; a doubled quote mark inside is part of it.
fn past_quote(b: &[u8], mut i: usize, q: u8) -> usize {
    i += 1;
    while i < b.len() {
        if b[i] == q {
            if b.get(i + 1) == Some(&q) {
                i += 2;
                continue;
            }
            return i + 1;
        }
        i += 1;
    }
    b.len()
}

/// Past a Postgres dollar quote ($$…$$ or $tag$…$tag$) at `i`; a `$1` parameter is only itself.
fn past_dollar(sql: &str, i: usize) -> usize {
    let b = sql.as_bytes();
    let tag_end = b[i + 1..]
        .iter()
        .position(|&x| !(x.is_ascii_alphanumeric() || x == b'_'))
        .map(|n| i + 1 + n);
    match tag_end {
        Some(e) if b[e] == b'$' && !b.get(i + 1).is_some_and(u8::is_ascii_digit) => {
            let tag = &sql[i..=e];
            sql[e + 1..]
                .find(tag)
                .map_or(b.len(), |n| e + 1 + n + tag.len())
        }
        _ => i + 1,
    }
}

/// `from..to` without the space and comments around it; None when nothing else is left.
fn trimmed(sql: &str, from: usize, to: usize) -> Option<Range<usize>> {
    let mut a = from;
    loop {
        let rest = &sql[a..to];
        let t = rest.trim_start();
        a += rest.len() - t.len();
        if t.starts_with("--") {
            a += t.find('\n').map_or(t.len(), |n| n + 1);
        } else if t.starts_with("/*") {
            a += t.find("*/").map_or(t.len(), |n| n + 2);
        } else {
            break;
        }
    }
    let z = a + sql[a..to].trim_end().len();
    (z > a).then_some(a..z)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(sql: &str) -> Vec<&str> {
        statements(sql).into_iter().map(|r| &sql[r]).collect()
    }

    #[test]
    fn splits_at_semicolons_outside_quotes_and_comments() {
        let sql = "SELECT 'a;b', \"c;d\", `e;f`, [g;h];\n-- one; two\nSELECT 2 /* x; y */ ;\n\n";
        assert_eq!(
            texts(sql),
            ["SELECT 'a;b', \"c;d\", `e;f`, [g;h]", "SELECT 2 /* x; y */"]
        );
        assert_eq!(
            texts("SELECT 'it''s; here'; SELECT 3"),
            ["SELECT 'it''s; here'", "SELECT 3"]
        );
        assert!(texts(" ;; -- nothing\n").is_empty());
    }

    #[test]
    fn a_trigger_body_is_one_statement() {
        let sql = "CREATE TEMP TRIGGER t AFTER INSERT ON a BEGIN\n  UPDATE b SET n = CASE WHEN 1 THEN 2 ELSE 3 END;\n  DELETE FROM c;\nEND;\nBEGIN; COMMIT;";
        let t = texts(sql);
        assert_eq!(t.len(), 3, "{t:?}");
        assert!(t[0].starts_with("CREATE TEMP TRIGGER") && t[0].ends_with("END"));
        assert_eq!(&t[1..], ["BEGIN", "COMMIT"]);
    }

    #[test]
    fn dollar_quotes_hold_semicolons_and_parameters_do_not_open_them() {
        let sql = "CREATE FUNCTION f() RETURNS int AS $body$ SELECT 1; $body$ LANGUAGE sql; SELECT $1, $$a;b$$;";
        assert_eq!(
            texts(sql),
            [
                "CREATE FUNCTION f() RETURNS int AS $body$ SELECT 1; $body$ LANGUAGE sql",
                "SELECT $1, $$a;b$$"
            ]
        );
    }

    #[test]
    fn the_statement_at_the_cursor() {
        let sql = "SELECT 1;\n\nSELECT 2;\n";
        let at = |i| statement_at(sql, i).map(|r| &sql[r]);
        assert_eq!(at(0), Some("SELECT 1"));
        assert_eq!(at(9), Some("SELECT 1"), "just after its ;");
        assert_eq!(at(10), Some("SELECT 1"), "on the blank line after it");
        assert_eq!(at(14), Some("SELECT 2"));
        assert_eq!(at(sql.len()), Some("SELECT 2"));
        assert_eq!(statement_at("  ", 0), None);
        assert_eq!(line_of(sql, 11), 3);
    }

    #[test]
    fn leading_comments_are_not_part_of_the_statement() {
        assert_eq!(texts("-- note\n/* more */ SELECT 1"), ["SELECT 1"]);
    }
}
