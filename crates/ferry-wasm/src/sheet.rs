//! A workbook (a spreadsheet's sheets, or delimited text as one) as the page's table shows it.

use crate::json::{obj, Json};
use ferry_logic::office::{Cell, Kind, Sheet, Workbook};

/// `{"sheets": [{"name", "cols", "widths", "merges": [[r0, c0, r1, c1]], "moreRows", "rows"}]}`.
/// A row is its cells; most are plain text, so a cell is its text alone unless it's aligned
/// right, has a kind other than text, or a stored value or formula:
/// `{"t", "r"?: true, "k"?: kind, "v"?: value, "f"?: formula}`.
pub fn json(wb: &Workbook) -> Json {
    obj! { "sheets" => wb.sheets.iter().map(sheet).collect::<Json>() }
}

fn sheet(s: &Sheet) -> Json {
    obj! {
        "name" => &s.name,
        "cols" => s.cols,
        "widths" => s.widths.as_slice(),
        "merges" => s.merges.iter().map(|m| [m.r0, m.c0, m.r1, m.c1]).collect::<Json>(),
        "moreRows" => s.more_rows,
        "rows" => s.rows.iter().map(|r| r.iter().map(cell).collect::<Json>()).collect::<Json>(),
    }
}

fn cell(c: &Cell) -> Json {
    let more = c.more.as_deref();
    if !c.right && c.kind == Kind::Text && more.is_none() {
        return Json::Str(c.text.clone());
    }
    let mut o = vec![("t", Json::from(&c.text))];
    if c.right {
        o.push(("r", true.into()));
    }
    if c.kind != Kind::Text {
        o.push(("k", c.kind.name().into()));
    }
    if let Some(v) = more.and_then(|m| m.value.as_deref()) {
        o.push(("v", v.into()));
    }
    if let Some(f) = more.and_then(|m| m.formula.as_deref()) {
        o.push(("f", f.into()));
    }
    Json::Obj(o)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::json::parsed;
    use ferry_logic::office::{Merge, More};
    use serde_json::json;

    #[test]
    fn plain_text_is_a_string_and_the_rest_an_object() {
        let wb = Workbook {
            sheets: vec![Sheet {
                name: "S".into(),
                rows: vec![vec![
                    Cell {
                        text: "a".into(),
                        ..Default::default()
                    },
                    Cell {
                        text: "1.5".into(),
                        right: true,
                        kind: Kind::Number,
                        more: Some(Box::new(More {
                            value: Some("1.4999".into()),
                            formula: Some("A2*3".into()),
                        })),
                    },
                ]],
                cols: 2,
                widths: vec![Some(12.0), None],
                merges: vec![Merge {
                    r0: 0,
                    c0: 0,
                    r1: 1,
                    c1: 0,
                }],
                more_rows: 3,
            }],
        };
        assert_eq!(
            parsed(&json(&wb)),
            json!({"sheets": [{
                "name": "S", "cols": 2, "widths": [12, null], "merges": [[0, 0, 1, 0]], "moreRows": 3,
                "rows": [["a", {"t": "1.5", "r": true, "k": "Number", "v": "1.4999", "f": "A2*3"}]],
            }]})
        );
    }
}
