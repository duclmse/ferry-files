//! Tests for the pane's helpers: columns, counts, steps and typed names.

use super::{col_w, list_order, COL_MAX, DATE_W};

#[test]
fn columns_keep_the_order_dragged_to() {
    let stored = vec!["size".to_string(), "bogus".into(), "size".into()];
    assert_eq!(list_order(&stored), ["size", "kind", "date"]);
    assert_eq!(list_order(&[]), ["kind", "date", "size"]);
    let mut p = crate::settings::Prefs::default();
    assert_eq!(col_w(&p, "date"), DATE_W);
    p.list_w.insert("date".into(), 9000.);
    assert_eq!(col_w(&p, "date"), COL_MAX);
}

#[test]
fn found_files_say_where_they_are_under_the_folder() {
    assert_eq!(super::within("/a", "/a"), ".");
    assert_eq!(super::within("/a", "/a/b/c"), "b/c");
    assert_eq!(super::within("/", "/b"), "b");
}

#[test]
fn columns_toggle() {
    use super::toggle_col;
    use std::collections::BTreeSet;
    let mut hidden = BTreeSet::new();
    toggle_col(&mut hidden, "date");
    assert!(hidden.contains("date"));
    toggle_col(&mut hidden, "date");
    assert!(hidden.is_empty());
}

#[test]
fn counts_are_grouped() {
    use super::grouped;
    assert_eq!(grouped(0), "0");
    assert_eq!(grouped(999), "999");
    assert_eq!(grouped(1000), "1,000");
    assert_eq!(grouped(1234567), "1,234,567");
}

#[test]
fn steps_stop_at_the_ends() {
    use super::stepped;
    assert_eq!(stepped(None, 1, 5), Some(0));
    assert_eq!(stepped(Some(1), 4, 10), Some(5));
    assert_eq!(stepped(Some(1), -4, 10), Some(0));
    assert_eq!(stepped(Some(8), 4, 10), Some(9));
    assert_eq!(stepped(Some(0), 1, 0), None);
}

#[test]
fn arrows_step_over_what_isnt_a_picture() {
    // folder, a.jpg, notes.txt, b.png, c.gif
    let pics = [false, true, false, true, true];
    assert_eq!(super::next_picture(&pics, Some(1), 1), Some(3));
    assert_eq!(super::next_picture(&pics, Some(3), -1), Some(1));
    assert_eq!(super::next_picture(&pics, Some(4), 1), None);
    assert_eq!(super::next_picture(&pics, Some(1), -1), None);
    assert_eq!(super::next_picture(&pics, Some(2), 1), Some(3));
    assert_eq!(super::next_picture(&pics, Some(2), -1), Some(1));
    assert_eq!(super::next_picture(&pics, None, 1), Some(1));
}

use super::typed_match;

#[test]
fn finds_by_start() {
    let names = ["Apple", "banana", "Berry", "bread", "cherry"];
    assert_eq!(typed_match(&names, None, "b"), Some(1));
    assert_eq!(typed_match(&names, Some(1), "b"), Some(2));
    assert_eq!(typed_match(&names, Some(3), "b"), Some(1));
    assert_eq!(typed_match(&names, Some(1), "br"), Some(3));
    assert_eq!(typed_match(&names, Some(2), "be"), Some(2));
    assert_eq!(typed_match(&names, Some(1), "bb"), Some(2));
    assert_eq!(typed_match(&names, Some(0), "CH"), Some(4));
    assert_eq!(typed_match(&names, Some(0), "x"), None);
    assert_eq!(typed_match(&[], None, "a"), None);
}

#[test]
fn going_up_picks_the_folder_on_the_way() {
    use super::load::on_the_way;
    assert_eq!(on_the_way("/a", "/a/b/c"), Some("/a/b".into()));
    assert_eq!(on_the_way("/", "/a/b"), Some("/a".into()));
    assert_eq!(on_the_way("/a", "/ab/c"), None);
    assert_eq!(on_the_way("/a/b", "/a"), None);
    assert_eq!(on_the_way("/a", "/a"), None);
}
