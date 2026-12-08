//! Renaming several items at once: finds and replaces, one after another (each plain or a regular
//! expression, whole words, keeping the case of what's replaced), a name pattern with numbering
//! and dates, and case. `plan` works out each new name and what's wrong with it, so a preview can
//! show them before anything is renamed; `rename_all` renames in an order where no item takes a
//! name another still has.

use crate::device::{basename, dirname, join, Device, Entry};
use std::collections::{HashMap, HashSet};

/// The cases the new names can end up in.
pub const CASES: [&str; 4] = ["Keep as is", "lower case", "UPPER CASE", "Title Case"];

/// How to make the new names: `swaps` in turn, then `template` and `case`.
#[derive(Clone, Default, Debug)]
pub struct Rule {
    pub swaps: Vec<Swap>,
    /// The new name before its extension; {name}, {n}, {n:3} and {date} are filled in.
    pub template: String,
    pub start: i64,
    /// An index into `CASES`.
    pub case: usize,
}

/// One find and replace.
#[derive(Clone, Default, Debug)]
pub struct Swap {
    pub find: String,
    pub replace: String,
    /// `find` is a regular expression (the `regex` crate's), and `replace` may use $1, $2…
    pub pattern: bool,
    pub match_case: bool,
    /// Only where `find` is a whole word: no letter, digit or _ just before or after.
    pub whole_word: bool,
    /// What's put in is in the case of what it replaces (see `keep_case`).
    pub keep_case: bool,
}

