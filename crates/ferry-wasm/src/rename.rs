//! Rename many, for the page: the new names `ferry_logic::rename::plan` gives, so the page's
//! preview and the app's agree.
//!
//! The page sends records separated by U+001E, each a kind and its fields separated by U+001F,
//! as no name has either:
//!
//! - `r` template, first number, case (an index into `CASES`): one, first;
//! - `s` find, replace, options (1 pattern, 2 match case, 4 whole word, 8 keep case): each find
//!   and replace, in turn;
//! - `e` folder, name, 1 for a folder, modified (seconds): each item, in order;
//! - `t` folder, name: what else is in a folder, which a new name mustn't take.
//!
//! A folder is only a key, which the page writes the same way for an item and its folder's
//! other names.

use crate::json::{Json, obj};
use ferry_logic::entry::Entry;
use ferry_logic::rename::{Rule, Swap, plan};
use std::collections::{HashMap, HashSet};

const PATTERN: u32 = 1;
const MATCH_CASE: u32 = 2;
const WHOLE_WORD: u32 = 4;
const KEEP_CASE: u32 = 8;

/// `[{"new", "problem"}]` for the items in `input` (see above), in their order, or why not.
pub fn rename_plan_json(input: &str) -> Result<Json, String> {
    let mut rule = Rule::default();
    let mut items = vec![];
    let mut taken: HashMap<String, HashSet<String>> = HashMap::new();
    for record in input.split('\u{1e}').filter(|r| !r.is_empty()) {
        let f: Vec<&str> = record.split('\u{1f}').collect();
        let field = |i: usize| f.get(i).copied().unwrap_or("");
        let num = |i: usize| field(i).parse::<i64>().unwrap_or(0);
        match field(0) {
            "r" => {
                rule.template = field(1).to_string();
                rule.start = num(2);
                rule.case = (num(3).max(0) as usize).min(ferry_logic::rename::CASES.len() - 1);
            }
            "s" => {
                let o = num(3) as u32;
                rule.swaps.push(Swap {
                    find: field(1).to_string(),
                    replace: field(2).to_string(),
                    pattern: o & PATTERN != 0,
                    match_case: o & MATCH_CASE != 0,
                    whole_word: o & WHOLE_WORD != 0,
                    keep_case: o & KEEP_CASE != 0,
                });
            }
            "e" => items.push(Entry {
                path: format!("{}/{}", field(1), field(2)),
                name: field(2).to_string(),
                dir: field(3) == "1",
                mtime: num(4),
                ..Default::default()
            }),
            "t" => {
                taken
                    .entry(field(1).to_string())
                    .or_default()
                    .insert(field(2).to_lowercase());
            }
            k => return Err(format!("Unknown record \"{k}\"")),
        }
    }
    let rows = plan(&items, &rule, &taken)?;
    Ok(rows
        .iter()
        .map(|r| obj! { "new" => &r.new, "problem" => r.problem.as_deref() })
        .collect::<Json>())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::json::parsed;
    use serde_json::json;

    fn rec(fields: &[&str]) -> String {
        fields.join("\u{1f}") + "\u{1e}"
    }

    #[test]
    fn numbers_replaces_and_marks_clashes() {
        let input = [
            rec(&["r", "{name} {n:2}", "1", "0"]),
            rec(&["s", "IMG_", "", "2"]),
            rec(&["e", "/p", "IMG_a.jpg", "0", "0"]),
            rec(&["e", "/p", "IMG_b.jpg", "0", "0"]),
            rec(&["t", "/p", "B 02.JPG"]),
        ]
        .concat();
        let v = parsed(&rename_plan_json(&input).unwrap());
        assert_eq!(
            v,
            json!([
                {"new": "a 01.jpg", "problem": null},
                {"new": "b 02.jpg", "problem": "Already there"},
            ])
        );
    }

    #[test]
    fn a_bad_pattern_says_so() {
        let input = rec(&["s", "(", "", "1"]) + &rec(&["e", "/p", "x", "0", "0"]);
        assert!(rename_plan_json(&input).unwrap_err().contains("pattern"));
    }
}
