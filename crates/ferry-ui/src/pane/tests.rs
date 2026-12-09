//! Tests for the pane's helpers: columns, counts, steps and typed names.

use super::{col_w, list_order, ListWidths, COL_MAX, COL_MIN};

#[test]
fn columns_keep_the_order_dragged_to() {
    let stored = vec!["size".to_string(), "bogus".into(), "size".into()];
    assert_eq!(list_order(&stored), ["size", "kind", "date"]);
    assert_eq!(list_order(&[]), ["kind", "date", "size"]);
    let d = ListWidths::default();
    let mut w = std::collections::BTreeMap::new();
    assert_eq!(col_w(&w, d, "date"), d.date);
    w.insert("date".into(), 9000.);
    assert_eq!(col_w(&w, d, "date"), COL_MAX);
    // A size dragged narrow keeps the room it needs; other columns go narrower.
    w.insert("size".into(), 58.9);
    assert_eq!(col_w(&w, d, "size"), d.size);
    w.insert("kind".into(), 10.);
    assert_eq!(col_w(&w, d, "kind"), COL_MIN);
}

#[test]
fn found_files_say_where_they_are_under_the_folder() {
    assert_eq!(super::within("/a", "/a"), ".");
    assert_eq!(super::within("/a", "/a/b/c"), "b/c");
    assert_eq!(super::within("/", "/b"), "b");
    // Not under it, only starting with the same letters: the whole path.
    assert_eq!(
        super::within("/Users/me", "/Users/meadow/x"),
        "/Users/meadow/x"
    );
    assert_eq!(super::within("/Users/me", "/Applications"), "/Applications");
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

#[test]
fn a_zip_folder_lists_its_folders_first_made_up_from_names_too() {
    use super::strip::zip_items;
    use ferry_core::preview::archive::Packed;
    let p = |name: &str, size| Packed {
        name: name.into(),
        size,
        dir: name.ends_with('/'),
        stored: false,
    };
    let items = [
        p("b.txt", 3),
        p("a/x.txt", 1),
        p("a/y/z.txt", 2),
        p("C/", 0),
        p("a.txt", 4),
    ];
    let top: Vec<_> = zip_items(&items, "")
        .into_iter()
        .map(|i| (i.path, i.dir))
        .collect();
    assert_eq!(
        top,
        [
            ("a/".to_string(), true),
            ("C/".to_string(), true),
            ("a.txt".to_string(), false),
            ("b.txt".to_string(), false),
        ]
    );
    let a: Vec<_> = zip_items(&items, "a/")
        .into_iter()
        .map(|i| i.name)
        .collect();
    assert_eq!(a, ["y", "x.txt"]);
    assert!(zip_items(&items, "C/").is_empty());
}

#[test]
fn the_columns_start_at_the_place_opened() {
    use super::load::next_root;
    let root = |s: &str, r: &str| Some((s.to_string(), r.to_string()));
    // Down inside it, and at it: kept.
    assert_eq!(
        next_root(root("mac", "/a"), "mac", "/a/b/c"),
        root("mac", "/a")
    );
    assert_eq!(next_root(root("mac", "/a"), "mac", "/a"), root("mac", "/a"));
    // Above it, or beside it ("/ab" isn't in "/a"): starts where that is.
    assert_eq!(
        next_root(root("mac", "/a/b"), "mac", "/a"),
        root("mac", "/a")
    );
    assert_eq!(
        next_root(root("mac", "/a"), "mac", "/ab"),
        root("mac", "/ab")
    );
    // The top holds everything.
    assert_eq!(next_root(root("mac", "/"), "mac", "/x/y"), root("mac", "/"));
    // Another device, or none opened: from the top.
    assert_eq!(next_root(root("mac", "/a"), "phone", "/a/b"), None);
    assert_eq!(next_root(None, "mac", "/a"), None);
}