/// One item's new name, or what's wrong with it.
#[derive(Clone, PartialEq, Debug)]
pub struct Row {
    pub entry: Entry,
    pub new: String,
    pub problem: Option<String>,
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Whether `t[a..b]` is a whole word: no letter, digit or _ just before or after it.
pub fn whole_word(t: &str, a: usize, b: usize) -> bool {
    !t[..a].chars().next_back().is_some_and(is_word) && !t[b..].chars().next().is_some_and(is_word)
}

/// `with` in the case of `matched`: all capitals, all small, or a capital first.
pub fn keep_case(matched: &str, with: &str) -> String {
    let letters: Vec<char> = matched.chars().filter(|c| c.is_alphabetic()).collect();
    let Some(&first) = letters.first() else {
        return with.to_string();
    };
    if letters.len() > 1 && letters.iter().all(|c| c.is_uppercase()) {
        with.to_uppercase()
    } else if letters.iter().all(|c| c.is_lowercase()) {
        with.to_lowercase()
    } else if first.is_uppercase() {
        let mut cs = with.chars();
        cs.next()
            .map_or_else(String::new, |c| c.to_uppercase().chain(cs).collect())
    } else {
        with.to_string()
    }
}

/// A regular expression, any case or not; Err says what's wrong with it in a line.
pub fn regex(source: &str, any_case: bool) -> Result<regex::Regex, String> {
    regex::RegexBuilder::new(source)
        .case_insensitive(any_case)
        .build()
        .map_err(|e| {
            let m = e.to_string();
            let why = m
                .lines()
                .find_map(|l| l.strip_prefix("error: "))
                .map_or(m.clone(), str::to_string);
            format!("That pattern doesn't work: {why}")
        })
}

/// Find, as a regular expression, or why it isn't one.
fn find_regex(r: &Swap) -> Result<Option<regex::Regex>, String> {
    if r.find.is_empty() {
        return Ok(None);
    }
    let source = if r.pattern {
        r.find.clone()
    } else {
        regex::escape(&r.find)
    };
    regex(&source, !r.match_case).map(Some)
}

/// `name` with every match of `re` replaced (with `r`'s whole word and case options). As a
/// pattern, `with` may use $1 or $<name> for what a group matched, $& for the whole match, $` and
/// $' for what's before and after it, and $$ for $.
pub fn replace(re: &regex::Regex, name: &str, r: &Swap) -> String {
    let mut out = String::with_capacity(name.len());
    let (mut last, mut at) = (0, 0);
    while at <= name.len() {
        let Some(caps) = re.captures_at(name, at) else {
            break;
        };
        let Some(m) = caps.get(0) else { break };
        let (a, b) = (m.start(), m.end());
        let next = a + name[a..].chars().next().map_or(1, char::len_utf8);
        if r.whole_word && (a == b || !whole_word(name, a, b)) {
            // Not one: looked for again from the next character.
            at = next;
            continue;
        }
        let put = if r.pattern {
            expand(re, &caps, name, &r.replace)
        } else {
            r.replace.clone()
        };
        out.push_str(&name[last..a]);
        out.push_str(&if r.keep_case {
            keep_case(m.as_str(), &put)
        } else {
            put
        });
        last = b;
        at = if a == b { next } else { b };
    }
    out.push_str(&name[last.min(name.len())..]);
    out
}

/// What `with` puts in place of the match `caps`, with its $ forms filled in (see `replace`).
fn expand(re: &regex::Regex, caps: &regex::Captures, name: &str, with: &str) -> String {
    let Some(whole) = caps.get(0) else {
        return with.to_string();
    };
    let mut out = String::new();
    let mut rest = with;
    while let Some(i) = rest.find('$') {
        out.push_str(&rest[..i]);
        rest = &rest[i + 1..];
        let b = rest.as_bytes();
        let digit = |k: usize| {
            b.get(k)
                .filter(|c| c.is_ascii_digit())
                .map(|c| (c - b'0') as usize)
        };
        let group = |n: usize| (n > 0 && n < caps.len()).then_some(n);
        // $12 is group 12 when there is one, else group 1 and then "2".
        let num = digit(0)
            .zip(digit(1))
            .and_then(|(x, y)| group(x * 10 + y))
            .map(|n| (n, 2))
            .or_else(|| digit(0).and_then(group).map(|n| (n, 1)));
        let (put, used) = match b.first() {
            Some(b'$') => ("$", 1),
            Some(b'&') => (whole.as_str(), 1),
            Some(b'`') => (&name[..whole.start()], 1),
            Some(b'\'') => (&name[whole.end()..], 1),
            _ if num.is_some() => num.map_or(("", 0), |(n, used)| {
                (caps.get(n).map_or("", |m| m.as_str()), used)
            }),
            Some(b'<') => match rest.find('>').and_then(|j| {
                re.capture_names()
                    .flatten()
                    .any(|n| n == &rest[1..j])
                    .then_some(j)
            }) {
                Some(j) => (caps.name(&rest[1..j]).map_or("", |m| m.as_str()), j + 1),
                None => ("$", 0),
            },
            _ => ("$", 0),
        };
        out.push_str(put);
        rest = &rest[used..];
    }
    out.push_str(rest);
    out
}

/// "photo.jpg" as ("photo", ".jpg"); folders and names starting with a dot keep it all.
fn split_ext(name: &str, dir: bool) -> (String, String) {
    match name.rfind('.') {
        Some(i) if !dir && i > 0 => (name[..i].to_string(), name[i..].to_string()),
        _ => (name.to_string(), String::new()),
    }
}

/// The date `mtime` (seconds) as 2024-05-31, in the computer's time zone.
fn day(mtime: i64) -> String {
    chrono::DateTime::from_timestamp(mtime, 0)
        .filter(|_| mtime > 0)
        .map(|d| {
            d.with_timezone(&chrono::Local)
                .format("%Y-%m-%d")
                .to_string()
        })
        .unwrap_or_default()
}

/// `template` with {name}, {n}, {n:3} and {date} filled in; anything else in braces stays.
pub fn fill(template: &str, name: &str, n: i64, mtime: i64) -> String {
    let mut out = String::new();
    let mut rest = template;
    while let Some(i) = rest.find('{') {
        out.push_str(&rest[..i]);
        let after = &rest[i + 1..];
        let Some(j) = after.find('}') else {
            out.push_str(&rest[i..]);
            return out;
        };
        let token = &after[..j];
        match token {
            "name" => out.push_str(name),
            "n" => out.push_str(&n.to_string()),
            "date" => out.push_str(&day(mtime)),
            _ => match token
                .strip_prefix("n:")
                .and_then(|w| w.parse::<usize>().ok())
            {
                Some(w) if w <= 12 => out.push_str(&format!("{n:0w$}")),
                _ => out.push_str(&rest[i..i + j + 2]),
            },
        }
        rest = &after[j + 1..];
    }
    out.push_str(rest);
    out
}

fn recase(s: &str, case: usize) -> String {
    match case {
        1 => s.to_lowercase(),
        2 => s.to_uppercase(),
        3 => {
            let mut out = String::new();
            let mut start = true;
            for c in s.chars() {
                if start {
                    out.extend(c.to_uppercase());
                } else {
                    out.extend(c.to_lowercase());
                }
                start = !c.is_alphanumeric() && c != '\'';
            }
            out
        }
        _ => s.to_string(),
    }
}

/// What's wrong with `name` as a name, if anything.
pub fn bad_name(name: &str) -> Option<String> {
    if name.trim().is_empty() {
        Some("No name".into())
    } else if name.contains('/') {
        Some("Has a /".into())
    } else if name == "." || name == ".." {
        Some("Not a name".into())
    } else if name.len() > 255 {
        Some("Too long".into())
    } else if name != name.trim() {
        Some("Starts or ends with a space".into())
    } else {
        None
    }
}

/// The new names for `items` (in order), with problems marked. `taken` holds, by folder, the
/// lower-cased names of what else is there.
pub fn plan(
    items: &[Entry],
    r: &Rule,
    taken: &HashMap<String, HashSet<String>>,
) -> Result<Vec<Row>, String> {
    // Each that finds something, with which it is when there are several.
    let several = r.swaps.len() > 1;
    let swaps: Vec<(regex::Regex, &Swap)> = r
        .swaps
        .iter()
        .enumerate()
        .filter_map(|(i, s)| match find_regex(s) {
            Ok(re) => re.map(|re| Ok((re, s))),
            Err(e) if several => Some(Err(format!("Find {}: {e}", i + 1))),
            Err(e) => Some(Err(e)),
        })
        .collect::<Result<_, _>>()?;
    let template = if r.template.trim().is_empty() {
        "{name}"
    } else {
        r.template.as_str()
    };
    let mut rows: Vec<Row> = items
        .iter()
        .enumerate()
        .map(|(i, e)| {
            let name = swaps
                .iter()
                .fold(e.name.clone(), |name, (re, s)| replace(re, &name, s));
            let (stem, ext) = split_ext(&name, e.dir);
            let new = recase(
                &format!(
                    "{}{ext}",
                    fill(template, &stem, r.start + i as i64, e.mtime)
                ),
                r.case,
            );
            Row {
                entry: e.clone(),
                problem: bad_name(&new),
                new,
            }
        })
        .collect();
    // Two items ending up with the same name, or one taking the name of something else there.
    let mut seen: HashMap<(String, String), usize> = HashMap::new();
    for row in &rows {
        *seen
            .entry((dirname(&row.entry.path), row.new.to_lowercase()))
            .or_default() += 1;
    }
    for row in &mut rows {
        if row.problem.is_some() || row.new == row.entry.name {
            continue;
        }
        let dir = dirname(&row.entry.path);
        let lower = row.new.to_lowercase();
        if seen
            .get(&(dir.clone(), lower.clone()))
            .copied()
            .unwrap_or(0)
            > 1
        {
            row.problem = Some("Same as another new name".into());
        } else if taken.get(&dir).is_some_and(|t| t.contains(&lower)) {
            row.problem = Some("Already there".into());
        }
    }
    Ok(rows)
}

/// Renames each (path, new name) on `dev`, in an order where no item takes a name another still
/// has; items swapping names go by way of a temporary name. Returns what was renamed as (path
/// now, name before), and the error that stopped it, if one did. Slow: on a background thread.
pub fn rename_all(
    dev: &Device,
    items: Vec<(String, String)>,
) -> (Vec<(String, String)>, Option<String>) {
    // (path now, new name, name before)
    let mut pending: Vec<(String, String, String)> = items
        .into_iter()
        .filter(|(path, new)| basename(path) != new)
        .map(|(path, new)| (path.clone(), new, basename(&path).to_string()))
        .collect();
    let mut done = vec![];
    let mut aside = 0;
    while !pending.is_empty() {
        let free = pending.iter().position(|(path, new, _)| {
            let target = join(&dirname(path), new).to_lowercase();
            !pending
                .iter()
                .any(|(other, _, _)| other != path && other.to_lowercase() == target)
        });
        let (i, name) = match free {
            Some(i) => (i, pending[i].1.clone()),
            None => {
                // A ring of names: one steps aside first.
                aside += 1;
                (0, format!("{}.renaming-{aside}", pending[0].2))
            }
        };
        let path = pending[i].0.clone();
        match dev.rename(&path, &name) {
            Ok(now) if free.is_some() => {
                let (_, _, before) = pending.remove(i);
                done.push((now, before));
            }
            Ok(now) => pending[i].0 = now,
            Err(e) => {
                let note = if basename(&path) != pending[i].2 {
                    format!(" ({} is called {} for now.)", pending[i].2, basename(&path))
                } else {
                    String::new()
                };
                return (done, Some(format!("{e}{note}")));
            }
        }
    }
    (done, None)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(with: &str, pattern: bool) -> Swap {
        Swap {
            replace: with.into(),
            pattern,
            ..Default::default()
        }
    }

    fn rep(find: &str, with: &str, name: &str) -> String {
        replace(&regex::Regex::new(find).unwrap(), name, &rule(with, true))
    }

    #[test]
    fn replaces_as_javascript_did() {
        assert_eq!(rep(r"(\w+)-(\w+)", "$2-$1", "ab-cd.txt"), "cd-ab.txt");
        assert_eq!(rep(r"(\d)", "$1a", "x1"), "x1a");
        assert_eq!(rep(r"(\d)", "$10", "x1"), "x10");
        assert_eq!(rep(r"\d+", "[$&]", "a12b3"), "a[12]b[3]");
        assert_eq!(rep(r"b", "$`|$'", "abc"), "aa|cc");
        assert_eq!(rep(r"(?<y>\d{4})", "<$<y>>", "IMG_2024"), "IMG_<2024>");
        assert_eq!(rep(r"a", "$$ $5 $<no> $", "a"), "$ $5 $<no> $");
        // Empty matches go between the characters, as in JavaScript.
        assert_eq!(rep(r"x*", "-", "ab"), "-a-b-");
    }

    #[test]
    fn whole_words_and_kept_case() {
        let re = regex(&regex::escape("cat"), true).unwrap();
        let r = Swap {
            whole_word: true,
            keep_case: true,
            ..rule("dog", false)
        };
        assert_eq!(
            replace(&re, "Cat cats CAT-cat_x.jpg", &r),
            "Dog cats DOG-cat_x.jpg"
        );
    }

    /// The finds go one after another, each with its own options, and a bad pattern names
    /// which find it is.
    #[test]
    fn several_finds_go_in_turn() {
        let e = Entry {
            name: "Holiday cat.JPG".into(),
            path: "/d/Holiday cat.JPG".into(),
            ..Default::default()
        };
        let swap = |find: &str, with: &str| Swap {
            find: find.into(),
            replace: with.into(),
            ..Default::default()
        };
        let r = Rule {
            swaps: vec![
                swap("holiday", "trip"),
                Swap {
                    keep_case: true,
                    ..swap("cat", "dog")
                },
                swap("", "ignored"),
                Swap {
                    pattern: true,
                    ..swap(r"\s", "_")
                },
            ],
            ..Default::default()
        };
        let rows = plan(std::slice::from_ref(&e), &r, &HashMap::new()).unwrap();
        assert_eq!(rows[0].new, "trip_dog.JPG");
        let r = Rule {
            swaps: vec![
                swap("a", "b"),
                Swap {
                    pattern: true,
                    ..swap("(", "")
                },
            ],
            ..Default::default()
        };
        let err = plan(&[e], &r, &HashMap::new()).unwrap_err();
        assert!(
            err.starts_with("Find 2: That pattern doesn't work"),
            "{err}"
        );
    }

    #[test]
    fn plans_numbered_names_and_marks_clashes() {
        let e = |name: &str| Entry {
            name: name.into(),
            path: format!("/d/{name}"),
            ..Default::default()
        };
        let items = [e("b.jpg"), e("a.JPG")];
        let r = Rule {
            template: "trip {n:2}".into(),
            start: 1,
            case: 1,
            ..Default::default()
        };
        let rows = plan(&items, &r, &HashMap::new()).unwrap();
        let names: Vec<&str> = rows.iter().map(|r| r.new.as_str()).collect();
        assert_eq!(names, ["trip 01.jpg", "trip 02.jpg"]);
        let taken = HashMap::from([("/d".to_string(), HashSet::from(["trip 01.jpg".to_string()]))]);
        let rows = plan(&items, &r, &taken).unwrap();
        assert_eq!(rows[0].problem.as_deref(), Some("Already there"));
        let r = Rule {
            template: "same".into(),
            ..Default::default()
        };
        let rows = plan(&[e("x.txt"), e("y.txt")], &r, &HashMap::new()).unwrap();
        assert_eq!(rows[1].problem.as_deref(), Some("Same as another new name"));
        assert_eq!(fill("{n:3}-{x}", "a", 7, 0), "007-{x}");
    }

    #[test]
    fn names_that_swap_go_by_way_of_another() {
        let dir = std::env::temp_dir().join(format!("ferry-rename-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let top = crate::platform::app_path(&dir);
        let dev = Device::new(Box::new(crate::local::Local));
        let (a, b) = (join(&top, "a.txt"), join(&top, "b.txt"));
        std::fs::write(dir.join("a.txt"), "A").unwrap();
        std::fs::write(dir.join("b.txt"), "B").unwrap();
        let (done, err) = rename_all(
            &dev,
            vec![(a.clone(), "b.txt".into()), (b.clone(), "a.txt".into())],
        );
        assert!(err.is_none(), "{err:?}");
        assert_eq!(done.len(), 2);
        assert_eq!(std::fs::read_to_string(dir.join("a.txt")).unwrap(), "B");
        assert_eq!(std::fs::read_to_string(dir.join("b.txt")).unwrap(), "A");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
