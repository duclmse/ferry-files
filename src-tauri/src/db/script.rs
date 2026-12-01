//! SQL scripts: laying out a query tab's SQL (Format), and the folder of scripts a connection is
//! given when it has none (docs/DB_BROWSER_PLAN.md, "SQL scripts"). The scripts themselves are
//! files, read and written with the file commands, through `Device`.

use super::Result;
use crate::blocking;

/// Lays out `sql` (`driver` says which database, for its syntax): a line for each clause,
/// keywords in capitals, indented by four spaces as the query tab's Tab key does. Comments and
/// the text of strings are kept.
#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn db_format(sql: String, driver: String) -> Result<String> {
    blocking(move || Ok(format(&sql, &driver))).await
}

fn format(sql: &str, driver: &str) -> String {
    use sqlformat::{Dialect, FormatOptions, Indent, QueryParams};
    let options = FormatOptions {
        indent: Indent::Spaces(4),
        uppercase: Some(true),
        lines_between_queries: 2,
        dialect: match driver {
            "postgres" => Dialect::PostgreSql,
            _ => Dialect::Generic,
        },
        ..FormatOptions::default()
    };
    let mut out = sqlformat::format(sql, &QueryParams::None, &options);
    if sql.ends_with('\n') && !out.ends_with('\n') {
        out.push('\n');
    }
    out
}

/// Makes the scripts folder for a connection called `name` in the app's data (or finds the one
/// there is, which connections of the same name then share), as an app path.
#[tauri::command(rename_all = "snake_case")]
pub(crate) async fn db_sql_dir(name: String) -> Result<String> {
    blocking(move || {
        let dir = crate::platform::sql_dir().join(folder_name(&name));
        std::fs::create_dir_all(&dir)
            .map_err(|e| format!("Can't make the folder {}: {e}", dir.display()))?;
        Ok(crate::platform::app_path(&dir))
    })
    .await
}

/// `name` as a folder's name on any system: no slashes, colons or other characters Windows
/// refuses, and no leading dots.
fn folder_name(name: &str) -> String {
    let clean: String = name
        .chars()
        .map(|c| {
            if c.is_control() || r#"/\:*?"<>|"#.contains(c) {
                '-'
            } else {
                c
            }
        })
        .collect();
    let clean = clean
        .trim()
        .trim_start_matches('.')
        .trim_end_matches(['.', ' ']);
    if clean.is_empty() {
        "connection".into()
    } else {
        clean.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sql_is_laid_out_a_clause_a_line() {
        let got = format("select a, b from t where a = 1 -- why\n", "sqlite");
        assert!(
            got.starts_with("SELECT\n    a,\n    b\nFROM\n    t\nWHERE\n"),
            "{got}"
        );
        assert!(got.contains("-- why"), "comments are kept: {got}");
        assert!(got.ends_with('\n'));
        let two = format("select 1; select 'it''s; here'", "sqlite");
        assert!(two.contains("'it''s; here'"), "strings are kept: {two}");
        assert_eq!(two.matches("SELECT").count(), 2);
        let pg = format("select a[1] from t where b @> array[2]", "postgres");
        assert!(pg.contains("a[1]"), "{pg}");
    }

    #[test]
    fn folder_names_suit_every_system() {
        assert_eq!(
            folder_name("shop on db.example.com"),
            "shop on db.example.com"
        );
        assert_eq!(folder_name("a/b:c"), "a-b-c");
        assert_eq!(folder_name(" ..hidden. "), "hidden");
        assert_eq!(folder_name("///"), "---");
        assert_eq!(folder_name(""), "connection");
    }
}
