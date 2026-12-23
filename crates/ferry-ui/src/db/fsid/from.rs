//! A SELECT typed without its FROM (`SELECT name WHERE name LIKE '%.txt'`): what's asked can only
//! be the files, so the table is filled in.

/// `sql` with `FROM table` in each outermost SELECT that has none; None when there's nothing to
/// fill in. `table` is written as it is (quoted already). No line is added, so an error's line is
/// still the one typed. Selects in parentheses are left as they are.
pub fn filled_in(sql: &str, table: &str) -> Option<String> {
    /// The words that can follow a SELECT's columns, or its FROM.
    const AFTER: [&str; 9] = [
        "WHERE",
        "GROUP",
        "HAVING",
        "WINDOW",
        "ORDER",
        "LIMIT",
        "UNION",
        "INTERSECT",
        "EXCEPT",
    ];
    let b = sql.as_bytes();
    // Where the FROMs go, and whether a SELECT is still without one.
    let mut gaps = vec![];
    let mut open = false;
    let mut depth = 0usize;
    // The end of the last token, so what's filled in isn't put in a comment.
    let (mut i, mut end) = (0, 0);
    let mut before = "";
    while i < b.len() {
        let start = i;
        let mut word = "";
        match b[i] {
            c if c.is_ascii_whitespace() => {
                i += 1;
                continue;
            }
            b'-' if b.get(i + 1) == Some(&b'-') => {
                i = sql[i..].find('\n').map_or(b.len(), |n| i + n);
                continue;
            }
            b'/' if b.get(i + 1) == Some(&b'*') => {
                i = sql[i + 2..].find("*/").map_or(b.len(), |n| i + n + 4);
                continue;
            }
            // A quote doubled inside reads as two quoted parts, which ends in the same place.
            q @ (b'\'' | b'"' | b'`' | b'[') => {
                let close = if q == b'[' { ']' } else { q as char };
                i = sql[i + 1..].find(close).map_or(b.len(), |n| i + n + 2);
            }
            b'(' => {
                depth += 1;
                i += 1;
            }
            b')' => {
                depth = depth.saturating_sub(1);
                i += 1;
            }
            c if c.is_ascii_alphanumeric() || c == b'_' || !c.is_ascii() => {
                while i < b.len()
                    && (b[i].is_ascii_alphanumeric() || b"_$".contains(&b[i]) || !b[i].is_ascii())
                {
                    i += 1;
                }
                word = &sql[start..i];
            }
            _ => i += 1,
        }
        if depth == 0 {
            let is = |w: &str| word.eq_ignore_ascii_case(w);
            if open && (b[start] == b';' || AFTER.iter().any(|w| is(w))) {
                gaps.push(end);
                open = false;
            }
            if is("SELECT") {
                open = true;
            } else if is("FROM") && !before.eq_ignore_ascii_case("DISTINCT") {
                // (`a IS DISTINCT FROM b` compares.)
                open = false;
            }
        }
        before = word;
        end = i;
    }
    if open {
        gaps.push(end);
    }
    if gaps.is_empty() {
        return None;
    }
    let mut out = sql.to_string();
    for at in gaps.into_iter().rev() {
        out.insert_str(at, &format!(" FROM {table}"));
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_from_goes_after_the_columns() {
        let f = |sql: &str| filled_in(sql, "files");
        let yes = |sql: &str, want: &str| assert_eq!(f(sql).as_deref(), Some(want));
        yes(
            "select name where name like 'a'",
            "select name FROM files where name like 'a'",
        );
        yes("SELECT name", "SELECT name FROM files");
        yes("SELECT name; -- all", "SELECT name FROM files; -- all");
        yes(
            "SELECT name -- the ' name\nLIMIT 3",
            "SELECT name FROM files -- the ' name\nLIMIT 3",
        );
        yes(
            "SELECT 'it''s from', \"where\", [order], é /* from */ ORDER BY 1",
            "SELECT 'it''s from', \"where\", [order], é FROM files /* from */ ORDER BY 1",
        );
        yes(
            "SELECT size IS DISTINCT FROM 1 WHERE size > 0",
            "SELECT size IS DISTINCT FROM 1 FROM files WHERE size > 0",
        );
        yes(
            "SELECT name, (SELECT 1 FROM meta) UNION SELECT key FROM meta",
            "SELECT name, (SELECT 1 FROM meta) FROM files UNION SELECT key FROM meta",
        );
        for sql in [
            "SELECT name FROM files WHERE size > 1",
            "SELECT * from (SELECT 1 WHERE 1)",
            "DELETE",
            "",
        ] {
            assert_eq!(f(sql), None, "{sql}");
        }
        // Unfinished, it's still read to its end; SQLite says what's wrong.
        assert!(f("SELECT 'é").is_some() && f("SELECT 1 /*").is_some());
    }
}
