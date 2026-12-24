//! SQL scripts: laying out a query tab's SQL (Format), and the folder of scripts a connection is
//! given when it has none (docs/databases.md, "SQL scripts"). The scripts themselves are files,
//! read and written with the file commands, through `Device`.

use crate::device::{Device, Entry, dirname, join};

pub fn format(sql: &str, driver: &str) -> String {
    use sqlformat::{Dialect, FormatOptions, Indent, QueryParams};
    let options = FormatOptions {
        indent: Indent::Spaces(4),
        uppercase: Some(true),
        lines_between_queries: 2,
        dialect: match super::current_name(driver) {
            "ferry-db-postgres" => Dialect::PostgreSql,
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

/// `format`, but not of Redis commands, which would run together.
pub fn laid_out(sql: &str, driver: &str) -> Result<String, String> {
    if super::shown_name(super::current_name(driver)) == "redis" {
        return Err("Redis commands end with their line: there's nothing to lay out.".into());
    }
    Ok(format(sql, driver))
}

/// `sql` without its comments and the white space it doesn't need. `driver`: the database it's for,
/// when it's known.
pub fn minify(sql: &str, driver: Option<&str>) -> Result<String, String> {
    let name = driver.map(|d| super::shown_name(super::current_name(d)));
    if name == Some("redis") {
        return Err("Redis commands end with their line: there's nothing to minify.".into());
    }
    // Lines read by the database's own program (psql, sqlite3, mysql), not by the database.
    let own = sql.lines().position(|l| {
        let l = l.trim().to_ascii_lowercase();
        l.starts_with('\\')
            || l.strip_prefix('.')
                .is_some_and(|r| r.starts_with(|c: char| c.is_ascii_alphabetic()))
            || l.starts_with("delimiter ")
            || l.contains("from stdin")
    });
    if let Some(i) = own {
        return Err(format!(
            "Line {}: this is for a database's command line and has to stay a line of its own. \
             Select the SQL to minify.",
            i + 1
        ));
    }
    super::guard::squeezed(sql, name.map(|n| n == "mysql"))
}

/// Where each statement of `sql` is, in bytes, for the one at the cursor to be run: a line each
/// for Redis, whose commands end with their line unless it's in quotes.
pub fn statements(sql: &str, driver: &str) -> Vec<std::ops::Range<usize>> {
    match super::shown_name(super::current_name(driver)) {
        "redis" => redis_commands(sql),
        name => super::guard::places(sql, name == "mysql"),
    }
}

fn redis_commands(text: &str) -> Vec<std::ops::Range<usize>> {
    let mut out = vec![];
    let mut start = 0;
    let mut quote = None;
    let mut escaped = false;
    let mut add = |r: std::ops::Range<usize>| {
        let t = text[r.clone()].trim();
        if !t.is_empty() {
            let at = r.end - text[r].trim_start().len();
            out.push(at..at + t.len());
        }
    };
    for (i, c) in text.char_indices() {
        match (c, quote) {
            _ if escaped => escaped = false,
            ('\\', Some(_)) => escaped = true,
            (c, Some(q)) if c == q => quote = None,
            ('"' | '\'', None) => quote = Some(c),
            ('\n', None) => {
                add(start..i);
                start = i + 1;
            }
            _ => {}
        }
    }
    add(start..text.len());
    out
}

/// Whether the driver runs several statements sent together; the others take one at a time.
pub fn runs_several(driver: &str) -> bool {
    super::shown_name(super::current_name(driver)) == "mysql"
}

/// `name` as a folder's name on any system: no slashes, colons or other characters Windows
/// refuses, and no leading dots.
pub fn folder_name(name: &str) -> String {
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

/// The folder of SQL scripts kept for a connection called `name`, as an app path on the computer:
/// `<app data>/ferry-files/sql/<name>`. Two connections with the same name share it.
pub fn dir_for(name: &str) -> String {
    crate::platform::app_path(&crate::platform::sql_dir().join(folder_name(name)))
}

/// A script's file name as typed: `.sql` is added when it has no extension.
pub fn file_name(typed: &str) -> Result<String, String> {
    let name = item_name(typed)?;
    Ok(if name.contains('.') && !name.ends_with('.') {
        name
    } else {
        format!("{}.sql", name.trim_end_matches('.'))
    })
}

/// A folder's (or a script's) name as typed, refused when no file can have it.
pub fn item_name(typed: &str) -> Result<String, String> {
    let name = typed.trim();
    if name.is_empty() {
        return Err("Type a name.".into());
    }
    if name.contains('/') || name.contains('\\') || name == "." || name == ".." {
        return Err("A name can't have / or \\ in it.".into());
    }
    if name.starts_with('.') {
        return Err("A name starting with a dot would be hidden. Start it with a letter.".into());
    }
    Ok(name.to_string())
}

/// Whether a file is listed as an SQL script.
pub fn is_script(name: &str) -> bool {
    name.to_ascii_lowercase().ends_with(".sql")
}

/// What is in folder `dir` of the scripts: its folders, then its `.sql` files, by name; hidden
/// ones are left out. A folder that isn't there yet has nothing in it.
pub fn list(dev: &Device, dir: &str) -> Result<Vec<Entry>, String> {
    if dev.stat(dir).map_err(|e| e.to_string())?.is_none() {
        return Ok(vec![]);
    }
    Ok(dev
        .listdir(dir)
        .map_err(|e| e.to_string())?
        .into_iter()
        .filter(|e| !e.name.starts_with('.') && (e.dir || is_script(&e.name)))
        .collect())
}

/// Makes folder `dir` and those above it that are missing.
pub fn make_dir(dev: &Device, dir: &str) -> Result<(), String> {
    let mut missing = vec![];
    let mut at = dir.to_string();
    while dev.stat(&at).map_err(|e| e.to_string())?.is_none() {
        let up = dirname(&at);
        missing.push(at);
        if up == missing[missing.len() - 1] || up.is_empty() {
            break;
        }
        at = up;
    }
    for d in missing.into_iter().rev() {
        dev.mkdir(&d).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// A new, empty script called `typed` (`.sql` added) in `dir`, made if missing. Returns its path.
pub fn new_script(dev: &Device, dir: &str, typed: &str) -> Result<String, String> {
    let path = join(dir, &file_name(typed)?);
    make_dir(dev, dir)?;
    dev.write(&path, b"", None, true)
        .map_err(|e| e.to_string())?;
    Ok(path)
}

/// A new folder called `typed` in `dir`, made if missing. Returns its path.
pub fn new_folder(dev: &Device, dir: &str, typed: &str) -> Result<String, String> {
    let path = join(dir, &item_name(typed)?);
    make_dir(dev, dir)?;
    dev.mkdir(&path).map_err(|e| e.to_string())?;
    Ok(path)
}

/// Renames a script (`.sql` added when the new name has no extension) or a folder. Returns the
/// new path.
pub fn rename(dev: &Device, path: &str, dir: bool, typed: &str) -> Result<String, String> {
    let name = if dir {
        item_name(typed)?
    } else {
        file_name(typed)?
    };
    dev.rename(path, &name).map_err(|e| e.to_string())
}

/// Deletes a script, backed up first, or an empty folder (`Device::remove`).
pub fn delete(dev: &Device, path: &str) -> Result<(), String> {
    dev.remove(path).map(|_| ()).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_scripts_statements_are_told_apart() {
        let at = |sql: &str, driver| -> Vec<String> {
            statements(sql, driver)
                .into_iter()
                .map(|r| sql[r].to_string())
                .collect()
        };
        assert_eq!(
            at("select 1;\nselect 2", "sqlite"),
            ["select 1;", "select 2"]
        );
        assert_eq!(
            at(
                "GET é\r\n\n  SET a \"b;\\\"\nc\"\nGET b;c\n",
                "ferry-db-redis"
            ),
            ["GET é", "SET a \"b;\\\"\nc\"", "GET b;c"]
        );
        assert!(runs_several("ferry-db-mysql") && !runs_several("postgres"));
    }

    #[test]
    fn sql_is_made_small() {
        assert!(laid_out("GET a\nGET b", "redis").is_err());
        assert_eq!(
            minify("select a , b -- c\nfrom t;\n", None).unwrap(),
            "select a,b from t;"
        );
        assert_eq!(
            minify("select 1 # one", Some("ferry-db-mysql")).unwrap(),
            "select 1"
        );
        assert!(minify("GET a\nGET b", Some("ferry-db-redis")).is_err());
        for own in ["\\d t", ".mode csv", "DELIMITER //", "copy t from stdin;"] {
            let e = minify(&format!("select 1;\n{own}\n"), None).unwrap_err();
            assert!(e.starts_with("Line 2:"), "{e}");
        }
    }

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
        let pg = format(
            "select a[1] from t where b @> array[2]",
            "ferry-db-postgres",
        );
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

    #[test]
    fn script_names_get_their_extension() {
        assert_eq!(file_name(" monthly ").unwrap(), "monthly.sql");
        assert_eq!(file_name("monthly.").unwrap(), "monthly.sql");
        assert_eq!(file_name("q.psql").unwrap(), "q.psql");
        assert!(file_name("a/b").is_err());
        assert!(file_name("").is_err());
        assert!(file_name(".hidden").is_err());
        assert!(is_script("A.SQL") && !is_script("a.txt"));
    }

    #[test]
    fn a_scripts_folder_is_kept_with_the_device() {
        let tmp = tempfile::tempdir().unwrap();
        let dev = Device::new(Box::new(crate::local::Local));
        let root = crate::platform::app_path(tmp.path());
        let dir = join(&root, "sql/shop");
        assert!(list(&dev, &dir).unwrap().is_empty(), "not made yet");
        let s = new_script(&dev, &dir, "orders").unwrap();
        assert_eq!(s, join(&dir, "orders.sql"));
        assert!(
            new_script(&dev, &dir, "orders").is_err(),
            "not over another"
        );
        let f = new_folder(&dev, &dir, "reports").unwrap();
        std::fs::write(crate::platform::native(&join(&dir, "notes.txt")), "x").unwrap();
        let names: Vec<String> = list(&dev, &dir)
            .unwrap()
            .into_iter()
            .map(|e| e.name)
            .collect();
        assert_eq!(
            names,
            ["reports", "orders.sql"],
            "folders first, scripts only"
        );
        let s2 = rename(&dev, &s, false, "daily").unwrap();
        assert_eq!(s2, join(&dir, "daily.sql"));
        // An empty folder goes without a backup. (A script's delete is backed up, into the
        // real backups folder, so it isn't tried here.)
        delete(&dev, &f).unwrap();
        let names: Vec<String> = list(&dev, &dir)
            .unwrap()
            .into_iter()
            .map(|e| e.name)
            .collect();
        assert_eq!(names, ["daily.sql"]);
    }
}
