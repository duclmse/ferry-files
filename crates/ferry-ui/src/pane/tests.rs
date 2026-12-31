//! Tests for the pane's helpers: columns, counts, steps and typed names.

use super::{COL_MAX, COL_MIN, ListWidths, col_w, list_order};
use gpui::AppContext;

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
        crc: None,
        packed: None,
        name: name.into(),
        size,
        dir: name.ends_with('/'),
        mtime: 0,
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
        next_root(root("pc", "/a"), "pc", "/a/b/c"),
        root("pc", "/a")
    );
    assert_eq!(next_root(root("pc", "/a"), "pc", "/a"), root("pc", "/a"));
    // Above it, or beside it ("/ab" isn't in "/a"): starts where that is.
    assert_eq!(next_root(root("pc", "/a/b"), "pc", "/a"), root("pc", "/a"));
    assert_eq!(next_root(root("pc", "/a"), "pc", "/ab"), root("pc", "/ab"));
    // The top holds everything.
    assert_eq!(next_root(root("pc", "/"), "pc", "/x/y"), root("pc", "/"));
    // Another device, or none opened: from the top.
    assert_eq!(next_root(root("pc", "/a"), "phone", "/a/b"), None);
    assert_eq!(next_root(None, "pc", "/a"), None);
}

/// A list longer than the pane scrolls one row past its last: a right-click there is the folder's.
#[gpui::test]
fn the_folders_menu_opens_past_the_last_row(cx: &mut gpui::TestAppContext) {
    let dir = std::env::temp_dir().join(format!("ferry-past-last-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    for i in 0..60 {
        std::fs::write(dir.join(format!("{i:02}.txt")), "x").unwrap();
    }
    let path = ferry_core::platform::app_path(&dir);
    cx.update(|cx| {
        cx.set_global(crate::theme::Theme::new(
            gpui::WindowAppearance::Light,
            Default::default(),
        ));
        cx.set_global(crate::settings::Prefs::default());
    });
    let (pane, cx) = cx.add_window_view(|_, cx| {
        let mut p = super::Pane::new(Default::default(), path, cx);
        p.view = super::View::List;
        p.preview_on = false;
        p
    });
    cx.executor().allow_parking();
    cx.simulate_resize(gpui::size(gpui::px(800.), gpui::px(500.)));
    let draw = |cx: &mut gpui::VisualTestContext| {
        for _ in 0..4 {
            cx.run_until_parked();
            cx.update(|window, cx| {
                window.refresh();
                window.draw(cx).clear(cx)
            });
        }
    };
    pane.update(cx, |p, cx| p.load(cx));
    draw(cx);
    assert_eq!(pane.read_with(cx, |p, _| p.entries.len()), 60);
    let list = pane.read_with(cx, |p, _| p.scroll.0.borrow().base_handle.bounds());
    let low = gpui::point(list.center().x, list.bottom() - gpui::px(6.));
    let right_click = |cx: &mut gpui::VisualTestContext| {
        cx.simulate_mouse_down(low, gpui::MouseButton::Right, gpui::Modifiers::none());
        cx.simulate_mouse_up(low, gpui::MouseButton::Right, gpui::Modifiers::none());
        pane.update(cx, |p, _| p.menu.take().map(|m| m.1))
    };
    // The bottom of the pane is a file's row until it's scrolled to the end.
    assert_eq!(right_click(cx), Some(true));
    pane.update(cx, |p, _| {
        let h = p.scroll.0.borrow().base_handle.clone();
        h.set_offset(gpui::point(gpui::px(0.), -h.max_offset().y));
    });
    draw(cx);
    assert_eq!(right_click(cx), Some(false));
    let _ = std::fs::remove_dir_all(&dir);
}

/// The Editor's status bar goes under the tree too, and the files' leaves out the free space in a
/// narrow pane.
#[gpui::test]
fn the_status_bar_fits_the_pane(cx: &mut gpui::TestAppContext) {
    let dir = std::env::temp_dir().join(format!("ferry-status-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("a.txt"), "x").unwrap();
    let path = ferry_core::platform::app_path(&dir);
    cx.update(|cx| {
        cx.set_global(crate::theme::Theme::new(
            gpui::WindowAppearance::Light,
            Default::default(),
        ));
        cx.set_global(crate::settings::Prefs::default());
    });
    let file = format!("{path}/a.txt");
    let (pane, cx) = cx.add_window_view(|_, cx| {
        let mut p = super::Pane::new(Default::default(), path, cx);
        p.view = super::View::List;
        p.preview_on = false;
        p
    });
    cx.executor().allow_parking();
    let draw = |cx: &mut gpui::VisualTestContext, w: f32| {
        cx.simulate_resize(gpui::size(gpui::px(w), gpui::px(500.)));
        for _ in 0..4 {
            cx.run_until_parked();
            cx.update(|window, cx| {
                window.refresh();
                window.draw(cx).clear(cx)
            });
        }
    };
    draw(cx, 400.);
    pane.update(cx, |p, _| {
        p.space = vec![ferry_core::device::Space {
            free: 1,
            total: 2,
            name: String::new(),
            path: String::new(),
        }]
    });
    draw(cx, 400.);
    // Bounds from an earlier frame stay when what they were for is gone, so it's drawn when it
    // moves with the pane's edge.
    let drawn = |cx: &mut gpui::VisualTestContext, w: f32| {
        draw(cx, w);
        let before = cx.debug_bounds("free-space");
        draw(cx, w + 20.);
        cx.debug_bounds("free-space") != before
    };
    assert!(!drawn(cx, 400.));
    assert!(drawn(cx, 800.));
    // The Editor with no file shown, then with one.
    pane.update(cx, |p, cx| p.set_view(super::View::Code, cx));
    draw(cx, 800.);
    let width =
        |cx: &mut gpui::VisualTestContext| cx.debug_bounds("code-status").unwrap().size.width;
    assert_eq!(width(cx), gpui::px(800.));
    pane.update(cx, |p, cx| p.open_editor(file, cx));
    draw(cx, 900.);
    assert!(pane.read_with(cx, |p, _| p.doc().is_some()));
    assert_eq!(width(cx), gpui::px(900.));
    let _ = std::fs::remove_dir_all(&dir);
}

/// A text file the preview shows is in the Editor's preview tab when the Editor is picked; a
/// picture isn't, nor is a file with the preview closed.
#[gpui::test]
fn the_editor_shows_the_text_file_previewed(cx: &mut gpui::TestAppContext) {
    let dir = std::env::temp_dir().join(format!("ferry-editor-previewed-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("a.rs"), "fn main() {}\n").unwrap();
    std::fs::write(dir.join("b.png"), "not a picture").unwrap();
    let path = ferry_core::platform::app_path(&dir);
    cx.update(|cx| {
        cx.set_global(crate::theme::Theme::new(
            gpui::WindowAppearance::Light,
            Default::default(),
        ));
        cx.set_global(crate::settings::Prefs::default());
    });
    let (pane, cx) = cx.add_window_view(|_, cx| {
        let mut p = super::Pane::new(Default::default(), path.clone(), cx);
        p.view = super::View::List;
        p.preview_on = false;
        p
    });
    cx.executor().allow_parking();
    pane.update(cx, |p, cx| p.load(cx));
    cx.run_until_parked();
    let pick = |name: &str, preview: bool, cx: &mut gpui::VisualTestContext| {
        pane.update(cx, |p, cx| {
            p.set_view(super::View::List, cx);
            p.preview_on = preview;
            p.selected = p
                .entries
                .iter()
                .position(|e| e.name == name)
                .into_iter()
                .collect();
            assert_eq!(p.selected.len(), 1);
            p.set_view(super::View::Code, cx);
        });
        cx.run_until_parked();
        pane.read_with(cx, |p, cx| p.doc().map(|d| d.read(cx).path().to_string()))
    };
    assert_eq!(pick("a.rs", false, cx), None);
    assert_eq!(pick("b.png", true, cx), None);
    assert_eq!(pick("a.rs", true, cx), Some(format!("{path}/a.rs")));
    // In the preview tab, as a file clicked in the tree is.
    assert!(pane.read_with(cx, |p, _| p.loose.is_some()));
    let _ = std::fs::remove_dir_all(&dir);
}

/// The first file opened from the Editor's tree leaves the tree's folders open; one opened from the
/// list starts the tree at its folder again.
#[gpui::test]
fn opening_a_file_in_the_editor_keeps_its_folders_open(cx: &mut gpui::TestAppContext) {
    let dir = std::env::temp_dir().join(format!("ferry-editor-tree-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("sub")).unwrap();
    std::fs::write(dir.join("sub/a.rs"), "fn main() {}\n").unwrap();
    std::fs::write(dir.join("b.rs"), "fn b() {}\n").unwrap();
    let path = ferry_core::platform::app_path(&dir);
    cx.update(|cx| {
        cx.set_global(crate::theme::Theme::new(
            gpui::WindowAppearance::Light,
            Default::default(),
        ));
        cx.set_global(crate::settings::Prefs::default());
    });
    let (pane, cx) = cx.add_window_view(|_, cx| {
        let mut p = super::Pane::new(Default::default(), path.clone(), cx);
        p.view = super::View::Code;
        p.preview_on = false;
        p
    });
    cx.executor().allow_parking();
    let sub = format!("{path}/sub");
    pane.update(cx, |p, cx| {
        p.load(cx);
        p.toggle_code_dir(sub.clone(), cx);
    });
    cx.run_until_parked();
    let file = format!("{sub}/a.rs");
    pane.update(cx, |p, cx| p.preview_text(file.clone(), cx));
    cx.run_until_parked();
    pane.read_with(cx, |p, cx| {
        assert_eq!(p.doc().unwrap().read(cx).path(), file);
        assert!(p.code_open.contains_key(&sub));
    });
    pane.update(cx, |p, cx| {
        p.close_shown_doc(cx);
        p.set_view(super::View::List, cx);
        p.open_editor(format!("{path}/b.rs"), cx);
    });
    cx.run_until_parked();
    pane.read_with(cx, |p, _| {
        assert!(p.doc().is_some());
        assert!(p.code_open.is_empty());
    });
    let _ = std::fs::remove_dir_all(&dir);
}

/// A folder among a search's results opens in the Search tab, and Back goes to the search; the
/// files are covered while the preview fills the pane.
#[gpui::test]
fn a_result_opens_in_the_search_tab(cx: &mut gpui::TestAppContext) {
    use super::{Reopen, TabKind};
    let dir = std::env::temp_dir().join(format!("ferry-result-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("sub")).unwrap();
    let path = ferry_core::platform::app_path(&dir);
    cx.update(|cx| {
        cx.set_global(crate::theme::Theme::new(
            gpui::WindowAppearance::Light,
            Default::default(),
        ));
        cx.set_global(crate::settings::Prefs::default());
    });
    let (pane, cx) = cx.add_window_view(|_, cx| {
        let mut p = super::Pane::new(Default::default(), path.clone(), cx);
        p.view = super::View::List;
        p
    });
    cx.executor().allow_parking();
    let sub = format!("{path}/sub");
    // Its own folder too, which the results are shown over.
    for to in [sub, path.clone()] {
        cx.run_until_parked();
        pane.update(cx, |p, cx| {
            p.put_found("words".into(), vec![], None, None);
            assert!(p.kind() == TabKind::Search);
            p.go("pc", to.clone(), cx);
        });
        cx.run_until_parked();
        pane.update_in(cx, |p, window, cx| {
            assert!(p.kind() == TabKind::Files);
            assert_eq!(p.path, to);
            p.back(&super::Back, window, cx);
            assert_eq!(p.path, path);
            assert!(matches!(&p.reopen, Some(Reopen::Search(q)) if q == "words"));
            // Not run here: it would ask the computer's fsd.
            p.reopen = None;
        });
    }
    // From the path bar: the tab is named by the words, and Back and Forward go between the folder
    // and the search.
    std::fs::write(dir.join("sub/needle.txt"), "x").unwrap();
    cx.run_until_parked();
    pane.update(cx, |p, cx| p.search_typed("needle".into(), cx));
    let found = |p: &mut super::Pane, cx: &mut gpui::Context<super::Pane>| {
        assert!(p.kind() == TabKind::Search);
        assert_eq!(p.tab_name(cx).as_ref(), "`needle`");
        assert_eq!(p.entries.len(), 1);
        assert_eq!(p.entries[0].name, "needle.txt");
    };
    cx.run_until_parked();
    pane.update(cx, found);
    // Listed again, it's the search again.
    pane.update(cx, |p, cx| p.load(cx));
    cx.run_until_parked();
    pane.update_in(cx, |p, window, cx| {
        found(p, cx);
        p.back(&super::Back, window, cx);
    });
    cx.run_until_parked();
    pane.update_in(cx, |p, window, cx| {
        assert!(p.kind() == TabKind::Files);
        assert_eq!(p.filter_text, "");
        assert_eq!(p.entries[0].name, "sub");
        p.forward(&super::Forward, window, cx);
    });
    cx.run_until_parked();
    pane.update(cx, found);
    // Words in the filter box narrow the folder, which stays a folder's tab.
    pane.update(cx, |p, cx| p.close_filter(cx));
    pane.update(cx, |p, cx| p.search("needle".into(), cx));
    cx.run_until_parked();
    pane.update(cx, |p, _| {
        assert!(p.kind() == TabKind::Files);
        assert_eq!(p.entries.len(), 1);
    });
    pane.update(cx, |p, cx| {
        p.preview_on = true;
        assert!(!p.covered(cx));
        p.preview.update(cx, |v, _| v.max = true);
        p.row_w.set(900.);
        assert!(p.covered(cx));
        // Too narrow for the preview: the files are shown.
        p.row_w.set(100.);
        assert!(!p.covered(cx));
    });
    let _ = std::fs::remove_dir_all(&dir);
}

/// In columns, a folder opened from elsewhere is the first column; one gone to from the files
/// keeps the columns before it.
#[gpui::test]
fn a_folder_opened_from_elsewhere_starts_the_columns(cx: &mut gpui::TestAppContext) {
    let dir = std::env::temp_dir().join(format!("ferry-root-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("a/b")).unwrap();
    std::fs::write(dir.join("a/b/c.txt"), "x").unwrap();
    let path = ferry_core::platform::app_path(&dir);
    cx.update(|cx| {
        cx.set_global(crate::theme::Theme::new(
            gpui::WindowAppearance::Light,
            Default::default(),
        ));
        cx.set_global(crate::settings::Prefs::default());
    });
    let (pane, cx) = cx.add_window_view(|_, cx| {
        let mut p = super::Pane::new(Default::default(), path.clone(), cx);
        p.view = super::View::Columns;
        p.restore_columns(None, cx);
        p
    });
    cx.executor().allow_parking();
    cx.run_until_parked();
    let (a, b) = (format!("{path}/a"), format!("{path}/a/b"));
    let at = |p: &super::Pane| (p.path.clone(), p.col_root().unwrap(), p.columns.len());
    pane.update(cx, |p, cx| p.go("pc", b.clone(), cx));
    cx.run_until_parked();
    pane.read_with(cx, |p, _| assert_eq!(at(p), (b.clone(), path.clone(), 2)));
    // What a search in the palette found, its folder shown already or not.
    for from in [&b, &path] {
        pane.update(cx, |p, cx| p.open_place("pc", path.clone(), cx));
        pane.update(cx, |p, cx| p.go("pc", from.clone(), cx));
        cx.run_until_parked();
        pane.update(cx, |p, cx| p.show_file("pc", format!("{b}/c.txt"), cx));
        cx.run_until_parked();
        pane.read_with(cx, |p, _| {
            assert_eq!(at(p), (b.clone(), b.clone(), 0));
            assert_eq!(p.chosen().len(), 1);
        });
    }
    // A Search tab's result.
    pane.update(cx, |p, cx| p.open_place("pc", path.clone(), cx));
    cx.run_until_parked();
    pane.update(cx, |p, cx| {
        p.put_found("words".into(), vec![], None, None);
        p.go("pc", a.clone(), cx);
    });
    cx.run_until_parked();
    pane.read_with(cx, |p, _| assert_eq!(at(p), (a.clone(), a.clone(), 0)));
    let _ = std::fs::remove_dir_all(&dir);
}

/// A script runs on what's picked, else on all of a search's results, never on the folder
/// under them; and what it lists is a Search tab.
#[gpui::test]
fn a_script_runs_on_a_searchs_results_and_lists_its_own(cx: &mut gpui::TestAppContext) {
    use super::{Reopen, TabKind};
    let dir = std::env::temp_dir().join(format!("ferry-script-items-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("sub")).unwrap();
    std::fs::write(dir.join("under.txt"), "x").unwrap();
    std::fs::write(dir.join("sub/one.txt"), "x").unwrap();
    std::fs::write(dir.join("sub/two.txt"), "x").unwrap();
    let path = ferry_core::platform::app_path(&dir);
    cx.update(|cx| {
        cx.set_global(crate::theme::Theme::new(
            gpui::WindowAppearance::Light,
            Default::default(),
        ));
        cx.set_global(crate::settings::Prefs::default());
    });
    let (pane, cx) =
        cx.add_window_view(|_, cx| super::Pane::new(Default::default(), path.clone(), cx));
    cx.executor().allow_parking();
    cx.run_until_parked();
    let entry = |name: &str| super::Entry {
        name: name.into(),
        path: format!("{path}/sub/{name}"),
        ..Default::default()
    };
    let (one, two) = (entry("one.txt"), entry("two.txt"));
    let names =
        |p: &super::Pane| -> Vec<String> { p.entries.iter().map(|e| e.name.clone()).collect() };
    // A folder with nothing picked: the folder.
    pane.read_with(cx, |p, _| {
        let (items, searched) = p.script_items().unwrap();
        assert!(items.is_empty() && searched.is_none());
    });
    pane.update(cx, |p, cx| {
        p.put_found(
            "ext:txt".into(),
            vec![one.clone(), two.clone()],
            Some(2),
            None,
        );
        let (items, searched) = p.script_items().unwrap();
        assert_eq!(items, [one.path.clone(), two.path.clone()]);
        let s = searched.unwrap();
        assert_eq!(
            (s.text.as_str(), s.dir, s.complete),
            ("ext:txt", None, false)
        );
        p.selected = [1].into();
        assert_eq!(p.script_items().unwrap().0, std::slice::from_ref(&two.path));
        // The filter box narrows the results: the folder under them isn't shown.
        p.filter_text = "two".into();
        p.apply_filter(cx);
        assert_eq!(names(p), ["two.txt"]);
        assert_eq!(p.script_items().unwrap().0, std::slice::from_ref(&two.path));
        // Enter in the box as well, with nothing to search the subfolders of.
        p.search("under".into(), cx);
        assert!(!p.searching && p.kind() == TabKind::Search);
        p.filter_text = "under".into();
        p.apply_filter(cx);
        assert!(names(p).is_empty());
        assert!(p.script_items().is_err());
        p.close_filter(cx);
        assert_eq!(names(p), ["one.txt", "two.txt"]);
        // Until the results are in, there's nothing to run on.
        p.searching = true;
        assert!(p.script_items().is_err());
        p.searching = false;
        p.put_found("none".into(), vec![], None, None);
        assert!(p.script_items().is_err());
    });
    // A search from the path bar is of the folder shown.
    pane.update(cx, |p, cx| {
        p.go("pc", path.clone(), cx);
        p.search_typed("one".into(), cx);
        assert!(p.script_items().is_err());
    });
    cx.run_until_parked();
    pane.update(cx, |p, cx| {
        let (items, searched) = p.script_items().unwrap();
        assert_eq!(items, std::slice::from_ref(&one.path));
        assert_eq!(searched.unwrap().dir, Some(path.clone()));
        // What a script lists, before the folder is read.
        p.go("pc", path.clone(), cx);
        p.show_listed(
            ferry_core::scripts::Shown {
                title: "Picked out".into(),
                entries: vec![one.clone(), two.clone()],
            },
            "listed by a script",
            cx,
        );
    });
    cx.run_until_parked();
    pane.update(cx, |p, cx| {
        assert!(p.kind() == TabKind::Search);
        assert_eq!(p.tab_name(cx).as_ref(), "Picked out");
        assert_eq!(names(p), ["one.txt", "two.txt"]);
        assert_eq!(p.script_items().unwrap().1.unwrap().dir, None);
    });
    // Listed again, what's gone is left out; Back and Forward go from it and to it.
    std::fs::remove_file(dir.join("sub/two.txt")).unwrap();
    pane.update(cx, |p, cx| p.load(cx));
    cx.run_until_parked();
    pane.update(cx, |p, cx| {
        assert_eq!(names(p), ["one.txt"]);
        p.go("pc", path.clone(), cx);
    });
    cx.run_until_parked();
    pane.update_in(cx, |p, window, cx| {
        assert!(p.kind() == TabKind::Files);
        assert_eq!(names(p), ["sub", "under.txt"]);
        p.back(&super::Back, window, cx);
        assert!(matches!(&p.reopen, Some(Reopen::Listed(_))));
        assert!(p.script_items().is_err());
    });
    cx.run_until_parked();
    pane.read_with(cx, |p, _| {
        assert!(p.kind() == TabKind::Search);
        assert_eq!(names(p), ["one.txt"]);
    });
    let _ = std::fs::remove_dir_all(&dir);
}

/// What a pane says is handed over once, though it's never drawn (a tab not shown), the same words
/// again too; work going on stays with it.
#[gpui::test]
fn a_pane_hands_over_what_it_says(cx: &mut gpui::TestAppContext) {
    use super::{Again, Notice};
    cx.update(|cx| cx.set_global(crate::settings::Prefs::default()));
    let pane = cx.update(|cx| cx.new(|cx| super::Pane::new(Default::default(), "/".into(), cx)));
    pane.update(cx, |p, cx| {
        p.notice = None;
        for _ in 0..2 {
            p.tell("Copied 1 file.".into(), false, cx);
            let said = p.take_said().unwrap();
            assert_eq!((said.words.as_str(), said.error), ("Copied 1 file.", false));
            assert!(p.take_said().is_none());
        }
        p.notice = Some(Notice::Working("Making a".into()));
        assert!(p.take_said().is_none());
        assert_eq!(p.doing_now().as_deref(), Some("Making a"));
        // A stopped copy comes with what Retry runs.
        let again = Again {
            src: "pc".into(),
            paths: vec!["/a".into()],
            to: ("pc".into(), "/b".into()),
            moving: false,
            replace: false,
            choices: Default::default(),
        };
        p.tell_again("Stopped.".into(), true, Some(again.clone()), None, cx);
        assert_eq!(p.take_said().unwrap().again, Some(again));
        assert!(p.doing_now().is_none());
    });
}

/// What a search found comes with its query, to save the list while that search is shown.
#[cfg(feature = "fsd")]
#[gpui::test]
fn what_a_search_found_can_be_saved_from_its_notification(cx: &mut gpui::TestAppContext) {
    cx.update(|cx| cx.set_global(crate::settings::Prefs::default()));
    let pane = cx.update(|cx| cx.new(|cx| super::Pane::new(Default::default(), "/".into(), cx)));
    pane.update(cx, |p, _| {
        p.put_found("one".into(), vec![], None, None);
        let said = p.take_said().unwrap();
        assert_eq!(said.found.as_deref(), Some("one"));
        assert!(p.shows_search(said.found.as_deref()));
        p.put_found("two".into(), vec![], None, None);
        assert!(!p.shows_search(said.found.as_deref()));
        // A message without a search has nothing to save.
        assert!(!p.shows_search(None));
    });
}

/// A pane with the dialogs that ask for a name or an answer over it, as the window draws it.
struct Asked(gpui::Entity<super::Pane>);

impl gpui::Render for Asked {
    fn render(
        &mut self,
        window: &mut gpui::Window,
        cx: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        use gpui::{ParentElement, Styled};
        let naming = crate::ask::name::layer(window, cx);
        let asking = crate::ask::layer(window, cx);
        let password = crate::ask::password::layer(window, cx);
        let choosing = crate::ask::options::layer(window, cx);
        let from_web = crate::ask::web::layer(window, cx);
        gpui::div()
            .size_full()
            .child(self.0.clone())
            .children(naming)
            .children(asking)
            .children(password)
            .children(choosing)
            .children(from_web)
    }
}

/// The clipboard's address is offered; one that can't be right is said and the dialog stays; Tab
/// goes to the name.
#[gpui::test]
fn a_web_address_is_asked_for(cx: &mut gpui::TestAppContext) {
    use ferry_core::files::web::Ask;
    cx.update(|cx| {
        cx.set_global(crate::theme::Theme::new(
            gpui::WindowAppearance::Light,
            Default::default(),
        ));
        cx.set_global(crate::settings::Prefs::default());
        crate::text_field::bind_keys(cx);
    });
    let (host, cx) = cx.add_window_view(|_, cx| {
        Asked(cx.new(|cx| super::Pane::idle(Default::default(), "/".into(), cx)))
    });
    let got = std::rc::Rc::new(std::cell::RefCell::new(Vec::<Ask>::new()));
    let draw = |cx: &mut gpui::VisualTestContext| {
        for _ in 0..3 {
            cx.run_until_parked();
            cx.update(|window, cx| {
                window.refresh();
                window.draw(cx).clear(cx)
            });
        }
    };
    let ask = |copied: &str, cx: &mut gpui::VisualTestContext| {
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(copied.into()));
        let got = got.clone();
        cx.update(|_, cx| {
            let done = move |a: Ask, _: &mut gpui::Window, _: &mut gpui::App| {
                got.borrow_mut().push(a);
            };
            crate::ask::web::ask_for("Den".into(), "/in".into(), done, cx)
        });
        draw(cx);
    };
    ask(" https://example.com/a.iso\n", cx);
    cx.simulate_keystrokes("tab");
    cx.simulate_input("b.iso");
    cx.simulate_keystrokes("enter");
    draw(cx);
    assert!(!cx.update(|_, cx| crate::ask::web::asking(cx)));
    let first = got.borrow_mut().pop().unwrap();
    assert_eq!(
        (&*first.url, &*first.folder, &*first.name),
        ("https://example.com/a.iso", "/in", "b.iso")
    );

    ask("some words", cx);
    cx.simulate_input("example.com/a.iso");
    cx.simulate_keystrokes("enter");
    draw(cx);
    assert!(cx.update(|_, cx| crate::ask::web::asking(cx)));
    assert!(got.borrow().is_empty());
    cx.simulate_keystrokes("escape");
    draw(cx);
    assert!(!cx.update(|_, cx| crate::ask::web::asking(cx)));

    // The computer Ferry runs on isn't asked to.
    let pane = host.read_with(cx, |h, _| h.0.clone());
    pane.update_in(cx, |p, window, cx| {
        p.download_from_web(&super::DownloadFromWeb, window, cx);
        assert!(p.take_said().is_some());
    });
}

#[gpui::test]
fn what_is_picked_is_archived_under_the_name_typed(cx: &mut gpui::TestAppContext) {
    let top = std::env::temp_dir().join(format!("ferry-archive-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&top);
    let dir = top.join("Trip");
    std::fs::create_dir_all(dir.join("photos")).unwrap();
    std::fs::write(dir.join("photos/a.txt"), "x").unwrap();
    let path = ferry_core::platform::app_path(&dir);
    cx.update(|cx| {
        cx.set_global(crate::theme::Theme::new(
            gpui::WindowAppearance::Light,
            Default::default(),
        ));
        cx.set_global(crate::settings::Prefs::default());
        crate::text_field::bind_keys(cx);
    });
    let (host, cx) = cx.add_window_view(|_, cx| {
        Asked(cx.new(|cx| {
            let mut p = super::Pane::new(Default::default(), path.clone(), cx);
            p.view = super::View::List;
            p.preview_on = false;
            p
        }))
    });
    let pane = host.read_with(cx, |h, _| h.0.clone());
    cx.executor().allow_parking();
    pane.update(cx, |p, cx| p.load(cx));
    cx.run_until_parked();
    let draw = |cx: &mut gpui::VisualTestContext| {
        for _ in 0..3 {
            cx.run_until_parked();
            cx.update(|window, cx| {
                window.refresh();
                window.draw(cx).clear(cx)
            });
        }
    };
    let ask = |cx: &mut gpui::VisualTestContext| {
        pane.update_in(cx, |p, window, cx| {
            p.select_all(&super::SelectAll, window, cx);
            p.archive_as_zip(&super::ArchiveAsZip, window, cx);
        });
        draw(cx);
    };
    let said = |cx: &mut gpui::VisualTestContext| {
        pane.read_with(cx, |p, _| match &p.notice {
            Some(super::Notice::Done(m)) => m.clone(),
            _ => String::new(),
        })
    };
    // Escape makes nothing; Enter takes the name offered, the folder's own.
    ask(cx);
    cx.simulate_keystrokes("escape");
    draw(cx);
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
    ask(cx);
    cx.simulate_keystrokes("enter");
    draw(cx);
    assert_eq!(said(cx), "Made photos.zip from photos: 1 file.");
    // Two picked: a name that's taken keeps the dialog open, to type another over it.
    ask(cx);
    cx.simulate_input("photos");
    cx.simulate_keystrokes("enter");
    draw(cx);
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 2);
    cx.simulate_input("2");
    cx.simulate_keystrokes("enter");
    draw(cx);
    assert_eq!(said(cx), "Made photos2.zip from 2 items: 2 files.");
    // A tar's name typed over the name offered, before its .zip, makes that tar.
    ask(cx);
    cx.simulate_input("photos.tar.gz");
    cx.simulate_keystrokes("enter");
    draw(cx);
    assert_eq!(said(cx), "Made photos.tar.gz from 3 items: 3 files.");
    // The name offered for several is that of the folder they're in.
    ask(cx);
    cx.simulate_keystrokes("enter");
    draw(cx);
    assert_eq!(said(cx), "Made Trip.zip from 4 items: 4 files.");
    pane.update(cx, |p, _| {
        // Not for one file, nor for several a search found.
        p.selected = p.entries.iter().position(|e| !e.dir).into_iter().collect();
        assert!(!p.can_archive());
        p.selected = (0..p.entries.len()).collect();
        assert!(p.can_archive());
        p.found = Some(("words".into(), true));
        assert!(!p.can_archive());
    });
    assert!(dir.join("photos/a.txt").exists());
    let _ = std::fs::remove_dir_all(&top);
}

/// The sidebar's Search all of a server: an empty filter box on its top folder, whose words are
/// looked for in the server's whole index.
#[gpui::test]
fn all_of_a_server_is_searched(cx: &mut gpui::TestAppContext) {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let at = format!("127.0.0.1:{}", listener.local_addr().unwrap().port());
    // An Everything server: one drive, and a file two folders down for any other search.
    std::thread::spawn(move || {
        for s in listener.incoming() {
            let mut s = s.unwrap();
            let mut buf = [0u8; 4096];
            let n = s.read(&mut buf).unwrap();
            let asked = String::from_utf8_lossy(&buf[..n]).to_string();
            let body = if asked.contains("search=root%3A") {
                r#"{"totalResults":1,"results":[{"type":"folder","name":"C:","path":""}]}"#
            } else if asked.contains("search=%22needle%22") {
                r#"{"totalResults":1,"results":[{"type":"file","name":"needle.txt","path":"C:\\a\\b","size":"3"}]}"#
            } else {
                r#"{"totalResults":0,"results":[]}"#
            };
            let _ = write!(
                s,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    cx.update(|cx| {
        cx.set_global(crate::theme::Theme::new(
            gpui::WindowAppearance::Light,
            Default::default(),
        ));
        cx.set_global(crate::settings::Prefs::default());
    });
    let st: std::sync::Arc<ferry_core::state::AppState> = Default::default();
    let info = ferry_core::servers::everything::connect(&st, &at, None, None).unwrap();
    let (pane, cx) = cx.add_window_view(|_, cx| {
        let mut p = super::Pane::new(st, crate::places::home(), cx);
        p.preview_on = false;
        p
    });
    cx.executor().allow_parking();
    pane.update_in(cx, |p, window, cx| {
        p.open_place(&info.id, "/".into(), cx);
        // Words left in the box from before.
        p.find(&super::Find, window, cx);
        p.set_filter_text("old", cx);
        p.search_all("PC", window, cx);
    });
    cx.run_until_parked();
    let field = pane.update_in(cx, |p, window, cx| {
        assert_eq!((p.filter_text.as_str(), p.entries.len()), ("", 1));
        let f = p.filter.as_ref().unwrap().0.clone();
        assert!(f.read(cx).focused(window));
        f
    });
    cx.simulate_input("needle");
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(2));
    cx.run_until_parked();
    pane.read_with(cx, |p, cx| {
        assert_eq!(p.filter_text, "needle");
        assert_eq!(
            p.entries
                .iter()
                .map(|e| e.path.as_str())
                .collect::<Vec<_>>(),
            ["/C:/a/b/needle.txt"]
        );
        assert_eq!(field.read(cx).hint(), "Search all of PC");
    });
    // In a folder the box is for that folder again.
    pane.update(cx, |p, cx| p.go(&info.id, "/C:".into(), cx));
    field.read_with(cx, |f, _| assert_eq!(f.hint(), super::filter::FILTER_HINT));
}

/// A Search tab with more of fsd's results to come has Load more under them, the list's width;
/// with all of them, none.
#[gpui::test]
fn a_search_with_more_to_come_has_load_more(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = ferry_core::platform::app_path(dir.path());
    cx.update(|cx| {
        cx.set_global(crate::theme::Theme::new(
            gpui::WindowAppearance::Light,
            Default::default(),
        ));
        cx.set_global(crate::settings::Prefs::default());
    });
    let (pane, cx) =
        cx.add_window_view(|_, cx| super::Pane::new(Default::default(), path.clone(), cx));
    cx.executor().allow_parking();
    cx.run_until_parked();
    let found = |n: usize| -> Vec<super::Entry> {
        (0..n)
            .map(|i| super::Entry {
                name: format!("ferry{i}.txt"),
                path: format!("{path}/ferry{i}.txt"),
                ..Default::default()
            })
            .collect()
    };
    // Bounds from an earlier frame stay when what they were for is gone: the bar's width
    // follows the window's only while it's drawn.
    let width = |cx: &mut gpui::VisualTestContext, w: f32| {
        cx.simulate_resize(gpui::size(gpui::px(w), gpui::px(600.)));
        for _ in 0..4 {
            cx.run_until_parked();
            cx.update(|window, cx| {
                window.refresh();
                window.draw(cx).clear(cx)
            });
        }
        cx.debug_bounds("found-more").map(|b| b.size.width)
    };
    pane.update(cx, |p, cx| {
        p.show_found("ferry".into(), found(3), Some(3), None, cx)
    });
    assert_eq!(width(cx, 900.), Some(gpui::px(900.)));
    assert_eq!(width(cx, 700.), Some(gpui::px(700.)));
    pane.read_with(cx, |p, _| {
        assert!(matches!(&p.notice, Some(super::Notice::Found(s, _)) if s.contains("first ones")))
    });
    pane.update(cx, |p, cx| {
        p.show_found("ferry".into(), found(3), None, None, cx)
    });
    let left = width(cx, 700.);
    assert_eq!(width(cx, 900.), left);
}

/// A search's time in the status bar.
#[test]
fn a_search_says_how_long_it_took() {
    use super::helpers::took_text;
    use std::time::Duration;
    let ms = Duration::from_millis;
    assert_eq!(took_text(Duration::from_micros(300)), "under 1 ms");
    assert_eq!(took_text(ms(8)), "8 ms");
    assert_eq!(took_text(ms(999)), "999 ms");
    assert_eq!(took_text(ms(1234)), "1.2 s");
    assert_eq!(took_text(ms(125_400)), "2 min 5 s");
}

/// In the thumbnails, a file being renamed has the field in its tile, which takes the keys typed:
/// the name typed there is the file's new name.
#[gpui::test]
fn a_tile_is_renamed_by_typing_in_it(cx: &mut gpui::TestAppContext) {
    let dir = std::env::temp_dir().join(format!("ferry-tile-rename-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("old.txt"), "x").unwrap();
    let path = ferry_core::platform::app_path(&dir);
    cx.update(|cx| {
        cx.set_global(crate::theme::Theme::new(
            gpui::WindowAppearance::Light,
            Default::default(),
        ));
        cx.set_global(crate::settings::Prefs::default());
        crate::text_field::bind_keys(cx);
    });
    let (pane, cx) =
        cx.add_window_view(|_, cx| super::Pane::new(Default::default(), path.clone(), cx));
    cx.executor().allow_parking();
    cx.run_until_parked();
    pane.update(cx, |p, cx| p.set_view(super::View::Thumbs, cx));
    // Drawn as thumbnails (which takes the keys to the pane) before the rename starts.
    cx.run_until_parked();
    cx.update(|window, cx| {
        pane.update(cx, |p, cx| {
            let e = p
                .entries
                .iter()
                .find(|e| e.name == "old.txt")
                .unwrap()
                .clone();
            p.rename_entry(&e, window, cx);
        })
    });
    cx.run_until_parked();
    // The name without its extension is selected: typing replaces it.
    cx.simulate_input("new");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    let renamed = || dir.join("new.txt").exists() && !dir.join("old.txt").exists();
    for _ in 0..200 {
        if renamed() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
        cx.run_until_parked();
    }
    assert!(
        renamed(),
        "{:?}",
        std::fs::read_dir(&dir).unwrap().collect::<Vec<_>>()
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[gpui::test]
fn a_drive_listed_shows_its_space(cx: &mut gpui::TestAppContext) {
    let dir = std::env::temp_dir();
    let path = ferry_core::platform::app_path(&dir);
    cx.update(|cx| {
        cx.set_global(crate::theme::Theme::new(
            gpui::WindowAppearance::Light,
            Default::default(),
        ));
        cx.set_global(crate::settings::Prefs::default());
    });
    let (pane, cx) = cx.add_window_view(|_, cx| super::Pane::new(Default::default(), path, cx));
    let disk = |path: &str| ferry_core::device::Space {
        name: String::new(),
        free: 3 << 30,
        total: 4 << 30,
        path: path.into(),
    };
    pane.update(cx, |p, _| {
        p.space = vec![disk("/"), disk("/C:"), disk("/D:/"), disk("/Users")];
        for view in [super::View::Thumbs, super::View::Columns, super::View::Code] {
            p.view = view;
            assert!(p.disk_at("/C:").is_none(), "only the list has room for it");
        }
        p.view = super::View::List;
        // Windows' drives, as "/" lists them on the computer or a server.
        assert!(p.disk_at("/C:").is_some());
        assert!(p.disk_at("/D:").is_some());
        assert!(p.disk_at("/E:").is_none());
        // A folder on a disk, or where a Mac's or Linux's disk starts, isn't a drive.
        assert!(p.disk_at("/C:/Users").is_none());
        assert!(p.disk_at("/Users").is_none());
        assert!(p.disk_at("/").is_none());
        assert_eq!(
            super::view::free_words(p.disk_at("/C:").unwrap()),
            "3.0 GB free of 4.0 GB"
        );
    });
}

/// The arrow after a folder in the path bar lists its subfolders, in a list that scrolls, with
/// long names cut short; picking one goes there.
#[gpui::test]
fn an_arrow_in_the_path_lists_the_subfolders(cx: &mut gpui::TestAppContext) {
    let dir = std::env::temp_dir().join(format!("ferry-arrow-{}", std::process::id()));
    let long = "a folder with a name much too long to fit in the list beside the others".repeat(2);
    for i in 0..40 {
        std::fs::create_dir_all(dir.join(format!("sub{i:02}"))).unwrap();
    }
    std::fs::create_dir_all(dir.join(&long)).unwrap();
    std::fs::write(dir.join("a file.txt"), "not a folder").unwrap();
    let top = ferry_core::platform::app_path(&dir);
    let path = format!("{top}/sub05");
    cx.update(|cx| {
        cx.set_global(crate::theme::Theme::new(
            gpui::WindowAppearance::Light,
            Default::default(),
        ));
        cx.set_global(crate::settings::Prefs::default());
    });
    let (pane, cx) = cx.add_window_view(|_, cx| {
        let mut p = super::Pane::new(Default::default(), path.clone(), cx);
        p.view = super::View::List;
        p.preview_on = false;
        p
    });
    cx.executor().allow_parking();
    let draw = |cx: &mut gpui::VisualTestContext| {
        cx.simulate_resize(gpui::size(gpui::px(1400.), gpui::px(700.)));
        for _ in 0..4 {
            cx.run_until_parked();
            cx.update(|window, cx| {
                window.refresh();
                window.draw(cx).clear(cx)
            });
        }
    };
    draw(cx);
    // The last arrow is the one before "sub05": it lists the folder above.
    let id = |i: usize| -> &'static str { Box::leak(format!("crumb-arrow-{i}").into_boxed_str()) };
    let last = (1..64)
        .take_while(|&i| cx.debug_bounds(id(i)).is_some())
        .last()
        .unwrap();
    let arrow = cx.debug_bounds(id(last)).unwrap();
    cx.simulate_click(arrow.center(), gpui::Modifiers::none());
    draw(cx);
    let names = pane.read_with(cx, |p, _| p.sub_list.as_ref().unwrap().names.clone());
    let names = names.unwrap();
    assert_eq!(names.len(), 41, "the folders alone");
    assert_eq!(names[0], long, "in name order");
    let list = cx.debug_bounds("sub-list").unwrap();
    assert!(list.size.height <= gpui::px(360.), "it scrolls: {list:?}");
    let row = cx.debug_bounds("sub-list-0").unwrap();
    assert!(
        row.size.width < gpui::px(260.),
        "the long name is cut short: {row:?}"
    );
    // Picking one goes there, and the list closes.
    let pick = cx.debug_bounds("sub-list-2").unwrap();
    cx.simulate_click(pick.center(), gpui::Modifiers::none());
    draw(cx);
    pane.read_with(cx, |p, _| {
        assert_eq!(p.path, format!("{top}/sub01"));
        assert!(p.sub_list.is_none());
    });
    let _ = std::fs::remove_dir_all(&dir);
}

/// A folder renamed to the name of a folder beside it is combined with it, once asked: the pane
/// asks, and on yes says what's to move where.
#[gpui::test]
fn a_folder_renamed_to_a_name_taken_is_combined(cx: &mut gpui::TestAppContext) {
    let dir = std::env::temp_dir().join(format!("ferry-combine-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("A")).unwrap();
    std::fs::create_dir_all(dir.join("B")).unwrap();
    std::fs::write(dir.join("A/a.txt"), "a").unwrap();
    std::fs::write(dir.join("note.txt"), "n").unwrap();
    let top = ferry_core::platform::app_path(&dir);
    cx.update(|cx| {
        cx.set_global(crate::theme::Theme::new(
            gpui::WindowAppearance::Light,
            Default::default(),
        ));
        cx.set_global(crate::settings::Prefs::default());
    });
    let (pane, cx) =
        cx.add_window_view(|_, cx| super::Pane::new(Default::default(), top.clone(), cx));
    cx.executor().allow_parking();
    let got = std::rc::Rc::new(std::cell::RefCell::new(None));
    let seen = got.clone();
    let _sub = cx.update(|_, cx| {
        cx.subscribe(&pane, move |_, ev: &super::PaneEvent, _| {
            if let super::PaneEvent::Combine { from, into, paths } = ev {
                *seen.borrow_mut() = Some((from.clone(), into.clone(), paths.clone()));
            }
        })
    });
    pane.update(cx, |p, cx| {
        p.rename_or_combine(format!("{top}/A"), "B".into(), cx)
    });
    cx.run_until_parked();
    let title = cx.update(|_, cx| crate::ask::asked(cx));
    assert_eq!(title.as_deref(), Some("Combine “A” with “B”?"));
    cx.update(crate::ask::say_yes);
    cx.run_until_parked();
    assert_eq!(
        got.borrow().clone(),
        Some((
            format!("{top}/A"),
            format!("{top}/B"),
            vec![format!("{top}/A/a.txt")]
        ))
    );
    // A file given a folder's name isn't: it's a rename, which says the name is taken.
    pane.update(cx, |p, cx| {
        p.rename_or_combine(format!("{top}/note.txt"), "B".into(), cx)
    });
    cx.run_until_parked();
    assert_eq!(cx.update(|_, cx| crate::ask::asked(cx)), None);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A folder in the path bar drags as a folder in the list does, and what's dropped on one goes
/// into it: the folder shown, dragged onto the one two above, moves there.
#[gpui::test]
fn a_folder_in_the_path_drags_and_takes_drops(cx: &mut gpui::TestAppContext) {
    let dir = std::env::temp_dir().join(format!("ferry-crumb-drag-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("Aa/Bb")).unwrap();
    let top = ferry_core::platform::app_path(&dir);
    cx.update(|cx| {
        cx.set_global(crate::theme::Theme::new(
            gpui::WindowAppearance::Light,
            Default::default(),
        ));
        cx.set_global(crate::settings::Prefs::default());
    });
    let (pane, cx) = cx.add_window_view(|_, cx| {
        let mut p = super::Pane::new(Default::default(), format!("{top}/Aa/Bb"), cx);
        p.view = super::View::List;
        p.preview_on = false;
        p
    });
    cx.executor().allow_parking();
    let got = std::rc::Rc::new(std::cell::RefCell::new(None));
    let seen = got.clone();
    let _sub = cx.update(|_, cx| {
        cx.subscribe(&pane, move |_, ev: &super::PaneEvent, _| {
            if let super::PaneEvent::Drop { paths, to_dir, .. } = ev {
                *seen.borrow_mut() = Some((paths.clone(), to_dir.clone()));
            }
        })
    });
    let draw = |cx: &mut gpui::VisualTestContext| {
        cx.simulate_resize(gpui::size(gpui::px(2400.), gpui::px(600.)));
        for _ in 0..4 {
            cx.run_until_parked();
            cx.update(|window, cx| {
                window.refresh();
                window.draw(cx).clear(cx)
            });
        }
    };
    draw(cx);
    let name = dir.file_name().unwrap().to_string_lossy().to_string();
    let to: &'static str = Box::leak(format!("crumb-{name}").into_boxed_str());
    let from = cx.debug_bounds("crumb-Bb").unwrap().center();
    let into = cx.debug_bounds(to).unwrap().center();
    cx.simulate_mouse_down(from, gpui::MouseButton::Left, gpui::Modifiers::none());
    cx.simulate_mouse_move(
        from + gpui::point(gpui::px(-30.), gpui::px(0.)),
        Some(gpui::MouseButton::Left),
        gpui::Modifiers::none(),
    );
    draw(cx);
    cx.simulate_mouse_move(into, Some(gpui::MouseButton::Left), gpui::Modifiers::none());
    cx.simulate_mouse_up(into, gpui::MouseButton::Left, gpui::Modifiers::none());
    draw(cx);
    assert_eq!(
        got.borrow().clone(),
        Some((vec![format!("{top}/Aa/Bb")], top.clone()))
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// Run script ▸ shows a folder of scripts as an item whose scripts and folders open beside it,
/// a submenu a folder deep; pointing at a script closes the folders deeper than it.
#[gpui::test]
fn script_folders_open_as_submenus(cx: &mut gpui::TestAppContext) {
    use ferry_core::scripts::ScriptInfo;
    let dir = std::env::temp_dir().join(format!("ferry-script-menu-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = ferry_core::platform::app_path(&dir);
    let script = |folder: &str, name: &str| ScriptInfo {
        name: name.into(),
        path: format!("/scripts/{folder}/{name}.lua"),
        about: String::new(),
        folder: folder.into(),
        root: "/scripts".into(),
        ..Default::default()
    };
    cx.update(|cx| {
        cx.set_global(crate::theme::Theme::new(
            gpui::WindowAppearance::Light,
            Default::default(),
        ));
        cx.set_global(crate::settings::Prefs::default());
        cx.set_global(crate::scripts::Found(vec![
            script("", "top"),
            script("comics", "convert"),
            script("comics/old", "fix"),
        ]));
    });
    let (pane, cx) = cx.add_window_view(|_, cx| super::Pane::new(Default::default(), path, cx));
    cx.executor().allow_parking();
    cx.simulate_resize(gpui::size(gpui::px(900.), gpui::px(600.)));
    let draw = |cx: &mut gpui::VisualTestContext| {
        for _ in 0..4 {
            cx.run_until_parked();
            cx.update(|window, cx| {
                window.refresh();
                window.draw(cx).clear(cx)
            });
        }
    };
    // The folder's menu, with Run script ▸ open and its comics folder open in it (as pointing at
    // them does).
    pane.update(cx, |p, _| {
        p.menu = Some((gpui::point(gpui::px(20.), gpui::px(20.)), false));
        p.sub = Some("script");
        *p.script_open.borrow_mut() = vec!["comics".into()];
    });
    draw(cx);
    let comics = pane.read_with(cx, |p, _| p.folder_at.borrow().get(&1).copied());
    let comics = comics.expect("the comics folder's submenu is shown");
    // Its first item is the folder in it, old: pointing at it opens it beside.
    let at = gpui::point(
        comics.center().x,
        comics.top() + gpui::px(2. + crate::theme::size::CTL_MD / 2.),
    );
    cx.simulate_mouse_move(at, None, gpui::Modifiers::none());
    draw(cx);
    assert_eq!(
        pane.read_with(cx, |p, _| p.script_open.borrow().clone()),
        ["comics", "old"]
    );
    assert!(pane.read_with(cx, |p, _| p.folder_at.borrow().contains_key(&2)));
    // Its second, the script convert: old closes, comics stays open.
    let at = gpui::point(at.x, at.y + gpui::px(crate::theme::size::CTL_MD));
    cx.simulate_mouse_move(at, None, gpui::Modifiers::none());
    draw(cx);
    assert_eq!(
        pane.read_with(cx, |p, _| p.script_open.borrow().clone()),
        ["comics"]
    );
    assert!(pane.read_with(cx, |p, _| p.menu.is_some()));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_script_is_in_its_folder_and_those_around_it() {
    use super::menu::in_folder;
    let open = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    assert!(in_folder("comics/old", &open(&["comics"])));
    assert!(in_folder("comics", &open(&["comics"])));
    assert!(in_folder("", &open(&[])));
    assert!(!in_folder("", &open(&["comics"])));
    assert!(!in_folder("comic", &open(&["comics"])));
    assert!(!in_folder("comics", &open(&["comics", "old"])));
}

/// Esc during a drag ends it: let go over a folder afterwards, nothing is dropped.
#[gpui::test]
fn esc_cancels_a_drag(cx: &mut gpui::TestAppContext) {
    use gpui::{Context, Window, div, prelude::*};
    struct Host(gpui::Entity<super::Pane>);
    impl gpui::Render for Host {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .size_full()
                .capture_key_down(|e, window, cx| {
                    super::cancel_drag(e, window, cx);
                })
                .child(self.0.clone())
        }
    }
    let dir = std::env::temp_dir().join(format!("ferry-drag-esc-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("Aa/Bb")).unwrap();
    let top = ferry_core::platform::app_path(&dir);
    cx.update(|cx| {
        cx.set_global(crate::theme::Theme::new(
            gpui::WindowAppearance::Light,
            Default::default(),
        ));
        cx.set_global(crate::settings::Prefs::default());
    });
    let (host, cx) = cx.add_window_view(|_, cx| {
        let pane = cx.new(|cx| {
            let mut p = super::Pane::new(Default::default(), format!("{top}/Aa/Bb"), cx);
            p.view = super::View::List;
            p.preview_on = false;
            p
        });
        Host(pane)
    });
    let pane = host.read_with(cx, |h, _| h.0.clone());
    cx.executor().allow_parking();
    let got = std::rc::Rc::new(std::cell::Cell::new(false));
    let seen = got.clone();
    let _sub = cx.update(|_, cx| {
        cx.subscribe(&pane, move |_, ev: &super::PaneEvent, _| {
            if matches!(ev, super::PaneEvent::Drop { .. }) {
                seen.set(true);
            }
        })
    });
    let draw = |cx: &mut gpui::VisualTestContext| {
        cx.simulate_resize(gpui::size(gpui::px(2400.), gpui::px(600.)));
        for _ in 0..4 {
            cx.run_until_parked();
            cx.update(|window, cx| {
                window.refresh();
                window.draw(cx).clear(cx)
            });
        }
    };
    draw(cx);
    let name = dir.file_name().unwrap().to_string_lossy().to_string();
    let to: &'static str = Box::leak(format!("crumb-{name}").into_boxed_str());
    let from = cx.debug_bounds("crumb-Bb").unwrap().center();
    let into = cx.debug_bounds(to).unwrap().center();
    cx.simulate_mouse_down(from, gpui::MouseButton::Left, gpui::Modifiers::none());
    cx.simulate_mouse_move(
        from + gpui::point(gpui::px(-30.), gpui::px(0.)),
        Some(gpui::MouseButton::Left),
        gpui::Modifiers::none(),
    );
    draw(cx);
    assert!(cx.update(|_, cx| cx.has_active_drag()));
    // The pane has the keyboard, as it does once clicked.
    pane.update_in(cx, |p, window, cx| p.focus(window, cx));
    cx.simulate_keystrokes("escape");
    assert!(!cx.update(|_, cx| cx.has_active_drag()));
    cx.simulate_mouse_move(into, Some(gpui::MouseButton::Left), gpui::Modifiers::none());
    cx.simulate_mouse_up(into, gpui::MouseButton::Left, gpui::Modifiers::none());
    draw(cx);
    assert!(!got.get(), "nothing dropped");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Shift-click selects every item from the one clicked before to the one clicked.
#[gpui::test]
fn shift_click_selects_everything_between(cx: &mut gpui::TestAppContext) {
    shift_click_in(super::View::List, cx);
}

/// The same in the column view's column of the folder shown.
#[gpui::test]
fn shift_click_selects_everything_between_in_columns(cx: &mut gpui::TestAppContext) {
    shift_click_in(super::View::Columns, cx);
}

fn shift_click_in(view: super::View, cx: &mut gpui::TestAppContext) {
    let dir = std::env::temp_dir().join(format!("ferry-shift-{view:?}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    for c in ["a", "b", "c", "d", "e", "f"] {
        std::fs::write(dir.join(format!("{c}.txt")), c).unwrap();
    }
    let top = ferry_core::platform::app_path(&dir);
    cx.update(|cx| {
        cx.set_global(crate::theme::Theme::new(
            gpui::WindowAppearance::Light,
            Default::default(),
        ));
        cx.set_global(crate::settings::Prefs::default());
    });
    let (pane, cx) = cx.add_window_view(|_, cx| {
        let mut p = super::Pane::new(Default::default(), top.clone(), cx);
        p.view = view;
        p.preview_on = false;
        p
    });
    cx.executor().allow_parking();
    let draw = |cx: &mut gpui::VisualTestContext| {
        cx.simulate_resize(gpui::size(gpui::px(1200.), gpui::px(700.)));
        for _ in 0..4 {
            cx.run_until_parked();
            cx.update(|window, cx| {
                window.refresh();
                window.draw(cx).clear(cx)
            });
        }
    };
    draw(cx);
    let row = |cx: &mut gpui::VisualTestContext, i: usize| {
        let id: &'static str = Box::leak(format!("row-{i}").into_boxed_str());
        cx.debug_bounds(id).unwrap().center()
    };
    let picked = |cx: &mut gpui::VisualTestContext| {
        pane.read_with(cx, |p, _| p.selected.iter().copied().collect::<Vec<_>>())
    };
    let at = row(cx, 1);
    cx.simulate_click(at, gpui::Modifiers::none());
    draw(cx);
    assert_eq!(picked(cx), [1]);
    let at = row(cx, 4);
    cx.simulate_click(at, gpui::Modifiers::shift());
    draw(cx);
    assert_eq!(picked(cx), [1, 2, 3, 4]);
    // Again from the same start, the other way.
    let at = row(cx, 0);
    cx.simulate_click(at, gpui::Modifiers::shift());
    draw(cx);
    assert_eq!(picked(cx), [0, 1]);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A shift-click in the column left of the one shown goes to that folder, picking every item
/// from the folder on the way (marked there) to the one clicked.
#[gpui::test]
fn shift_click_in_a_left_column_picks_from_the_folder_on_the_way(cx: &mut gpui::TestAppContext) {
    let dir = std::env::temp_dir().join(format!("ferry-shift-col-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    for c in ["a", "b", "c", "d", "e"] {
        std::fs::create_dir_all(dir.join(c)).unwrap();
    }
    let top = ferry_core::platform::app_path(&dir);
    cx.update(|cx| {
        cx.set_global(crate::theme::Theme::new(
            gpui::WindowAppearance::Light,
            Default::default(),
        ));
        cx.set_global(crate::settings::Prefs::default());
    });
    let (pane, cx) = cx.add_window_view(|_, cx| {
        let mut p = super::Pane::new(Default::default(), format!("{top}/b"), cx);
        p.view = super::View::Columns;
        p.preview_on = false;
        p
    });
    cx.executor().allow_parking();
    let draw = |cx: &mut gpui::VisualTestContext| {
        cx.simulate_resize(gpui::size(gpui::px(1600.), gpui::px(700.)));
        for _ in 0..4 {
            cx.run_until_parked();
            cx.update(|window, cx| {
                window.refresh();
                window.draw(cx).clear(cx)
            });
        }
    };
    // Listed again as columns: the folders on the way are read for the view.
    pane.update(cx, |p, cx| p.load(cx));
    draw(cx);
    let c = pane.read_with(cx, |p, _| p.columns.len()) - 1;
    let id: &'static str = Box::leak(format!("col-{c}-d").into_boxed_str());
    let at = cx
        .debug_bounds(id)
        .expect("d in the column left of b's")
        .center();
    cx.simulate_click(at, gpui::Modifiers::shift());
    draw(cx);
    pane.read_with(cx, |p, _| {
        assert_eq!(p.path, top);
        let names: Vec<&str> = p
            .selected
            .iter()
            .map(|&i| p.entries[i].name.as_str())
            .collect();
        assert_eq!(names, ["b", "c", "d"]);
        // The next shift-click selects from b, and the arrows go on from d.
        assert_eq!(p.anchor.map(|i| p.entries[i].name.as_str()), Some("b"));
        assert_eq!(p.cursor.map(|i| p.entries[i].name.as_str()), Some("d"));
    });
    let _ = std::fs::remove_dir_all(&dir);
}

/// A pane listing a scratch folder: the folder "a" with x.txt and y.txt in it, and the files
/// b.txt to g.txt. The folder goes when the `Scratch` does.
struct Scratch(std::path::PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn picking<'a>(
    name: &str,
    cx: &'a mut gpui::TestAppContext,
) -> (
    Scratch,
    gpui::Entity<super::Pane>,
    &'a mut gpui::VisualTestContext,
) {
    let dir = std::env::temp_dir().join(format!("ferry-pick-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("a")).unwrap();
    for f in ["a/x", "a/y", "b", "c", "d", "e", "f", "g"] {
        std::fs::write(dir.join(format!("{f}.txt")), f).unwrap();
    }
    let top = ferry_core::platform::app_path(&dir);
    cx.update(|cx| {
        cx.set_global(crate::theme::Theme::new(
            gpui::WindowAppearance::Light,
            Default::default(),
        ));
        cx.set_global(crate::settings::Prefs::default());
    });
    let (pane, cx) = cx.add_window_view(|_, cx| {
        let mut p = super::Pane::new(Default::default(), top, cx);
        p.view = super::View::List;
        p.preview_on = false;
        p
    });
    cx.executor().allow_parking();
    cx.run_until_parked();
    pane.read_with(cx, |p, _| assert_eq!(p.entries.len(), 7));
    (Scratch(dir), pane, cx)
}

/// A click on row `i`, the `count`th in a row, with the keys `m` held.
fn click(
    pane: &gpui::Entity<super::Pane>,
    i: usize,
    count: usize,
    m: gpui::Modifiers,
    cx: &mut gpui::VisualTestContext,
) {
    let ev = gpui::ClickEvent::Mouse(gpui::MouseClickEvent {
        down: gpui::MouseDownEvent {
            modifiers: m,
            click_count: count,
            ..Default::default()
        },
        up: gpui::MouseUpEvent {
            modifiers: m,
            click_count: count,
            ..Default::default()
        },
    });
    pane.update(cx, |p, cx| p.click_row(i, &ev, cx));
}

fn picked_rows(pane: &gpui::Entity<super::Pane>, cx: &mut gpui::VisualTestContext) -> Vec<usize> {
    pane.read_with(cx, |p, _| p.selected.iter().copied().collect())
}

/// Shift with the arrows and shift-click share the start of the range, which grows and shrinks.
#[gpui::test]
fn a_range_keeps_its_start(cx: &mut gpui::TestAppContext) {
    use super::{ExtendNext, ExtendPrev};
    let none = gpui::Modifiers::none();
    let shift = gpui::Modifiers::shift();
    let (_dir, pane, cx) = picking("start", cx);
    let down = |cx: &mut gpui::VisualTestContext| {
        pane.update_in(cx, |p, w, cx| p.extend_next(&ExtendNext, w, cx))
    };
    let up = |cx: &mut gpui::VisualTestContext| {
        pane.update_in(cx, |p, w, cx| p.extend_prev(&ExtendPrev, w, cx))
    };
    click(&pane, 2, 1, none, cx);
    down(cx);
    down(cx);
    assert_eq!(picked_rows(&pane, cx), [2, 3, 4]);
    up(cx);
    assert_eq!(picked_rows(&pane, cx), [2, 3], "it shrinks");
    up(cx);
    up(cx);
    assert_eq!(picked_rows(&pane, cx), [1, 2], "past the start");
    // A shift-click after the arrows is from the first row still, and the arrows go on from it.
    click(&pane, 5, 1, shift, cx);
    assert_eq!(picked_rows(&pane, cx), [2, 3, 4, 5]);
    down(cx);
    assert_eq!(picked_rows(&pane, cx), [2, 3, 4, 5, 6]);
    // Everything picked: shift with an arrow keeps it, less the last going back.
    pane.update_in(cx, |p, w, cx| p.select_all(&super::SelectAll, w, cx));
    down(cx);
    assert_eq!(picked_rows(&pane, cx).len(), 7);
    up(cx);
    assert_eq!(picked_rows(&pane, cx), [0, 1, 2, 3, 4, 5]);
    // Nothing picked: a shift-click has nowhere to start from.
    pane.update_in(cx, |p, w, cx| {
        p.clear_selection(&super::ClearSelection, w, cx)
    });
    click(&pane, 3, 1, shift, cx);
    assert_eq!(picked_rows(&pane, cx), [3]);
}

/// Listed again, with a file more above it, the range goes on from where it began.
#[gpui::test]
fn a_range_keeps_its_start_when_listed_again(cx: &mut gpui::TestAppContext) {
    let (dir, pane, cx) = picking("again", cx);
    click(&pane, 4, 1, gpui::Modifiers::none(), cx);
    click(&pane, 2, 1, gpui::Modifiers::shift(), cx);
    std::fs::write(dir.0.join("aa.txt"), "new").unwrap();
    pane.update(cx, |p, cx| p.load(cx));
    cx.run_until_parked();
    assert_eq!(picked_rows(&pane, cx), [3, 4, 5]);
    click(&pane, 7, 1, gpui::Modifiers::shift(), cx);
    assert_eq!(picked_rows(&pane, cx), [5, 6, 7]);
}

/// With ⌘ (Ctrl) a shift-click adds its range, and with either key two quick clicks aren't a
/// double click.
#[gpui::test]
fn keys_held_with_a_click(cx: &mut gpui::TestAppContext) {
    let none = gpui::Modifiers::none();
    let add = cx.update(|cx| gpui::Modifiers::secondary_key(cx));
    let shift = gpui::Modifiers::shift();
    let (_dir, pane, cx) = picking("keys", cx);
    let top = pane.read_with(cx, |p, _| p.path.clone());
    click(&pane, 1, 1, none, cx);
    click(&pane, 4, 1, add, cx);
    click(&pane, 6, 1, add | shift, cx);
    assert_eq!(picked_rows(&pane, cx), [1, 4, 5, 6]);
    // Row 0 is a folder: opened, the pane would go there.
    click(&pane, 0, 1, add, cx);
    click(&pane, 0, 2, add, cx);
    assert_eq!(picked_rows(&pane, cx), [1, 4, 5, 6], "on, then off");
    click(&pane, 0, 2, shift, cx);
    cx.run_until_parked();
    pane.read_with(cx, |p, _| assert_eq!(p.path, top));
    click(&pane, 0, 2, none, cx);
    cx.run_until_parked();
    pane.read_with(cx, |p, _| assert_eq!(p.path, format!("{top}/a")));
}

/// More results, or another order, move the rows of a Search tab: the same files stay picked.
#[gpui::test]
fn found_files_stay_picked_as_rows_move(cx: &mut gpui::TestAppContext) {
    let (_dir, pane, cx) = picking("found", cx);
    let entry = |name: &str| ferry_core::device::Entry {
        name: name.into(),
        path: format!("/found/{name}"),
        ..Default::default()
    };
    pane.update(cx, |p, _| {
        let found = ["m.txt", "n.txt", "o.txt"].map(entry).to_vec();
        p.put_found("txt".into(), found, Some(3), None);
    });
    click(&pane, 0, 1, gpui::Modifiers::none(), cx);
    click(&pane, 1, 1, gpui::Modifiers::shift(), cx);
    let paths = ["/found/m.txt", "/found/n.txt"];
    pane.update(cx, |p, cx| {
        assert_eq!(p.chosen_paths(), paths);
        p.put_more_found("txt".into(), ["a.txt", "b.txt"].map(entry).to_vec(), None);
        assert_eq!(p.entries[0].name, "a.txt", "sorted in above");
        assert_eq!(p.chosen_paths(), paths);
        p.sort_by(super::SortKey::Name, false, cx);
        assert_eq!(p.entries[0].name, "o.txt", "the other way round");
        let mut now = p.chosen_paths();
        now.sort();
        assert_eq!(now, paths);
    });
}

/// A change in a folder open in the tree, such as a rename taken back, is one to list again for.
#[gpui::test]
fn a_change_in_an_open_folder_of_the_tree_shows(cx: &mut gpui::TestAppContext) {
    let (dir, pane, cx) = picking("tree-change", cx);
    let top = pane.read_with(cx, |p, _| p.path.clone());
    let a = format!("{top}/a");
    pane.update(cx, |p, cx| {
        p.set_tree(true, cx);
        assert!(p.lists("pc", &top) && !p.lists("pc", &a), "closed");
        p.toggle_kids(a.clone(), cx);
    });
    cx.run_until_parked();
    std::fs::write(dir.0.join("a/new.txt"), "").unwrap();
    let new = format!("{a}/new.txt");
    pane.update(cx, |p, cx| {
        assert!(p.lists("pc", &a) && !p.lists("adb:1", &a));
        assert!(p.entries.iter().all(|e| e.path != new));
        p.load(cx);
    });
    cx.run_until_parked();
    pane.update(cx, |p, cx| {
        assert!(p.entries.iter().any(|e| e.path == new));
        p.toggle_kids(a.clone(), cx);
        assert!(!p.lists("pc", &a), "closed again");
    });
}

/// A folder with only a folder in it is on one row with it, in the list's tree and the Editor's,
/// opened and closed as one; a file alone in its folder has its own row.
#[gpui::test]
fn a_folder_with_only_a_folder_is_on_its_row(cx: &mut gpui::TestAppContext) {
    let (dir, pane, cx) = picking("tree-joined", cx);
    std::fs::create_dir_all(dir.0.join("j/k/l")).unwrap();
    std::fs::write(dir.0.join("j/k/l/m"), "").unwrap();
    std::fs::write(dir.0.join("j/k/l/n"), "").unwrap();
    std::fs::create_dir(dir.0.join("one")).unwrap();
    std::fs::write(dir.0.join("one/f.txt"), "").unwrap();
    let top = pane.read_with(cx, |p, _| p.path.clone());
    pane.update(cx, |p, cx| {
        p.set_tree(true, cx);
        p.load(cx);
    });
    cx.run_until_parked();
    let row = |name: &str, depth| (name.to_string(), depth);
    let say = |(e, at): (&super::Entry, &crate::folder::Place)| {
        let name = crate::folder::over_names(&at.over) + &e.name;
        (name.replace(crate::folder::BETWEEN, "/"), at.depth)
    };
    let rows = |cx: &mut gpui::VisualTestContext| {
        pane.read_with(cx, |p, _| {
            p.entries.iter().zip(&p.places).map(say).collect::<Vec<_>>()
        })
    };
    let shut = ["a", "j", "one", "b.txt", "c.txt", "d.txt"].map(|n| row(n, 0));
    assert_eq!(rows(cx)[..3], shut[..3]);

    // → on "j" opens it down to "l", which has two items; that row is the one picked.
    click(&pane, 1, 1, gpui::Modifiers::none(), cx);
    pane.update(cx, |p, cx| p.tree_key(true, cx));
    cx.run_until_parked();
    assert_eq!(rows(cx)[1..4], [row("j/k/l", 0), row("m", 1), row("n", 1)]);
    let picked = |cx: &mut gpui::VisualTestContext| pane.read_with(cx, |p, _| p.chosen_paths());
    assert_eq!(picked(cx), [format!("{top}/j/k/l")]);
    // → goes to its first item, ← back to it, and ← again closes all three.
    pane.update(cx, |p, cx| p.tree_key(true, cx));
    assert_eq!(picked(cx), [format!("{top}/j/k/l/m")]);
    pane.update(cx, |p, cx| p.tree_key(false, cx));
    assert_eq!(picked(cx), [format!("{top}/j/k/l")]);
    pane.update(cx, |p, cx| p.tree_key(false, cx));
    assert_eq!(rows(cx)[..3], shut[..3]);
    assert_eq!(picked(cx), [format!("{top}/j")]);

    // A folder of one file keeps its row, with the file under it.
    pane.update(cx, |p, cx| p.toggle_kids(format!("{top}/one"), cx));
    cx.run_until_parked();
    assert_eq!(rows(cx)[2..4], [row("one", 0), row("f.txt", 1)]);
    pane.read_with(cx, |p, _| {
        assert_eq!(p.turns(2), Some((format!("{top}/one"), true)));
        assert_eq!(p.turns(3), None);
    });
    // The folder asked for by name (the sidebar's Delete) is picked itself, not the file.
    pane.update(cx, |p, cx| {
        p.pending_select = Some(format!("{top}/one"));
        p.load(cx);
    });
    cx.run_until_parked();
    assert_eq!(picked(cx), [format!("{top}/one")]);

    // The Editor's tree.
    let code = |cx: &mut gpui::VisualTestContext| {
        pane.update(cx, |p, _| {
            let rows = p.code_rows();
            rows.iter().map(|(e, at)| say((e, at))).collect::<Vec<_>>()
        })
    };
    pane.update(cx, |p, cx| p.toggle_code_dir(format!("{top}/j"), cx));
    cx.run_until_parked();
    assert_eq!(code(cx)[1..4], [row("j/k/l", 0), row("m", 1), row("n", 1)]);
    pane.update(cx, |p, cx| {
        let (e, at) = p.code_rows()[1].clone();
        let (turns, open) = p.code_turns(&e, &at).unwrap();
        assert!(open && turns == format!("{top}/j"));
        p.toggle_code_dir(turns, cx);
    });
    assert_eq!(code(cx)[..3], shut[..3]);
}

/// Right-clicked, a folder joined on another's row is what's picked, and its menu opens, in the
/// list's tree and the Editor's; the rest of the row is the item's own.
#[gpui::test]
fn a_joined_folder_has_its_own_menu(cx: &mut gpui::TestAppContext) {
    let (dir, pane, cx) = picking("joined-menu", cx);
    std::fs::create_dir_all(dir.0.join("jam/kit/lot")).unwrap();
    std::fs::write(dir.0.join("jam/kit/lot/m"), "").unwrap();
    let top = pane.read_with(cx, |p, _| p.path.clone());
    let draw = |cx: &mut gpui::VisualTestContext| {
        for _ in 0..4 {
            cx.run_until_parked();
            cx.update(|window, cx| {
                window.refresh();
                window.draw(cx).clear(cx)
            });
        }
    };
    cx.simulate_resize(gpui::size(gpui::px(900.), gpui::px(500.)));
    pane.update(cx, |p, cx| {
        p.set_tree(true, cx);
        p.load(cx);
    });
    cx.run_until_parked();
    pane.update(cx, |p, cx| p.toggle_kids(format!("{top}/jam"), cx));
    draw(cx);
    let press = |at, cx: &mut gpui::VisualTestContext| {
        cx.simulate_mouse_down(at, gpui::MouseButton::Right, gpui::Modifiers::none());
        cx.simulate_mouse_up(at, gpui::MouseButton::Right, gpui::Modifiers::none());
    };
    let (jam, kit) = (format!("{top}/jam"), format!("{top}/jam/kit"));
    let lot = format!("{top}/jam/kit/lot");
    let picked = |cx: &mut gpui::VisualTestContext| pane.read_with(cx, |p, _| p.paths());
    for (id, path) in [("joined-jam", &jam), ("joined-kit", &kit)] {
        let at = cx.debug_bounds(id).unwrap().center();
        press(at, cx);
        assert_eq!(
            pane.update(cx, |p, _| p.menu.take().map(|m| m.1)),
            Some(true)
        );
        assert_eq!(picked(cx), std::slice::from_ref(path));
        draw(cx);
    }
    // Listed again it's still picked; dragging the row still takes the row's item.
    pane.update(cx, |p, cx| p.load(cx));
    draw(cx);
    assert_eq!(picked(cx), std::slice::from_ref(&kit));
    pane.read_with(cx, |p, _| {
        assert_eq!(p.dragged(1).paths, std::slice::from_ref(&lot))
    });
    // Past the joined names it's the row's item, as it is for a click or an arrow key after.
    let b = cx.debug_bounds("joined-kit").unwrap();
    let own = gpui::point(b.right() + gpui::px(5.), b.center().y);
    press(own, cx);
    pane.update(cx, |p, _| p.menu = None);
    assert_eq!(picked(cx), std::slice::from_ref(&lot));
    draw(cx);
    press(cx.debug_bounds("joined-jam").unwrap().center(), cx);
    assert_eq!(picked(cx), std::slice::from_ref(&jam));
    pane.update(cx, |p, _| p.menu = None);
    click(&pane, 1, 1, gpui::Modifiers::none(), cx);
    assert_eq!(picked(cx), std::slice::from_ref(&lot));
    // Renamed there, the names around it stay.
    pane.read_with(cx, |p, _| {
        let around = crate::folder::around(&p.places[1].over, &p.entries[1], &kit);
        let between = crate::folder::BETWEEN;
        let names = (format!("jam{between}"), format!("{between}lot"));
        assert_eq!(around, Some(names));
    });
    // Closed with "jam" picked on its row, it has its own row and is still the one picked.
    draw(cx);
    press(cx.debug_bounds("joined-jam").unwrap().center(), cx);
    pane.update(cx, |p, cx| {
        p.menu = None;
        p.toggle_kids(jam.clone(), cx);
        assert!(p.joined.is_none());
    });
    assert_eq!(picked(cx), std::slice::from_ref(&jam));

    pane.update(cx, |p, cx| {
        p.set_view(super::View::Code, cx);
        p.toggle_code_dir(jam.clone(), cx);
    });
    draw(cx);
    press(cx.debug_bounds("joined-kit").unwrap().center(), cx);
    pane.read_with(cx, |p, _| {
        let on = p.tree_menu.as_ref().and_then(|m| m.1.as_ref());
        assert_eq!(on.map(|e| e.path.clone()), Some(kit.clone()));
    });
}

/// A range over an open folder of the tree takes the folder whole, so deleting it doesn't stop
/// at the files that went with it, and a copy has them once.
#[gpui::test]
fn a_range_in_the_tree_takes_an_open_folder_whole(cx: &mut gpui::TestAppContext) {
    let (dir, pane, cx) = picking("tree", cx);
    let top = pane.read_with(cx, |p, _| p.path.clone());
    pane.update(cx, |p, cx| {
        p.set_tree(true, cx);
        p.toggle_kids(format!("{top}/a"), cx);
    });
    cx.run_until_parked();
    click(&pane, 0, 1, gpui::Modifiers::none(), cx);
    click(&pane, 3, 1, gpui::Modifiers::shift(), cx);
    let whole = [format!("{top}/a"), format!("{top}/b.txt")];
    pane.update(cx, |p, cx| {
        assert_eq!(p.chosen().len(), 4, "a, x, y and b are marked");
        assert_eq!(p.paths(), whole);
        assert_eq!(p.dragged(1).paths, whole);
        let items = p.chosen_whole();
        p.delete_forever_now(items, cx);
    });
    cx.run_until_parked();
    assert!(!dir.0.join("a").exists() && !dir.0.join("b.txt").exists());
    assert!(dir.0.join("c.txt").exists());
}

/// A pane in columns starting at a scratch folder, which has a/b/c, a/b/x.txt, a/none (empty),
/// a/y.txt and d; `top/a/b` shown.
fn in_columns<'a>(
    name: &str,
    cx: &'a mut gpui::TestAppContext,
) -> (
    Scratch,
    String,
    gpui::Entity<super::Pane>,
    &'a mut gpui::VisualTestContext,
) {
    let dir = std::env::temp_dir().join(format!("ferry-cols-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    for d in ["a/b/c", "a/none", "d"] {
        std::fs::create_dir_all(dir.join(d)).unwrap();
    }
    for f in ["a/b/x.txt", "a/y.txt"] {
        std::fs::write(dir.join(f), f).unwrap();
    }
    let top = ferry_core::platform::app_path(&dir);
    cx.update(|cx| {
        cx.set_global(crate::theme::Theme::new(
            gpui::WindowAppearance::Light,
            Default::default(),
        ));
        cx.set_global(crate::settings::Prefs::default());
    });
    let (pane, cx) = cx.add_window_view(|_, cx| {
        let mut p = super::Pane::new(Default::default(), format!("{top}/a/b"), cx);
        p.view = super::View::Columns;
        p.preview_on = false;
        p.restore_columns(Some(top.clone()), cx);
        p
    });
    cx.executor().allow_parking();
    settle(cx);
    (Scratch(dir), top, pane, cx)
}

fn settle(cx: &mut gpui::VisualTestContext) {
    cx.simulate_resize(gpui::size(gpui::px(1600.), gpui::px(700.)));
    for _ in 0..4 {
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.refresh();
            window.draw(cx).clear(cx)
        });
    }
}

fn bounds_of(id: String, cx: &mut gpui::VisualTestContext) -> gpui::Bounds<gpui::Pixels> {
    let id: &'static str = Box::leak(id.into_boxed_str());
    cx.debug_bounds(id)
        .unwrap_or_else(|| panic!("{id} is drawn"))
}

/// The folder shown, the names picked in it, and the folder listed in the column after it, all
/// below `top`.
fn column_state(
    pane: &gpui::Entity<super::Pane>,
    top: &str,
    cx: &mut gpui::VisualTestContext,
) -> (String, Vec<String>, Option<String>) {
    let below = |p: &str| p.strip_prefix(top).unwrap().to_string();
    pane.read_with(cx, |p, _| {
        (
            below(&p.path),
            p.chosen().into_iter().map(|e| e.name).collect(),
            p.next_col.as_ref().map(|n| below(&n.0)),
        )
    })
}

fn state(path: &str, picked: &[&str], next: Option<&str>) -> (String, Vec<String>, Option<String>) {
    (
        path.into(),
        picked.iter().map(|s| s.to_string()).collect(),
        next.map(Into::into),
    )
}

/// A click on a folder in a column to the left picks it there, closing the columns after its
/// own; the folder on the way to the one shown too. A double click goes into it.
#[gpui::test]
fn a_click_in_a_left_column_picks_there(cx: &mut gpui::TestAppContext) {
    let (_dir, top, pane, cx) = in_columns("click", cx);
    let none = gpui::Modifiers::none();
    // The folder shown is b, marked in its column.
    let at = bounds_of("col-1-b".into(), cx).center();
    cx.simulate_click(at, none);
    settle(cx);
    assert_eq!(
        column_state(&pane, &top, cx),
        state("/a", &["b"], Some("/a/b"))
    );
    let at = bounds_of("col-0-d".into(), cx).center();
    cx.simulate_click(at, none);
    settle(cx);
    assert_eq!(column_state(&pane, &top, cx), state("", &["d"], Some("/d")));
    pane.read_with(cx, |p, _| assert!(p.columns.is_empty()));

    // Both clicks before the first one's folder is listed.
    pane.update(cx, |p, cx| p.go("pc", format!("{top}/a/b"), cx));
    settle(cx);
    let position = bounds_of("col-0-a".into(), cx).center();
    for click_count in [1, 2] {
        cx.update(|window, cx| {
            let down = gpui::MouseDownEvent {
                button: gpui::MouseButton::Left,
                position,
                click_count,
                ..Default::default()
            };
            let up = gpui::MouseUpEvent {
                button: gpui::MouseButton::Left,
                position,
                click_count,
                ..Default::default()
            };
            window.dispatch_event(gpui::PlatformInput::MouseDown(down), cx);
            window.dispatch_event(gpui::PlatformInput::MouseUp(up), cx);
        });
    }
    settle(cx);
    assert_eq!(column_state(&pane, &top, cx).0, "/a");
}

/// A click on a column's empty space shows its folder with nothing picked and no column after
/// it; the arrows go on from the folder come from.
#[gpui::test]
fn a_click_on_a_columns_space_shows_its_folder(cx: &mut gpui::TestAppContext) {
    let (_dir, top, pane, cx) = in_columns("space", cx);
    let none = gpui::Modifiers::none();
    let low = |b: gpui::Bounds<gpui::Pixels>| gpui::point(b.center().x, b.bottom() - gpui::px(20.));
    let at = low(bounds_of(format!("col-body-{top}/a"), cx));
    cx.simulate_click(at, none);
    settle(cx);
    assert_eq!(column_state(&pane, &top, cx), state("/a", &[], None));
    pane.update_in(cx, |p, w, cx| p.select_next(&super::SelectNext, w, cx));
    settle(cx);
    assert_eq!(
        column_state(&pane, &top, cx),
        state("/a", &["none"], Some("/a/none"))
    );
    // The column after the folder shown.
    let at = low(bounds_of(format!("col-body-{top}/a/none"), cx));
    cx.simulate_click(at, none);
    settle(cx);
    assert_eq!(column_state(&pane, &top, cx), state("/a/none", &[], None));
}

/// A folder opened with → or Enter has its first item picked, an empty one nothing; ← picks the
/// folder left, and a double click picks nothing.
#[gpui::test]
fn a_folder_opened_with_the_keys_has_its_first_item_picked(cx: &mut gpui::TestAppContext) {
    let (_dir, top, pane, cx) = in_columns("keys", cx);
    pane.update(cx, |p, cx| p.go("pc", top.clone(), cx));
    settle(cx);
    assert_eq!(column_state(&pane, &top, cx), state("", &["a"], Some("/a")));
    pane.update(cx, |p, cx| p.arrow(1, cx));
    settle(cx);
    assert_eq!(
        column_state(&pane, &top, cx),
        state("/a", &["b"], Some("/a/b"))
    );
    pane.update_in(cx, |p, w, cx| p.open(&super::Open, w, cx));
    settle(cx);
    assert_eq!(
        column_state(&pane, &top, cx),
        state("/a/b", &["c"], Some("/a/b/c"))
    );
    pane.update(cx, |p, cx| p.arrow(-1, cx));
    settle(cx);
    assert_eq!(
        column_state(&pane, &top, cx),
        state("/a", &["b"], Some("/a/b"))
    );
    click(&pane, 0, 2, gpui::Modifiers::none(), cx);
    settle(cx);
    assert_eq!(column_state(&pane, &top, cx), state("/a/b", &[], None));

    pane.update(cx, |p, cx| p.go("pc", format!("{top}/a"), cx));
    settle(cx);
    pane.update(cx, |p, cx| p.select_only(1, cx));
    pane.update(cx, |p, cx| p.arrow(1, cx));
    settle(cx);
    assert_eq!(column_state(&pane, &top, cx), state("/a/none", &[], None));
    // Listed again with something in it now, nothing is picked for the user.
    std::fs::write(_dir.0.join("a/none/new.txt"), "x").unwrap();
    pane.update(cx, |p, cx| p.load(cx));
    settle(cx);
    assert_eq!(column_state(&pane, &top, cx), state("/a/none", &[], None));
}

/// Grouped, the first item is the first under the headings as shown.
#[gpui::test]
fn the_first_item_picked_is_the_first_shown(cx: &mut gpui::TestAppContext) {
    let (_dir, top, pane, cx) = in_columns("grouped", cx);
    pane.update(cx, |p, cx| {
        p.group = crate::folder::Group::Kind;
        p.go("pc", format!("{top}/a"), cx)
    });
    settle(cx);
    pane.update(cx, |p, cx| p.arrow(1, cx));
    settle(cx);
    pane.read_with(cx, |p, _| {
        let first = p.rows.iter().find_map(|r| match r {
            super::Row::Item(i) => Some(*i),
            super::Row::Head(..) => None,
        });
        assert_eq!(p.path, format!("{top}/a/b"));
        assert!(matches!(p.rows[0], super::Row::Head(..)));
        assert_eq!(
            p.selected.iter().copied().collect::<Vec<_>>(),
            [first.unwrap()]
        );
    });
}

/// An item clicked far down a column to the left stays where it was on the screen.
#[gpui::test]
fn a_left_columns_scroll_is_kept(cx: &mut gpui::TestAppContext) {
    let (dir, top, pane, cx) = in_columns("scroll", cx);
    for i in 0..100 {
        std::fs::create_dir(dir.0.join(format!("a/m{i:03}"))).unwrap();
    }
    pane.update_in(cx, |p, w, cx| p.refresh(&super::Refresh, w, cx));
    settle(cx);
    pane.update(cx, |p, _| {
        p.col_scrolls[1].scroll_to_item(60, gpui::ScrollStrategy::Top)
    });
    settle(cx);
    let was = bounds_of("col-1-m062".into(), cx);
    cx.simulate_click(was.center(), gpui::Modifiers::none());
    settle(cx);
    assert_eq!(
        column_state(&pane, &top, cx),
        state("/a", &["m062"], Some("/a/m062"))
    );
    let i = pane.read_with(cx, |p, _| p.cursor.unwrap());
    let now = bounds_of(format!("row-{i}"), cx);
    assert!((now.center().y - was.center().y).abs() < gpui::px(2.));
}

#[gpui::test]
fn pdfs_are_made_smaller_and_merged(cx: &mut gpui::TestAppContext) {
    let dir = std::env::temp_dir().join(format!("ferry-pdf-menu-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let pdf = crate::pdf::link_tests::linked_pdf(40, 15);
    std::fs::write(dir.join("a.pdf"), &pdf).unwrap();
    std::fs::write(dir.join("b.pdf"), &pdf).unwrap();
    let path = ferry_core::platform::app_path(&dir);
    cx.update(|cx| {
        cx.set_global(crate::theme::Theme::new(
            gpui::WindowAppearance::Light,
            Default::default(),
        ));
        cx.set_global(crate::settings::Prefs::default());
    });
    let (host, cx) = cx.add_window_view(|_, cx| {
        Asked(cx.new(|cx| {
            let mut p = super::Pane::new(Default::default(), path.clone(), cx);
            p.view = super::View::List;
            p.preview_on = false;
            p
        }))
    });
    let pane = host.read_with(cx, |h, _| h.0.clone());
    cx.executor().allow_parking();
    pane.update(cx, |p, cx| p.load(cx));
    let draw = |cx: &mut gpui::VisualTestContext| {
        for _ in 0..3 {
            cx.run_until_parked();
            cx.update(|window, cx| {
                window.refresh();
                window.draw(cx).clear(cx)
            });
        }
    };
    draw(cx);
    let pick = |names: &[&str], cx: &mut gpui::VisualTestContext| {
        pane.update(cx, |p, _| {
            let at = p.entries.iter().enumerate();
            p.selected = at
                .filter(|(_, e)| names.contains(&&*e.name))
                .map(|(i, _)| i)
                .collect();
            assert_eq!(p.chosen().len(), names.len());
        })
    };
    let said = |cx: &mut gpui::VisualTestContext| {
        pane.read_with(cx, |p, _| match &p.notice {
            Some(super::Notice::Done(m)) | Some(super::Notice::Error(m)) => m.clone(),
            _ => String::new(),
        })
    };
    let reduce = |cx: &mut gpui::VisualTestContext| {
        pick(&["a.pdf"], cx);
        pane.update_in(cx, |p, window, cx| {
            p.reduce_pdf(&super::ReducePdf, window, cx)
        });
        draw(cx);
        let asked = cx.update(|_, cx| crate::ask::asked(cx));
        assert_eq!(asked.as_deref(), Some("Make a.pdf smaller?"));
    };
    let size = |n: &str| std::fs::metadata(dir.join(n)).unwrap().len();

    // Tab goes from Save a copy to Cancel, then to Replace it.
    reduce(cx);
    cx.simulate_keystrokes("tab enter");
    draw(cx);
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 2, "cancelled");
    reduce(cx);
    cx.simulate_keystrokes("enter");
    draw(cx);
    assert!(
        said(cx).starts_with("Made a (smaller).pdf: "),
        "{}",
        said(cx)
    );
    assert!(size("a (smaller).pdf") < pdf.len() as u64);
    assert_eq!(std::fs::read(dir.join("a.pdf")).unwrap(), pdf);

    pick(&["a.pdf", "b.pdf"], cx);
    pane.update_in(cx, |p, window, cx| {
        p.merge_pdfs(&super::MergePdfs, window, cx)
    });
    draw(cx);
    assert!(
        said(cx).ends_with("from 2 PDFs, in the order they're listed."),
        "{}",
        said(cx)
    );
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 4);

    reduce(cx);
    cx.simulate_keystrokes("shift-tab enter");
    draw(cx);
    assert!(said(cx).starts_with("a.pdf is "), "{}", said(cx));
    assert_eq!(size("a.pdf"), size("a (smaller).pdf"));
    // Nothing more to take out of it.
    pick(&["a.pdf"], cx);
    pane.update_in(cx, |p, window, cx| {
        p.reduce_pdf(&super::ReducePdf, window, cx)
    });
    draw(cx);
    assert!(said(cx).contains("can't be made smaller"), "{}", said(cx));
    let _ = std::fs::remove_dir_all(&dir);
}

#[gpui::test]
fn a_pdf_loses_its_password(cx: &mut gpui::TestAppContext) {
    if ferry_core::preview::pdf::pdfium::pdfium().is_none() {
        return;
    }
    let dir = std::env::temp_dir().join(format!("ferry-pdf-unlock-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let locked = crate::pdf::link_tests::LOCKED;
    std::fs::write(dir.join("a.pdf"), locked).unwrap();
    let path = ferry_core::platform::app_path(&dir);
    cx.update(|cx| {
        cx.set_global(crate::theme::Theme::new(
            gpui::WindowAppearance::Light,
            Default::default(),
        ));
        cx.set_global(crate::settings::Prefs::default());
        crate::text_field::bind_keys(cx);
    });
    let (host, cx) = cx.add_window_view(|_, cx| {
        Asked(cx.new(|cx| {
            let mut p = super::Pane::new(Default::default(), path.clone(), cx);
            p.view = super::View::List;
            p.preview_on = false;
            p
        }))
    });
    let pane = host.read_with(cx, |h, _| h.0.clone());
    cx.executor().allow_parking();
    pane.update(cx, |p, cx| p.load(cx));
    let draw = |cx: &mut gpui::VisualTestContext| {
        for _ in 0..3 {
            cx.run_until_parked();
            cx.update(|window, cx| {
                window.refresh();
                window.draw(cx).clear(cx)
            });
        }
    };
    draw(cx);
    let unlock = |cx: &mut gpui::VisualTestContext| {
        pane.update_in(cx, |p, window, cx| {
            let i = p.entries.iter().position(|e| e.name == "a.pdf").unwrap();
            p.selected = [i].into();
            p.unlock_pdf(&super::UnlockPdf, window, cx)
        });
        draw(cx);
    };
    let wanted = |cx: &mut gpui::VisualTestContext| {
        cx.update(|_, cx| crate::ask::password::asked(cx).map(|(_, wrong)| wrong))
    };
    let title = |cx: &mut gpui::VisualTestContext| cx.update(|_, cx| crate::ask::asked(cx));
    let said = |cx: &mut gpui::VisualTestContext| {
        pane.read_with(cx, |p, _| match &p.notice {
            Some(super::Notice::Done(m)) | Some(super::Notice::Error(m)) => m.clone(),
            _ => String::new(),
        })
    };

    let offered = |cx: &mut gpui::VisualTestContext| {
        pane.update(cx, |p, cx| {
            let i = p.entries.iter().position(|e| e.name == "a.pdf").unwrap();
            p.selected = [i].into();
            p.open_menu(gpui::point(gpui::px(20.), gpui::px(20.)), true, cx)
        });
        draw(cx);
        pane.update(cx, |p, _| {
            p.menu = None;
            p.pdf_is_locked()
        })
    };

    assert!(offered(cx));
    unlock(cx);
    assert_eq!(wanted(cx), Some(false), "{}", said(cx));
    cx.simulate_input("simsim");
    cx.simulate_keystrokes("enter");
    draw(cx);
    assert_eq!(wanted(cx), Some(true));
    cx.simulate_input("sesame");
    cx.simulate_keystrokes("enter");
    draw(cx);
    assert_eq!(wanted(cx), None);
    let asks = Some("Remove the password from a.pdf?");
    assert_eq!(title(cx).as_deref(), asks, "{}", said(cx));
    cx.simulate_keystrokes("enter");
    draw(cx);
    assert_eq!(said(cx), "Made a (unlocked).pdf: it has no password.");
    assert_eq!(std::fs::read(dir.join("a.pdf")).unwrap(), locked);
    let copy = std::fs::read(dir.join("a (unlocked).pdf")).unwrap();
    let input = ferry_core::preview::pdf::pdfium::Input::Bytes(copy.clone());
    assert!(ferry_core::preview::pdf::pdfium::open_input(input).is_ok());

    // The password is known now, and Replace it takes it off the file itself.
    unlock(cx);
    assert_eq!(title(cx).as_deref(), asks);
    cx.simulate_keystrokes("shift-tab enter");
    draw(cx);
    assert_eq!(said(cx), "a.pdf has no password now.");
    assert_eq!(std::fs::read(dir.join("a.pdf")).unwrap(), copy);
    assert!(!offered(cx));
    unlock(cx);
    assert!(said(cx).contains("has no password"), "{}", said(cx));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn request_files_open_in_the_editor() {
    for name in [
        "a.http", "A.REST", "a.bru", "a.curl", "a.har", "a.flow", "a.json",
    ] {
        assert_eq!(super::Pane::opens_as_text(name), Some(true), "{name}");
    }
    for name in ["a.png", "a.docx", "a.mp4", "a.zip", "a.epub", "a.db"] {
        assert_eq!(super::Pane::opens_as_text(name), Some(false), "{name}");
    }
    for name in ["http", "Dockerfile", ".gitignore", "a.proto"] {
        assert_eq!(super::Pane::opens_as_text(name), None, "{name}");
    }
}

/// A file whose name doesn't say what it is opens in the editor when it's text, and in the
/// Editor's preview when it isn't; a file picked after it takes its place.
#[gpui::test]
fn text_of_any_name_opens_in_the_editor(cx: &mut gpui::TestAppContext) {
    let dir = std::env::temp_dir().join(format!("ferry-any-text-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("Dockerfile"), "FROM rust\n").unwrap();
    std::fs::write(dir.join(".env"), "A=1\n").unwrap();
    std::fs::write(dir.join("blob"), b"\x01\0\xFF").unwrap();
    cx.executor().allow_parking();
    cx.update(|cx| {
        cx.set_global(crate::theme::Theme::new(
            gpui::WindowAppearance::Light,
            Default::default(),
        ));
        cx.set_global(crate::settings::Prefs::default());
    });
    let at = ferry_core::platform::app_path(&dir);
    let (pane, cx) = cx.add_window_view(|_, cx| super::Pane::new(Default::default(), at, cx));
    cx.run_until_parked();
    let entry = |name: &str| {
        let path = ferry_core::platform::app_path(&dir.join(name));
        ferry_core::device::Device::new(Box::new(ferry_core::local::Local))
            .stat(&path)
            .unwrap()
            .unwrap()
    };
    let open = |p: &mut super::Pane, name: &str, cx: &mut gpui::Context<super::Pane>| {
        let src = p.src.clone();
        p.open_found(&src, entry(name), cx)
    };
    let edited = |p: &super::Pane, cx: &gpui::App| -> Vec<String> {
        p.docs
            .iter()
            .map(|d| super::basename(&super::Pane::doc_path(d, cx)).to_string())
            .collect()
    };
    pane.update(cx, |p, cx| open(p, "Dockerfile", cx));
    cx.run_until_parked();
    assert_eq!(pane.read_with(cx, edited), ["Dockerfile"]);

    pane.update(cx, |p, cx| open(p, "blob", cx));
    cx.run_until_parked();
    assert_eq!(pane.read_with(cx, edited), ["Dockerfile"]);
    let peeked = pane.read_with(cx, |p, _| p.peek.as_ref().map(|(e, _)| e.name.clone()));
    assert_eq!(peeked.as_deref(), Some("blob"));

    pane.update(cx, |p, cx| {
        open(p, "blob", cx);
        open(p, ".env", cx);
    });
    cx.run_until_parked();
    assert_eq!(pane.read_with(cx, edited), ["Dockerfile", ".env"]);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A request file picked in the Developer view while another folder is shown is edited, and
/// takes what's typed.
#[gpui::test]
fn a_request_file_of_another_folder_is_edited(cx: &mut gpui::TestAppContext) {
    let dir = std::env::temp_dir().join(format!("ferry-edit-request-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("requests")).unwrap();
    let file = dir.join("requests/a.http");
    std::fs::write(&file, "GET http://localhost/\n").unwrap();
    cx.executor().allow_parking();
    cx.update(|cx| {
        cx.set_global(crate::theme::Theme::new(
            gpui::WindowAppearance::Light,
            Default::default(),
        ));
        cx.set_global(crate::settings::Prefs::default());
    });
    let at = ferry_core::platform::app_path(&dir);
    let (pane, cx) = cx.add_window_view(|_, cx| super::Pane::new(Default::default(), at, cx));
    cx.run_until_parked();
    let path = ferry_core::platform::app_path(&file);
    pane.update(cx, |p, cx| p.edit_file(path, cx));
    cx.run_until_parked();
    let ed = pane.read_with(cx, |p, _| p.doc().cloned()).unwrap();
    let text = ed.read_with(cx, |e, _| e.text.clone());
    cx.update(|window, cx| {
        text.update(cx, |e, cx| {
            gpui::EntityInputHandler::replace_text_in_range(e, None, "# ", window, cx)
        })
    });
    assert!(text.read_with(cx, |e, _| e.all_text()).starts_with("# GET"));
    // The Timeline is only its heading until that's clicked, at the bottom of the tree.
    let head = |cx: &mut gpui::VisualTestContext| cx.debug_bounds("timeline-head").unwrap();
    let shut = head(cx);
    cx.simulate_click(shut.center(), Default::default());
    cx.run_until_parked();
    let open = head(cx);
    assert!(open.top() < shut.top(), "{shut:?} {open:?}");
    cx.simulate_click(open.center(), Default::default());
    cx.run_until_parked();
    assert_eq!(head(cx), shut);
    let _ = std::fs::remove_dir_all(&dir);
}

/// In a ZIP: what's deleted goes with everything in it and comes back with Undo, another
/// archive's files are added once they're checked, and other archives are only read.
#[gpui::test]
fn a_zip_is_changed_from_the_pane(cx: &mut gpui::TestAppContext) {
    let dir = std::env::temp_dir().join(format!("ferry-zip-pane-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let zip = |name: &str, files: &[&str]| {
        let files = files.iter().map(|n| (*n, n.as_bytes(), true));
        std::fs::write(dir.join(name), ferry_zip::write(files).unwrap()).unwrap();
        ferry_core::platform::app_path(&dir.join(name))
    };
    let to = zip("to.zip", &["d/a", "d/s/b", "c"]);
    let from = zip("from.zip", &["c", "n/new"]);
    let top = format!("{to}!");
    cx.update(|cx| {
        cx.set_global(crate::theme::Theme::new(
            gpui::WindowAppearance::Light,
            Default::default(),
        ));
        cx.set_global(crate::settings::Prefs::default());
    });
    let (pane, cx) =
        cx.add_window_view(|_, cx| super::Pane::new(Default::default(), top.clone(), cx));
    cx.executor().allow_parking();
    let did = std::rc::Rc::new(std::cell::RefCell::new(vec![]));
    let seen = did.clone();
    let _sub = cx.update(|_, cx| {
        cx.subscribe(&pane, move |_, ev: &super::PaneEvent, _| {
            if let super::PaneEvent::Did(what, u) = ev {
                seen.borrow_mut().push((what.clone(), u.clone()));
            }
        })
    });
    cx.run_until_parked();
    let names = |cx: &mut gpui::VisualTestContext| {
        pane.read_with(cx, |p, _| {
            p.entries.iter().map(|e| e.name.clone()).collect::<Vec<_>>()
        })
    };
    assert_eq!(names(cx), ["d", "c"]);
    pane.update(cx, |p, cx| {
        let d = p.entries[0].clone();
        p.delete_now(vec![d], cx);
    });
    cx.run_until_parked();
    assert_eq!(names(cx), ["c"]);
    let (what, undo) = did.borrow_mut().pop().unwrap();
    assert_eq!(what, "Deleted d from to.zip");
    ferry_core::undo::run(&Default::default(), &undo)
        .said
        .unwrap();

    pane.update(cx, |p, cx| {
        assert_eq!(p.zip_to_add_to().as_deref(), Some(&*top));
        p.merge_from(top.clone(), from, cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        assert!(crate::ask::merge::asking(cx));
        crate::ask::merge::answer(window, cx);
    });
    cx.run_until_parked();
    assert_eq!(names(cx), ["d", "n", "c"]);
    let (what, _) = did.borrow_mut().pop().unwrap();
    assert_eq!(what, "Added 1 file to to.zip from from.zip");
    let _ = std::fs::remove_dir_all(&dir);
}

#[gpui::test]
fn a_signed_zip_is_asked_about_once_before_its_changed(cx: &mut gpui::TestAppContext) {
    let dir = std::env::temp_dir().join(format!("ferry-signed-pane-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let files = ["META-INF/A.SF", "META-INF/A.RSA", "x/a", "y/b", "c"];
    let files = files.iter().map(|n| (*n, n.as_bytes(), true));
    std::fs::write(dir.join("app.jar"), ferry_zip::write(files).unwrap()).unwrap();
    let jar = ferry_core::platform::app_path(&dir.join("app.jar"));
    let top = format!("{jar}!");
    cx.update(|cx| {
        cx.set_global(crate::theme::Theme::new(
            gpui::WindowAppearance::Light,
            Default::default(),
        ));
        cx.set_global(crate::settings::Prefs::default());
    });
    let (pane, cx) =
        cx.add_window_view(|_, cx| super::Pane::new(Default::default(), top.clone(), cx));
    cx.executor().allow_parking();
    let sent = std::rc::Rc::new(std::cell::RefCell::new(vec![]));
    let seen = sent.clone();
    let _sub = cx.update(|_, cx| {
        cx.subscribe(&pane, move |_, ev: &super::PaneEvent, _| match ev {
            super::PaneEvent::Drop { moving, .. } => {
                seen.borrow_mut().push(format!("drop {moving}"))
            }
            super::PaneEvent::Combine { from, into, .. } => {
                let names = [from, into].map(|p| ferry_core::device::basename(p).to_string());
                seen.borrow_mut().push(names.join(">"))
            }
            _ => {}
        })
    });
    cx.run_until_parked();
    let has = |cx: &mut gpui::VisualTestContext, name: &str| {
        pane.read_with(cx, |p, _| p.entries.iter().any(|e| e.name == name))
    };
    assert!(has(cx, "c"));
    let pick = |cx: &mut gpui::VisualTestContext, name: &str| {
        pane.update_in(cx, |p, window, cx| {
            p.pick_none();
            let e = p.entries.iter().find(|e| e.name == name).unwrap().clone();
            p.rename_entry(&e, window, cx);
        })
    };
    // Renamed: asked first, and nothing done until yes.
    pick(cx, "c");
    pane.update(cx, |p, cx| p.finish_edit("d".into(), cx));
    cx.run_until_parked();
    let asked = cx.update(|_, cx| crate::ask::asked(cx)).unwrap();
    assert!(
        asked.contains("app.jar") && asked.contains("signed"),
        "{asked}"
    );
    assert!(has(cx, "c"));
    cx.update(crate::ask::say_yes);
    cx.run_until_parked();
    assert!(has(cx, "d") && !has(cx, "c"));
    // Not asked again; and a folder given another's name is combined with it.
    pick(cx, "x");
    pane.update(cx, |p, cx| p.finish_edit("y".into(), cx));
    cx.run_until_parked();
    let asked = cx.update(|_, cx| crate::ask::asked(cx)).unwrap();
    assert!(asked.starts_with("Combine"), "{asked}");
    cx.update(crate::ask::say_yes);
    cx.run_until_parked();
    assert_eq!(sent.borrow_mut().drain(..).collect::<Vec<_>>(), ["x>y"]);

    // Dropped into it or out of it: copied. About in it: moved.
    let disk = ferry_core::platform::app_path(&dir);
    for (from, to) in [
        (format!("{disk}/loose"), top.clone()),
        (format!("{top}/d"), disk.clone()),
        (format!("{top}/d"), format!("{top}/y")),
        (jar.clone(), top.clone()),
    ] {
        pane.update_in(cx, |p, window, cx| {
            let d = super::drag::Dragged {
                src: "pc".into(),
                paths: vec![from],
                folders: false,
            };
            p.dropped(&d, to, window, cx)
        });
    }
    assert_eq!(
        *sent.borrow(),
        ["drop false", "drop false", "drop true", "drop false"]
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// Text copied elsewhere is pasted as a file whose name can be typed over at once.
#[gpui::test]
fn pasted_text_is_a_file_ready_to_be_named(cx: &mut gpui::TestAppContext) {
    let dir = std::env::temp_dir().join(format!("ferry-paste-new-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = ferry_core::platform::app_path(&dir);
    cx.update(|cx| {
        cx.set_global(crate::theme::Theme::new(
            gpui::WindowAppearance::Light,
            Default::default(),
        ));
        cx.set_global(crate::settings::Prefs::default());
        crate::text_field::bind_keys(cx);
    });
    let (pane, cx) =
        cx.add_window_view(|_, cx| super::Pane::new(Default::default(), path.clone(), cx));
    cx.executor().allow_parking();
    cx.run_until_parked();
    let until = |cx: &mut gpui::VisualTestContext, done: &dyn Fn(&super::Pane) -> bool| {
        for _ in 0..200 {
            cx.run_until_parked();
            if pane.read_with(cx, |p, _| done(p)) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("it never came");
    };
    pane.update(cx, |p, cx| {
        p.paste_new(super::Pasted::Text("hello".into()), None, cx)
    });
    until(cx, &|p| p.edit.is_some());
    cx.simulate_input("greeting");
    cx.simulate_keystrokes("enter");
    until(cx, &|p| p.entries.iter().any(|e| e.name == "greeting.txt"));
    assert_eq!(std::fs::read(dir.join("greeting.txt")).unwrap(), b"hello");
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
    let _ = std::fs::remove_dir_all(&dir);
}

#[gpui::test]
fn pictures_picked_are_converted_as_chosen_and_undone(cx: &mut gpui::TestAppContext) {
    let dir = std::env::temp_dir().join(format!("ferry-convert-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    // One red pixel.
    let mut bmp =
        b"BM\x3a\0\0\0\0\0\0\0\x36\0\0\0\x28\0\0\0\x01\0\0\0\x01\0\0\0\x01\0\x18\0".to_vec();
    bmp.resize(56, 0);
    bmp.extend([255, 0]);
    for n in ["a.bmp", "b.bmp"] {
        std::fs::write(dir.join(n), &bmp).unwrap();
    }
    let path = ferry_core::platform::app_path(&dir);
    cx.update(|cx| {
        cx.set_global(crate::theme::Theme::new(
            gpui::WindowAppearance::Light,
            Default::default(),
        ));
        cx.set_global(crate::settings::Prefs::default());
    });
    let (host, cx) = cx.add_window_view(|_, cx| {
        Asked(cx.new(|cx| super::Pane::new(Default::default(), path.clone(), cx)))
    });
    let pane = host.read_with(cx, |h, _| h.0.clone());
    let did = std::rc::Rc::new(std::cell::RefCell::new(vec![]));
    let seen = did.clone();
    let _sub = cx.update(|_, cx| {
        cx.subscribe(&pane, move |_, ev: &super::PaneEvent, _| {
            if let super::PaneEvent::Did(what, u) = ev {
                seen.borrow_mut().push((what.clone(), u.clone()));
            }
        })
    });
    cx.run_until_parked();
    pane.update_in(cx, |p, window, cx| {
        p.selected = (0..p.entries.len()).collect();
        p.convert_pictures(&super::ConvertPictures, window, cx);
    });
    cx.run_until_parked();
    let at = cx.debug_bounds("word-WebP").expect("the types are shown");
    cx.simulate_click(at.center(), Default::default());
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    let there = || dir.join("a.webp").is_file() && dir.join("b.webp").is_file();
    assert!(there());
    let (what, undo) = did.borrow_mut().pop().unwrap();
    assert_eq!(what, "Convert 2 pictures to WebP");
    ferry_core::undo::run(&Default::default(), &undo)
        .said
        .unwrap();
    assert!(!dir.join("a.webp").exists() && dir.join("a.bmp").is_file());
    let _ = std::fs::remove_dir_all(&dir);
}

#[gpui::test]
fn sounds_picked_are_converted_as_chosen_and_undone(cx: &mut gpui::TestAppContext) {
    let dir = std::env::temp_dir().join(format!("ferry-convert-sound-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    if !ferry_core::files::convert::media::available() {
        return;
    }
    // A tenth of a second of silence.
    let mut wav = b"RIFF\x64\x06\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0".to_vec();
    wav.extend(b"\x40\x1f\0\0\x80\x3e\0\0\x02\0\x10\0data\x40\x06\0\0");
    wav.resize(44 + 1600, 0);
    for n in ["a.wav", "b.wav"] {
        std::fs::write(dir.join(n), &wav).unwrap();
    }
    let path = ferry_core::platform::app_path(&dir);
    cx.update(|cx| {
        cx.set_global(crate::theme::Theme::new(
            gpui::WindowAppearance::Light,
            Default::default(),
        ));
        cx.set_global(crate::settings::Prefs::default());
    });
    let (host, cx) = cx.add_window_view(|_, cx| {
        Asked(cx.new(|cx| super::Pane::new(Default::default(), path.clone(), cx)))
    });
    let pane = host.read_with(cx, |h, _| h.0.clone());
    let did = std::rc::Rc::new(std::cell::RefCell::new(vec![]));
    let seen = did.clone();
    let _sub = cx.update(|_, cx| {
        cx.subscribe(&pane, move |_, ev: &super::PaneEvent, _| {
            if let super::PaneEvent::Did(what, u) = ev {
                seen.borrow_mut().push((what.clone(), u.clone()));
            }
        })
    });
    cx.run_until_parked();
    pane.update_in(cx, |p, window, cx| {
        p.selected = (0..p.entries.len()).collect();
        p.convert_pictures(&super::ConvertPictures, window, cx);
    });
    cx.run_until_parked();
    let at = cx.debug_bounds("word-FLAC").expect("the types are shown");
    cx.simulate_click(at.center(), Default::default());
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    let there = || dir.join("a.flac").is_file() && dir.join("b.flac").is_file();
    assert!(there());
    let (what, undo) = did.borrow_mut().pop().unwrap();
    assert_eq!(what, "Convert 2 sounds to FLAC");
    ferry_core::undo::run(&Default::default(), &undo)
        .said
        .unwrap();
    assert!(!dir.join("a.flac").exists() && dir.join("a.wav").is_file());
    let _ = std::fs::remove_dir_all(&dir);
}

/// Open as archive goes into the archive a program holds, and says when it holds none.
#[gpui::test]
fn a_program_opens_as_the_archive_in_it(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let rar = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../ext/ferry-ext-archive/tests/data/version.rar");
    let program = [&b"MZ the program"[..], &std::fs::read(rar).unwrap()].concat();
    std::fs::write(dir.path().join("a.exe"), program).unwrap();
    std::fs::write(dir.path().join("b.exe"), b"MZ only a program").unwrap();
    let path = ferry_core::platform::app_path(dir.path());
    cx.update(|cx| {
        cx.set_global(crate::theme::Theme::new(
            gpui::WindowAppearance::Light,
            Default::default(),
        ));
        cx.set_global(crate::settings::Prefs::default());
    });
    let (host, cx) = cx.add_window_view(|_, cx| {
        Asked(cx.new(|cx| {
            let mut p = super::Pane::new(Default::default(), path.clone(), cx);
            p.view = super::View::List;
            p.preview_on = false;
            p
        }))
    });
    let pane = host.read_with(cx, |h, _| h.0.clone());
    cx.executor().allow_parking();
    pane.update(cx, |p, cx| p.load(cx));
    cx.run_until_parked();
    let open = |name: &str, cx: &mut gpui::VisualTestContext| {
        pane.update_in(cx, |p, window, cx| {
            p.selected = p
                .entries
                .iter()
                .position(|e| e.name == name)
                .into_iter()
                .collect();
            assert!(p.one_program().is_some());
            p.open_as_archive(&super::OpenAsArchive, window, cx);
        });
        cx.run_until_parked();
    };
    open("b.exe", cx);
    pane.read_with(cx, |p, _| {
        assert_eq!(p.path, path);
        assert!(
            matches!(&p.notice, Some(super::Notice::Error(m)) if m == "There's no RAR or ZIP archive in b.exe.")
        );
    });
    open("a.exe", cx);
    pane.read_with(cx, |p, _| {
        assert_eq!(p.path, format!("{path}/a.exe!"));
        assert!(!p.entries.is_empty());
        assert!(!matches!(p.notice, Some(super::Notice::Error(_))));
    });
}

/// The Editor's tree builds the rows in view alone, and still scrolls to a file far down.
#[gpui::test]
fn a_big_folder_in_the_editors_tree_scrolls_to_a_file(cx: &mut gpui::TestAppContext) {
    let (dir, pane, cx) = picking("big-tree", cx);
    std::fs::create_dir_all(dir.0.join("big")).unwrap();
    for i in 0..400 {
        std::fs::write(dir.0.join(format!("big/f{i:03}.txt")), "").unwrap();
    }
    let top = pane.read_with(cx, |p, _| p.path.clone());
    let draw = |cx: &mut gpui::VisualTestContext| {
        for _ in 0..3 {
            cx.run_until_parked();
            cx.update(|window, cx| {
                window.refresh();
                window.draw(cx).clear(cx)
            });
        }
    };
    cx.simulate_resize(gpui::size(gpui::px(900.), gpui::px(500.)));
    pane.update(cx, |p, cx| {
        p.set_view(super::View::Code, cx);
        p.load(cx);
        p.toggle_code_dir(format!("{top}/big"), cx);
    });
    draw(cx);
    let at = |cx: &mut gpui::VisualTestContext| {
        pane.read_with(cx, |p, _| p.tree_scroll.0.borrow().base_handle.offset().y)
    };
    assert_eq!(at(cx), gpui::px(0.));
    let size = pane.read_with(cx, |p, _| p.tree_scroll.0.borrow().last_item_size);
    let size = size.unwrap();
    assert!(size.contents.height > gpui::px(400. * 24.));
    assert!(size.item.height < gpui::px(500.));
    pane.update(cx, |p, cx| {
        p.reveal_in_tree(format!("{top}/big/f390.txt"), cx)
    });
    draw(cx);
    assert!(at(cx) < gpui::px(-380. * 24. + 500.));
}

/// An open folder's row stays at the top of the tree while what's in it scrolls, and closing it
/// there leaves it where it was.
#[gpui::test]
fn an_open_folder_stays_at_the_top_of_the_tree(cx: &mut gpui::TestAppContext) {
    let (dir, pane, cx) = picking("stuck-tree", cx);
    std::fs::create_dir_all(dir.0.join("big")).unwrap();
    for i in 0..100 {
        std::fs::write(dir.0.join(format!("big/f{i:03}.txt")), "").unwrap();
    }
    let top = pane.read_with(cx, |p, _| p.path.clone());
    let draw = |cx: &mut gpui::VisualTestContext| {
        for _ in 0..3 {
            cx.run_until_parked();
            cx.update(|window, cx| {
                window.refresh();
                window.draw(cx).clear(cx)
            });
        }
    };
    cx.simulate_resize(gpui::size(gpui::px(900.), gpui::px(500.)));
    for view in [super::View::Code, super::View::List] {
        pane.update(cx, |p, cx| {
            p.set_view(view, cx);
            p.tree = true;
            p.load(cx);
        });
        draw(cx);
        pane.update(cx, |p, cx| match view {
            super::View::Code => p.toggle_code_dir(format!("{top}/big"), cx),
            _ => p.toggle_kids(format!("{top}/big"), cx),
        });
        draw(cx);
        let scroll = pane.read_with(cx, |p, _| match view {
            super::View::Code => p.tree_scroll.0.borrow().base_handle.clone(),
            _ => p.scroll.0.borrow().base_handle.clone(),
        });
        // "a", then "big", the folders first.
        assert!(cx.debug_bounds("stuck-1").is_none());
        scroll.set_offset(gpui::point(gpui::px(0.), gpui::px(-1000.)));
        draw(cx);
        let at = cx.debug_bounds("stuck-1").expect("big stays");
        assert_eq!(at.top(), scroll.bounds().top());
        cx.simulate_mouse_move(at.center(), None, gpui::Modifiers::none());
        match view {
            super::View::Code => {
                cx.simulate_click(at.center(), gpui::Modifiers::none());
                draw(cx);
                pane.read_with(cx, |p, _| {
                    assert!(!p.code_open.contains_key(&format!("{top}/big")))
                });
            }
            _ => {
                cx.simulate_click(at.center(), gpui::Modifiers::none());
                draw(cx);
                pane.read_with(cx, |p, _| assert!(p.selected.contains(&1)));
                assert!(scroll.offset().y > gpui::px(-100.));
            }
        }
        assert!(cx.debug_bounds("stuck-1").is_none());
    }
    // A row the keyboard goes to isn't under the folder it's in.
    pane.update(cx, |p, _| p.scroll_to(90, gpui::ScrollStrategy::Top));
    draw(cx);
    pane.update(cx, |p, _| p.scroll_to(60, gpui::ScrollStrategy::Top));
    draw(cx);
    let row = cx.debug_bounds("row-60").expect("in view");
    let big = cx.debug_bounds("stuck-1").expect("big stays");
    assert!(row.top() >= big.bottom() - gpui::px(1.), "{row:?} {big:?}");
}

/// A folder's icon nearly fills its picture's square, and rows of tiles are 4 px apart, their
/// groups' too.
#[gpui::test]
fn tiles_have_little_room_over_their_icons(cx: &mut gpui::TestAppContext) {
    let (_dir, pane, cx) = picking("tile-room", cx);
    let mut at = |group, first: usize| {
        pane.update(cx, |p, cx| {
            p.set_view(super::View::Thumbs, cx);
            p.set_group(group, cx);
        });
        cx.simulate_resize(gpui::size(gpui::px(260.), gpui::px(900.)));
        cx.run_until_parked();
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        let per = pane.read_with(cx, |p, _| p.per_row());
        let mut bounds = |name: String| {
            let b = cx.debug_bounds(Box::leak(name.clone().into_boxed_str()));
            b.unwrap_or_else(|| panic!("{name}"))
        };
        let (tile, under) = (
            bounds(format!("tile-{first}")),
            bounds(format!("tile-{}", first + per)),
        );
        assert_eq!(f32::from(under.top() - tile.bottom()), 4.);
        let icon = bounds(format!("tile-icon-{first}"));
        assert!(f32::from(icon.top() - tile.top()) <= 12., "{icon:?}");
    };
    at(crate::folder::Group::None, 0);
    at(crate::folder::Group::Kind, 1);
}

/// Sizes and dates end where their headings do, sorted by or not, and too narrow for them too.
#[gpui::test]
fn sizes_and_dates_are_on_the_right(cx: &mut gpui::TestAppContext) {
    let (_dir, _, pane, cx) = in_columns("right", cx);
    let set = |f: &dyn Fn(&mut super::Pane), cx: &mut gpui::VisualTestContext| {
        pane.update(cx, |p, cx| {
            f(p);
            cx.notify()
        });
        settle(cx);
    };
    set(&|p| p.view = super::View::List, cx);
    // The folder's rows are c, then x.txt, which has a size.
    let lined_up = |cx: &mut gpui::VisualTestContext| {
        for (head, key) in [("head-Modified", "date"), ("head-Size", "size")] {
            let head = bounds_of(head.into(), cx);
            let cell = bounds_of(format!("cell-{key}-1"), cx);
            assert_eq!(head.right(), cell.right(), "{key}");
            assert!(cell.size.width > gpui::px(0.), "{key}");
        }
        bounds_of("cell-date-1".into(), cx).size.width
    };
    let whole = lined_up(cx);
    for key in [crate::folder::SortKey::Date, crate::folder::SortKey::Size] {
        set(&|p| p.sort = p.sort.by(key), cx);
        lined_up(cx);
    }
    let narrow = |p: &mut super::Pane| p.list_w.extend([("date".to_string(), 1.)]);
    set(&narrow, cx);
    assert!(lined_up(cx) < whole);
}
