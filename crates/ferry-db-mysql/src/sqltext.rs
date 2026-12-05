//! Reading the words of typed SQL, outside strings and comments, to tell what it does.

use ferry_db_protocol::TableRef;

#[derive(Clone, Debug, PartialEq)]
enum Tok {
    /// A word, upper-cased.
    Word(String),
    Semi,
    Open,
    Close,
}

struct Scan {
    toks: Vec<Tok>,
    /// It has a comment MySQL runs (`/*! … */`).
    runs_comment: bool,
}

/// MySQL's rules: '…' and "…" are strings with backslash escapes and doubled quotes, `…` a
/// name; `-- ` (with the space), `#` and `/* */` are comments.
fn scan(sql: &str) -> Scan {
    let b = sql.as_bytes();
    let mut toks = Vec::new();
    let mut runs_comment = false;
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        match c {
            b'\'' | b'"' | b'`' => {
                i += 1;
                while i < b.len() {
                    let escape = b[i] == b'\\' && c != b'`';
                    if escape || (b[i] == c && b.get(i + 1) == Some(&c)) {
                        i += 2;
                    } else if b[i] == c {
                        break;
                    } else {
                        i += 1;
                    }
                }
                i += 1;
            }
            b'#' => {
                i = b[i..]
                    .iter()
                    .position(|&x| x == b'\n')
                    .map_or(b.len(), |p| i + p)
            }
            b'-' if b.get(i + 1) == Some(&b'-')
                && b.get(i + 2).is_none_or(|x| x.is_ascii_whitespace()) =>
            {
                i = b[i..]
                    .iter()
                    .position(|&x| x == b'\n')
                    .map_or(b.len(), |p| i + p)
            }
            b'/' if b.get(i + 1) == Some(&b'*') => {
                runs_comment |= b.get(i + 2) == Some(&b'!');
                i = sql[i + 2..].find("*/").map_or(b.len(), |p| i + 2 + p + 2);
            }
            b';' => {
                toks.push(Tok::Semi);
                i += 1;
            }
            b'(' => {
                toks.push(Tok::Open);
                i += 1;
            }
            b')' => {
                toks.push(Tok::Close);
                i += 1;
            }
            c if c.is_ascii_alphabetic() || c == b'_' => {
                let start = i;
                while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_' || b[i] == b'$')
                {
                    i += 1;
                }
                toks.push(Tok::Word(sql[start..i].to_ascii_uppercase()));
            }
            _ => i += 1,
        }
    }
    Scan { toks, runs_comment }
}

/// The statement's first word, upper-cased.
#[cfg(test)]
pub fn first_word(sql: &str) -> Option<String> {
    scan(sql).toks.into_iter().find_map(|t| match t {
        Tok::Word(w) => Some(w),
        _ => None,
    })
}

/// A statement changes rows, so the number they touched is worth showing.
pub fn changes_rows(sql: &str) -> bool {
    let mut start = true;
    for t in scan(sql).toks {
        match t {
            Tok::Word(w) if start => {
                if matches!(
                    w.as_str(),
                    "INSERT" | "UPDATE" | "DELETE" | "REPLACE" | "LOAD"
                ) {
                    return true;
                }
                start = false;
            }
            Tok::Semi => start = true,
            _ => {}
        }
    }
    false
}

/// Statements a read-only connection runs.
const READS: &[&str] = &[
    "SELECT", "SHOW", "DESCRIBE", "DESC", "EXPLAIN", "WITH", "TABLE", "VALUES", "HELP", "USE",
];

/// Whether `sql` is one statement that only reads; if not, why it isn't run. The connection is
/// also read-only on the server (`SET SESSION TRANSACTION READ ONLY`): this refuses what that
/// doesn't cover (`SET` could undo it, `INTO OUTFILE` writes on the server) and says so plainly.
pub fn reads(sql: &str) -> Result<(), String> {
    let s = scan(sql);
    if s.runs_comment {
        return Err(
            "This connection is read-only, so comments that MySQL runs (/*! … */) aren't allowed."
                .into(),
        );
    }
    let mut toks = s.toks;
    while toks.last() == Some(&Tok::Semi) {
        toks.pop();
    }
    if toks.contains(&Tok::Semi) {
        return Err("On a read-only connection, run one statement at a time.".into());
    }
    let Some(Tok::Word(first)) = toks.first() else {
        return Err("There's no SQL to run.".into());
    };
    if !READS.contains(&first.as_str()) {
        return Err(format!(
            "This connection is read-only, so {first} isn't run. Connect with changes allowed to \
             run it."
        ));
    }
    for w in toks.windows(2) {
        if let [Tok::Word(a), Tok::Word(b)] = w {
            if a == "INTO" && (b == "OUTFILE" || b == "DUMPFILE") {
                return Err(format!(
                    "This connection is read-only, so INTO {b} (which writes a file on the server) \
                     isn't run."
                ));
            }
        }
    }
    // WITH … DELETE / UPDATE: the statement's own verb is the first one outside brackets.
    if first == "WITH" {
        let mut depth = 0i32;
        for t in &toks {
            match t {
                Tok::Open => depth += 1,
                Tok::Close => depth -= 1,
                Tok::Word(w)
                    if depth == 0
                        && matches!(w.as_str(), "INSERT" | "UPDATE" | "DELETE" | "REPLACE") =>
                {
                    return Err(format!(
                        "This connection is read-only, so {w} isn't run. Connect with changes \
                         allowed to run it."
                    ));
                }
                _ => {}
            }
        }
    }
    Ok(())
}

/// A name as MySQL writes it: in backticks, any inside doubled.
pub fn quote(name: &str) -> String {
    format!("`{}`", name.replace('`', "``"))
}

/// `schema`.`table`.
pub fn from(t: &TableRef) -> String {
    format!("{}.{}", quote(&t.schema), quote(&t.name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_are_read_outside_strings_and_comments() {
        assert_eq!(
            first_word("  -- note\n# more\n/* x */ select 1").as_deref(),
            Some("SELECT")
        );
        assert_eq!(first_word("--1\nselect").as_deref(), Some("SELECT"));
        assert!(changes_rows("update t set a = 1"));
        assert!(!changes_rows("select 'update'"));
        assert!(changes_rows("use d; delete from t"));
    }

    #[test]
    fn a_read_only_connection_runs_reads_only() {
        assert!(reads("SELECT * FROM t;").is_ok());
        assert!(reads("show tables").is_ok());
        assert!(reads("select 'a;b', \"it\\\"s; drop\", `x;y` from t -- ; drop").is_ok());
        assert!(reads("with c as (select 1) select * from c").is_ok());
        assert!(reads("select 1; drop table t").is_err());
        assert!(reads("delete from t").is_err());
        assert!(reads("set session transaction read write").is_err());
        assert!(reads("select * from t into outfile '/tmp/x'").is_err());
        assert!(reads("/*!50000 drop table t */ select 1").is_err());
        assert!(reads("with c as (select 1) delete from t").is_err());
        assert!(reads("with c as (select 1 from (select 2) d) select * from c").is_ok());
        assert!(reads("  ").is_err());
    }

    #[test]
    fn names_are_quoted() {
        let t = TableRef {
            schema: "s".into(),
            name: "a`b".into(),
        };
        assert_eq!(from(&t), "`s`.`a``b`");
    }
}
