//! Tests of the tabs in the whole window: more than fit, and several panes in one.

use super::kinds::New;
use super::tab::Leaf;
use super::window_tests::{all_named, drag, draw, tree, window};
use super::*;
use crate::store::SavedTab;
use ferry_core::panes::{Axis, Node};
use gpui::{TestAppContext, VisualTestContext, px};

/// What the shown tab holds, in reading order: a file browser's folder, or "term"; the one with
/// the keyboard with a star.
fn shown(app: &Entity<Ferry>, cx: &mut VisualTestContext) -> Vec<String> {
    app.read_with(cx, |a, cx| {
        let tab = a.tab();
        let leaves = tab.tree.leaves().into_iter().enumerate();
        leaves
            .map(|(i, l)| {
                let name = match l {
                    Leaf::Files(p) => basename(&p.read(cx).path).to_string(),
                    Leaf::Term(_) => "term".into(),
                };
                format!("{name}{}", if i == tab.focus { "*" } else { "" })
            })
            .collect()
    })
}

/// The window on a folder whose name is only "top", with folders `b` and `c`.
fn on_top<'a>(
    name: &str,
    cx: &'a mut TestAppContext,
) -> (Entity<Ferry>, std::path::PathBuf, &'a mut VisualTestContext) {
    let (app, dir, cx) = window(name, cx);
    for d in ["top/b", "top/c"] {
        std::fs::create_dir_all(dir.join(d)).unwrap();
    }
    go(&app, &dir.join("top"), cx);
    (app, dir, cx)
}

/// The pane with the keyboard, on `dir`.
fn go(app: &Entity<Ferry>, dir: &std::path::Path, cx: &mut VisualTestContext) {
    let to = ferry_core::platform::app_path(dir);
    app.update(cx, |a, cx| {
        a.active_pane()
            .update(cx, |p, cx| p.open_place("pc", to, cx))
    });
    draw(cx);
}

fn split(app: &Entity<Ferry>, new: New, side: Side, cx: &mut VisualTestContext) {
    app.update_in(cx, |a, window, cx| a.split_pane(new, side, window, cx));
    draw(cx);
}

fn at(name: &'static str, cx: &mut VisualTestContext) -> gpui::Bounds<gpui::Pixels> {
    let found = cx.debug_bounds(name);
    found.unwrap_or_else(|| panic!("no {name}"))
}

fn click(name: &'static str, cx: &mut VisualTestContext) {
    let to = at(name, cx).center();
    cx.simulate_click(to, Default::default());
    draw(cx);
}

#[gpui::test]
fn new_tab_follows_the_tabs_and_stays_in_view(cx: &mut TestAppContext) {
    let (app, dir, cx) = window("newtab", cx);
    // Right after the last tab while they fit.
    let (tab, new) = (at("tab-0", cx), at("new-tab", cx));
    assert!(new.left() >= tab.right() && new.left() - tab.right() < px(12.));
    for _ in 0..20 {
        click("new-tab", cx);
    }
    assert_eq!(app.read_with(cx, |a, _| a.tabs.len()), 21);
    // More than fit: at the right end, past the strip they scroll in, with the split button.
    let (strip, new, body) = (at("tabs", cx), at("new-tab", cx), at("paper-0", cx));
    assert!(new.left() >= strip.right(), "{strip:?} {new:?}");
    let (end, split) = (at("tabs-end", cx), at("split", cx));
    assert!(end.right() <= new.left() && end.size.width >= px(24.));
    assert!(split.left() >= new.right() && split.left() - new.right() < px(4.));
    assert!(new.right() < body.right(), "{new:?} {body:?}");
    assert!(body.right() - new.right() < px(80.), "{new:?} {body:?}");
    assert!(new.size.width > px(16.));
    // The tab shown is in sight: the new one, then the first.
    let last = at("tab-20", cx);
    assert!(last.right() <= strip.right(), "{strip:?} {last:?}");
    app.update_in(cx, |a, window, cx| a.show_tab(0, window, cx));
    draw(cx);
    let first = at("tab-0", cx);
    assert!(first.left() >= strip.left(), "{strip:?} {first:?}");
    assert!(at("tab-20", cx).left() > strip.right());
    // The rail's is over its list.
    cx.update(|window, cx| {
        cx.global_mut::<Prefs>().layout = Layout::Rail;
        window.refresh();
    });
    draw(cx);
    assert!(at("new-tab", cx).bottom() <= at("tabs", cx).top());
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn new_tab_goes_back_beside_the_tabs_once_they_fit(cx: &mut TestAppContext) {
    let (app, dir, cx) = window("newtabback", cx);
    for _ in 0..20 {
        click("new-tab", cx);
    }
    assert!(at("new-tab", cx).left() > at("tabs-end", cx).left());
    while app.read_with(cx, |a, _| a.tabs.len()) > 2 {
        app.update_in(cx, |a, window, cx| a.close_tab_of(0, window, cx));
    }
    draw(cx);
    draw(cx);
    let (tab, new) = (at("tab-1", cx), at("new-tab", cx));
    assert!(new.left() >= tab.right() && new.left() - tab.right() < px(12.));
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn the_split_menu_has_the_kinds_of_pane(cx: &mut TestAppContext) {
    let (app, dir, cx) = on_top("splitmenu", cx);
    for (item, kind, want) in [
        ("sp-right", "sp-right-files", vec!["top", "top*"]),
        ("sp-down", "sp-down-term", vec!["top", "top", "term*"]),
    ] {
        click("split", cx);
        assert!(cx.debug_bounds(kind).is_none());
        click(item, cx);
        draw(cx);
        all_named(&tree(cx));
        // Beside the menu: a click in it isn't outside.
        let (from, to) = (at(item, cx), at(kind, cx));
        assert!(to.right() <= from.left() + px(8.) || to.left() >= from.right() - px(8.));
        click(kind, cx);
        assert_eq!(shown(&app, cx), want);
        assert!(app.read_with(cx, |a, _| a.split_menu.is_none()));
    }
    let (over, under) = (at("paper-1", cx), at("paper-2", cx));
    assert!(over.bottom() < under.top());
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_pane_is_never_split_to_100_px_or_less(cx: &mut TestAppContext) {
    let (app, dir, cx) = on_top("cramped", cx);
    let count = |cx: &mut VisualTestContext| app.read_with(cx, |a, _| a.tab().count());
    // Down until there's no more room: every pane is still over 100 px high.
    for _ in 0..6 {
        split(&app, New::Files, Side::Down, cx);
    }
    let n = count(cx);
    assert!((2..7).contains(&n), "{n}");
    let names = ["paper-0", "paper-1", "paper-2", "paper-3", "paper-4"];
    for name in &names[..n] {
        assert!(at(name, cx).size.height > px(100.), "{name}");
    }
    let last = at(names[n - 1], cx);
    assert!(last.size.height <= px(210.), "{last:?}");
    // It's said, its menu item does nothing, and across there's still room.
    assert!(format!("{:?}", tree(cx)).contains("no room for another pane"));
    click("split", cx);
    click("sp-down", cx);
    draw(cx);
    assert!(cx.debug_bounds("sp-down-files").is_none());
    click("sp-right", cx);
    draw(cx);
    click("sp-right-term", cx);
    assert_eq!(count(cx), n + 1);
    // Nor is a pane or a tab dropped where there's none.
    let tabs = app.read_with(cx, |a, _| a.tabs.len());
    app.update_in(cx, |a, window, cx| a.open_tab(None, window, cx));
    draw(cx);
    app.update_in(cx, |a, window, cx| a.show_tab(0, window, cx));
    draw(cx);
    let to = at(names[n - 1], cx);
    let to = gpui::point(to.center().x, to.bottom() - px(4.));
    drag_pane("grip-pane-0", to, cx);
    assert_eq!(count(cx), n + 1);
    drag_pane("tab-1", to, cx);
    assert_eq!(count(cx), n + 1);
    assert_eq!(app.read_with(cx, |a, _| a.tabs.len()), tabs + 1);
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_tab_holds_file_browsers_and_terminals(cx: &mut TestAppContext) {
    let (app, dir, cx) = on_top("panes", cx);
    assert_eq!(shown(&app, cx), ["top*"]);
    // From the keyboard: a file browser on the right, on the same folder, then one below it.
    cx.simulate_keystrokes("secondary-d");
    draw(cx);
    assert_eq!(shown(&app, cx), ["top", "top*"]);
    go(&app, &dir.join("top/b"), cx);
    cx.simulate_keystrokes("secondary-shift-d");
    draw(cx);
    assert_eq!(shown(&app, cx), ["top", "b", "b*"]);
    go(&app, &dir.join("top/c"), cx);
    let (one, two, three) = (at("paper-0", cx), at("paper-1", cx), at("paper-2", cx));
    assert!(one.right() < two.left() && two.bottom() < three.top());
    assert_eq!(one.bottom(), three.bottom());

    // A terminal below the first, in its folder.
    app.update_in(cx, |a, window, cx| a.focus_leaf(0, window, cx));
    split(&app, New::Term, Side::Down, cx);
    assert_eq!(shown(&app, cx), ["top", "term*", "b", "c"]);
    all_named(&tree(cx));
    app.read_with(cx, |a, cx| {
        let Some(Leaf::Term(t)) = a.tab().leaf(1) else {
            panic!("no terminal")
        };
        let top = ferry_core::platform::app_path(&dir.join("top"));
        assert_eq!(t.view.read(cx).dir(), top);
        // The file browsers are three, the one used last still the first.
        assert_eq!((a.panes.len(), a.active), (3, 0));
    });

    // A click moves the keyboard, and so do the keys, by where the panes are.
    click("paper-3", cx);
    assert_eq!(shown(&app, cx), ["top", "term", "b", "c*"]);
    cx.simulate_keystrokes("alt-secondary-up");
    assert_eq!(shown(&app, cx), ["top", "term", "b*", "c"]);
    cx.simulate_keystrokes("alt-secondary-left");
    assert_eq!(shown(&app, cx), ["top*", "term", "b", "c"]);
    click("paper-1", cx);
    assert_eq!(shown(&app, cx), ["top", "term*", "b", "c"]);

    // Maximised, only it shows; again, all of them.
    cx.simulate_keystrokes("secondary-shift-enter");
    draw(cx);
    assert!(cx.debug_bounds("paper-0").is_none());
    assert!(at("paper-1", cx).size.width > px(700.));
    cx.simulate_keystrokes("secondary-shift-enter");
    draw(cx);
    assert!(cx.debug_bounds("paper-0").is_some());

    // The line between the columns, dragged; a double click evens them.
    let edge = at("pane-edge-0", cx).center();
    let was = at("paper-0", cx).size.width;
    drag(edge, edge + gpui::point(px(100.), px(0.)), cx);
    let now = at("paper-0", cx).size.width;
    assert!((now - was - px(100.)).abs() < px(6.), "{was:?} {now:?}");

    // Closing one gives its room back; the last file browser stays while there's one tab.
    app.update_in(cx, |a, window, cx| a.close_tab(&CloseTab, window, cx));
    draw(cx);
    assert_eq!(shown(&app, cx), ["top*", "b", "c"]);
    app.update_in(cx, |a, window, cx| a.close_others(window, cx));
    draw(cx);
    assert_eq!(shown(&app, cx), ["top*"]);
    app.update_in(cx, |a, window, cx| a.close_tab(&CloseTab, window, cx));
    assert_eq!(shown(&app, cx), ["top*"]);
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn panes_and_tabs_are_joined_parted_and_opened_again(cx: &mut TestAppContext) {
    let (app, dir, cx) = on_top("join", cx);
    let b = ferry_core::platform::app_path(&dir.join("top/b"));
    app.update_in(cx, |a, window, cx| {
        a.open_tab(Some(("pc".into(), b)), window, cx);
        a.show_tab(0, window, cx);
    });
    draw(cx);
    // A tab dragged over a pane says where it goes, and shares the pane's room there.
    let (from, body) = (at("tab-1", cx).center(), at("paper-0", cx));
    let to = gpui::point(body.center().x, body.bottom() - px(30.));
    cx.simulate_mouse_down(from, gpui::MouseButton::Left, Default::default());
    for p in [from + gpui::point(px(6.), px(6.)), body.center(), to] {
        cx.simulate_mouse_move(p, gpui::MouseButton::Left, Default::default());
        draw(cx);
    }
    let here = at("drop-here", cx);
    assert!(here.top() > body.top() + px(100.), "{here:?} {body:?}");
    cx.simulate_mouse_up(to, gpui::MouseButton::Left, Default::default());
    draw(cx);
    assert_eq!(shown(&app, cx), ["top", "b*"]);
    assert_eq!(app.read_with(cx, |a, _| a.tabs.len()), 1);
    assert!(app.read_with(cx, |a, _| a.drop_at.is_none()));
    let down = app.read_with(cx, |a, _| match &a.tab().tree {
        Node::Split { axis, .. } => *axis == Axis::Column,
        Node::Leaf(_) => false,
    });
    assert!(down);

    // Back to a tab of its own.
    app.update_in(cx, |a, window, cx| a.pane_to_tab(window, cx));
    draw(cx);
    assert_eq!(shown(&app, cx), ["b*"]);
    assert_eq!(app.read_with(cx, |a, _| a.tabs.len()), 2);

    // A tab closed with its panes comes back with them, a new shell for its terminal.
    split(&app, New::Term, Side::Right, cx);
    split(&app, New::Files, Side::Down, cx);
    assert_eq!(shown(&app, cx), ["b", "term", "b*"]);
    app.update_in(cx, |a, window, cx| a.close_tab_of(1, window, cx));
    draw(cx);
    assert_eq!(shown(&app, cx), ["top*"]);
    app.update_in(cx, |a, window, cx| a.reopen_tab(&ReopenTab, window, cx));
    draw(cx);
    assert_eq!(shown(&app, cx), ["b", "term", "b*"]);
    std::fs::remove_dir_all(dir).unwrap();
}

/// Drags what's at `from` to `to`, and what the window says of it before it's let go.
fn drag_pane(
    from: &'static str,
    to: gpui::Point<gpui::Pixels>,
    cx: &mut VisualTestContext,
) -> Option<gpui::Bounds<gpui::Pixels>> {
    let from = at(from, cx);
    let from = gpui::point(from.left() + px(8.), from.center().y);
    cx.simulate_mouse_down(from, gpui::MouseButton::Left, Default::default());
    for p in [
        from + gpui::point(px(6.), px(6.)),
        to - gpui::point(px(3.), px(0.)),
        to,
    ] {
        cx.simulate_mouse_move(p, gpui::MouseButton::Left, Default::default());
        draw(cx);
    }
    let here = cx.debug_bounds("drop-here");
    cx.simulate_mouse_up(to, gpui::MouseButton::Left, Default::default());
    draw(cx);
    here
}

#[gpui::test]
fn panes_are_dragged_by_their_grips_and_closed(cx: &mut TestAppContext) {
    let (app, dir, cx) = on_top("dragpane", cx);
    // Alone, a pane has no grip or Close: its tab is what's dragged and closed.
    assert!(cx.debug_bounds("grip-pane-0").is_none());
    split(&app, New::Files, Side::Right, cx);
    go(&app, &dir.join("top/b"), cx);
    split(&app, New::Files, Side::Down, cx);
    go(&app, &dir.join("top/c"), cx);
    assert_eq!(shown(&app, cx), ["top", "b", "c*"]);
    all_named(&tree(cx));
    // Both are in its address bar, at the two ends.
    for (pane, grip, close) in [
        ("paper-0", "grip-pane-0", "close-pane-0"),
        ("paper-1", "grip-pane-1", "close-pane-1"),
    ] {
        let (pane, grip, close) = (at(pane, cx), at(grip, cx), at(close, cx));
        assert!(grip.left() - pane.left() < px(8.) && pane.right() - close.right() < px(12.));
        assert_eq!(grip.center().y, close.center().y);
        assert!(close.bottom() < pane.top() + px(38.));
    }

    // Over a pane it says which half it would have; its own place takes nothing.
    let own = at("paper-0", cx).center();
    assert!(drag_pane("grip-pane-0", own, cx).is_none());
    assert_eq!(shown(&app, cx), ["top*", "b", "c"]);
    let last = at("paper-2", cx);
    let to = gpui::point(last.right() - px(20.), last.center().y);
    let here = drag_pane("grip-pane-0", to, cx).expect("nothing says where");
    assert!(here.left() >= last.center().x - px(1.), "{here:?} {last:?}");
    assert_eq!(shown(&app, cx), ["b", "c", "top*"]);
    let (one, two, three) = (at("paper-0", cx), at("paper-1", cx), at("paper-2", cx));
    assert!(one.bottom() < two.top() && two.right() < three.left());
    assert!(app.read_with(cx, |a, _| a.drop_at.is_none()));

    // A terminal is dragged by its title.
    split(&app, New::Term, Side::Right, cx);
    assert_eq!(shown(&app, cx), ["b", "c", "top", "term*"]);
    let first = at("paper-0", cx);
    let to = gpui::point(first.left() + px(10.), first.center().y);
    drag_pane("term-title", to, cx).expect("nothing says where");
    assert_eq!(shown(&app, cx), ["term*", "b", "c", "top"]);
    // Any pane can be a tab: last on the strip's empty end, or before the tab it's dropped on.
    let end = at("tabs-end", cx).center();
    drag_pane("grip-term", end, cx);
    assert_eq!(shown(&app, cx), ["term*"]);
    app.update_in(cx, |a, window, cx| {
        assert_eq!((a.tabs.len(), a.tab_on), (2, 1));
        a.show_tab(0, window, cx)
    });
    draw(cx);
    let end = at("tabs-end", cx).center();
    drag_pane("grip-pane-2", end, cx);
    assert_eq!(shown(&app, cx), ["top*"]);
    app.update_in(cx, |a, window, cx| a.show_tab(0, window, cx));
    draw(cx);
    // The one beside it has the keyboard there.
    assert_eq!(shown(&app, cx), ["b", "c*"]);
    let first = at("tab-0", cx).center();
    drag_pane("grip-pane-1", first, cx);
    assert_eq!(shown(&app, cx), ["c*"]);
    assert_eq!(app.read_with(cx, |a, _| (a.tabs.len(), a.tab_on)), (4, 0));
    // Alone again, it has neither.
    assert!(cx.debug_bounds("grip-pane-0").is_none() && cx.debug_bounds("close-pane-0").is_none());

    // The only file browser can be closed: the terminal beside it stays.
    app.update_in(cx, |a, window, cx| a.show_tab(1, window, cx));
    draw(cx);
    split(&app, New::Term, Side::Right, cx);
    assert_eq!(shown(&app, cx), ["b", "term*"]);
    click("close-pane-0", cx);
    assert_eq!(shown(&app, cx), ["term*"]);
    assert_eq!(app.read_with(cx, |a, _| a.tabs.len()), 4);

    // Each pane's Close closes that one, the keyboard staying where it is.
    split(&app, New::Files, Side::Right, cx);
    split(&app, New::Files, Side::Right, cx);
    assert_eq!(shown(&app, cx), ["term", "b", "b*"]);
    click("close-pane-1", cx);
    assert_eq!(shown(&app, cx), ["term", "b*"]);
    cx.update(|window, cx| window.dispatch_action(Box::new(ClosePane), cx));
    draw(cx);
    assert_eq!(shown(&app, cx), ["term*"]);
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_pane_without_an_address_bar_has_a_line_for_its_grip(cx: &mut TestAppContext) {
    let (app, dir, cx) = on_top("nobar", cx);
    app.update_in(cx, |a, window, cx| {
        a.open_dupes(crate::dupes::Look::Same, window, cx)
    });
    split(&app, New::Files, Side::Right, cx);
    assert!(app.read_with(cx, |a, cx| a.panes[0].read(cx).dupes_view().is_some()));
    all_named(&tree(cx));
    let end = at("paper-1", cx);
    let to = gpui::point(end.right() - px(20.), end.center().y);
    drag_pane("grip-pane-0", to, cx).expect("nothing says where");
    assert!(app.read_with(cx, |a, cx| a.panes[1].read(cx).dupes_view().is_some()));
    click("close-pane-1", cx);
    assert_eq!(app.read_with(cx, |a, _| a.panes.len()), 1);
    assert!(cx.debug_bounds("grip-pane-0").is_none());
    std::fs::remove_dir_all(dir).unwrap();
}

/// Opens the SQLite file `name` of the scratch folder `dir` from the pane with the keyboard, as a
/// double click does.
fn open_db(app: &Entity<Ferry>, dir: &std::path::Path, name: &str, cx: &mut VisualTestContext) {
    let file = dir.join(name);
    let made = rusqlite::Connection::open(&file).unwrap();
    made.execute_batch("CREATE TABLE IF NOT EXISTS t (a); INSERT INTO t VALUES (1);")
        .unwrap();
    drop(made);
    let e = ferry_core::device::Entry {
        name: name.into(),
        path: ferry_core::platform::app_path(&file),
        dir: false,
        size: 0,
        mtime: 0,
        hidden: false,
    };
    app.update(cx, |a, cx| {
        a.active_pane()
            .update(cx, |_, cx| cx.emit(crate::pane::PaneEvent::OpenDb(e)))
    });
    draw(cx);
}

/// The shown tab's panes: a database's name, a folder's or "term", as `shown`.
fn named(app: &Entity<Ferry>, cx: &mut VisualTestContext) -> Vec<String> {
    app.read_with(cx, |a, cx| {
        let tab = a.tab();
        let leaves = tab.tree.leaves().into_iter().enumerate();
        leaves
            .map(|(i, l)| {
                let name = l
                    .pane()
                    .map_or("term".into(), |p| p.read(cx).tab_name(cx).to_string());
                format!("{name}{}", if i == tab.focus { "*" } else { "" })
            })
            .collect()
    })
}

#[gpui::test]
fn a_database_opens_in_a_pane_beside_the_files(cx: &mut TestAppContext) {
    let (app, dir, cx) = on_top("dbpane", cx);
    open_db(&app, &dir.join("top"), "one.sqlite", cx);
    assert_eq!(named(&app, cx), ["top", "one.sqlite*"]);
    assert_eq!(app.read_with(cx, |a, _| a.tabs.len()), 1);
    all_named(&tree(cx));
    // The grip and Close are at the ends of its own bar, which is as high as the one beside it.
    let (files, db) = (at("paper-0", cx), at("paper-1", cx));
    let (grip, close) = (at("grip-pane-1", cx), at("close-pane-1", cx));
    assert!(files.right() < db.left() && files.top() == db.top());
    assert!(grip.left() - db.left() < px(8.) && db.right() - close.right() < px(12.));
    assert_eq!(grip.center().y, close.center().y);
    assert_eq!(grip.center().y, at("grip-pane-0", cx).center().y);

    // It isn't "the other pane", which would copy into a folder that isn't seen; and a folder
    // gone to from outside the panes shows in the files beside it.
    app.update(cx, |a, cx| {
        let (files, db) = (a.panes[0].clone(), a.panes[1].clone());
        assert!(a.tab().other(&files, cx).is_none());
        assert_eq!(a.tab().other(&db, cx), Some(files.clone()));
        assert!(a.pair_of_panes(cx).is_none());
        assert_eq!(a.files_pane(cx), files);
    });
    draw(cx);
    assert_eq!(named(&app, cx), ["top*", "one.sqlite"]);

    // Another is under the first, and is dragged by its grip.
    open_db(&app, &dir.join("top"), "two.sqlite", cx);
    assert_eq!(named(&app, cx), ["top", "one.sqlite", "two.sqlite*"]);
    let (one, two) = (at("paper-1", cx), at("paper-2", cx));
    assert!(one.bottom() < two.top() && one.left() == two.left());
    let to = gpui::point(files.left() + px(10.), files.center().y);
    drag_pane("grip-pane-2", to, cx).expect("nothing says where");
    assert_eq!(named(&app, cx), ["two.sqlite*", "top", "one.sqlite"]);
    click("close-pane-0", cx);
    assert_eq!(named(&app, cx), ["top*", "one.sqlite"]);
    assert_eq!(app.read_with(cx, |a, _| a.dbs.len()), 1);

    // Dragged to the tabs it's a tab of its own, without a grip.
    let end = at("tabs-end", cx).center();
    drag_pane("grip-pane-1", end, cx);
    assert_eq!(named(&app, cx), ["one.sqlite*"]);
    assert!(cx.debug_bounds("grip-pane-0").is_none() && cx.debug_bounds("db-close").is_some());
    // Closed, the terminal beside it has the tab.
    split(&app, New::Term, Side::Right, cx);
    assert_eq!(named(&app, cx), ["one.sqlite", "term*"]);
    click("close-pane-0", cx);
    assert_eq!(named(&app, cx), ["term*"]);
    assert_eq!(
        app.read_with(cx, |a, _| (a.tabs.len(), a.dbs.len())),
        (2, 0)
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_full_tab_opens_a_database_in_a_new_one(cx: &mut TestAppContext) {
    let (app, dir, cx) = on_top("dbfull", cx);
    // The largest is split each time: there's no room to halve the same one again and again.
    for _ in 0..11 {
        app.update_in(cx, |a, window, cx| {
            let sizes = a.tab().tree.sizes((900., 700.), 6.);
            let area = |i: &usize| sizes[*i].0 * sizes[*i].1;
            let at = (0..sizes.len()).max_by(|i, j| area(i).total_cmp(&area(j)));
            let at = at.unwrap();
            a.focus_leaf(at, window, cx);
            let wide = sizes[at].0 > sizes[at].1;
            let side = if wide { Side::Right } else { Side::Down };
            a.split_pane(New::Files, side, window, cx);
        });
        draw(cx);
    }
    assert_eq!(shown(&app, cx).len(), 12);
    open_db(&app, &dir.join("top"), "one.sqlite", cx);
    assert_eq!(named(&app, cx), ["one.sqlite*"]);
    assert_eq!(app.read_with(cx, |a, _| a.tabs.len()), 2);
    // Closed and opened again, it's in the pane it was in, with no other one made for it.
    split(&app, New::Files, Side::Right, cx);
    assert_eq!(named(&app, cx), ["one.sqlite", "top*"]);
    app.update_in(cx, |a, window, cx| a.close_tab_of(1, window, cx));
    draw(cx);
    app.update_in(cx, |a, window, cx| a.reopen_tab(&ReopenTab, window, cx));
    draw(cx);
    assert_eq!(named(&app, cx), ["one.sqlite", "top*"]);
    assert_eq!(app.read_with(cx, |a, _| a.tabs.len()), 2);
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_database_with_no_room_beside_the_files_opens_in_a_new_tab(cx: &mut TestAppContext) {
    let (app, dir, cx) = on_top("dbcramped", cx);
    for _ in 0..6 {
        split(&app, New::Files, Side::Right, cx);
    }
    let n = shown(&app, cx).len();
    assert!(n < 7, "{n}");
    open_db(&app, &dir.join("top"), "one.sqlite", cx);
    assert_eq!(named(&app, cx), ["one.sqlite*"]);
    assert_eq!(app.read_with(cx, |a, _| a.tabs.len()), 2);
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn the_other_pane_is_the_one_used_last(cx: &mut TestAppContext) {
    let (app, dir, cx) = on_top("other", cx);
    for d in ["top/b", "top/c"] {
        split(&app, New::Files, Side::Right, cx);
        go(&app, &dir.join(d), cx);
    }
    let other = |cx: &mut VisualTestContext| {
        app.read_with(cx, |a, cx| {
            let p = a.tab().other(&a.active_pane(), cx).unwrap();
            basename(&p.read(cx).path).to_string()
        })
    };
    assert_eq!(shown(&app, cx), ["top", "b", "c*"]);
    assert_eq!(other(cx), "b");
    app.update_in(cx, |a, window, cx| {
        a.focus_leaf(0, window, cx);
        a.focus_leaf(2, window, cx);
    });
    assert_eq!(other(cx), "top");
    // The pair compared is those two, and only they are marked.
    app.update(cx, |a, cx| a.compare(cx));
    draw(cx);
    let marked = |cx: &mut VisualTestContext| {
        app.read_with(cx, |a, cx| {
            let on = a.panes.iter().map(|p| p.read(cx).comparing());
            on.collect::<Vec<_>>()
        })
    };
    // One is inside the other here: refused, nothing marked.
    assert_eq!(marked(cx), [false; 3]);
    app.update_in(cx, |a, window, cx| {
        a.focus_leaf(1, window, cx);
        a.focus_leaf(2, window, cx);
        a.compare(cx);
    });
    draw(cx);
    assert_eq!(marked(cx), [false, true, true]);
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_sync_pair_opens_without_taking_a_pane_from_its_folder(cx: &mut TestAppContext) {
    let (app, dir, cx) = on_top("pair", cx);
    let path = |d: &str| ferry_core::platform::app_path(&dir.join(d));
    let pair = |from: &str, to: &str| Pair {
        from: "pc".into(),
        from_dir: path(from),
        to: "pc".into(),
        to_dir: path(to),
        mode: "copy".into(),
    };
    let open = |p: Pair, cx: &mut VisualTestContext| {
        app.update_in(cx, |a, window, cx| a.open_pair(p, window, cx));
        draw(cx);
        app.read_with(cx, |a, _| a.tabs.len())
    };
    assert_eq!(open(pair("top/b", "top/c"), cx), 2);
    assert_eq!(shown(&app, cx), ["b*", "c"]);
    // The other way round, in the same tab, which is found again from another.
    assert_eq!(open(pair("top/c", "top/b"), cx), 2);
    assert_eq!(shown(&app, cx), ["c*", "b"]);
    app.update_in(cx, |a, window, cx| a.show_tab(0, window, cx));
    assert_eq!(open(pair("top/b", "top/c"), cx), 2);
    assert_eq!(shown(&app, cx), ["b*", "c"]);
    assert!(app.read_with(cx, |a, _| a.sync.is_some()));
    // One of them closed, the sync ends.
    app.update_in(cx, |a, window, cx| a.close_tab(&CloseTab, window, cx));
    assert!(app.read_with(cx, |a, _| a.sync.is_none()));
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn tabs_with_panes_are_kept_and_come_back(cx: &mut TestAppContext) {
    let (app, dir, cx) = on_top("kept", cx);
    split(&app, New::Files, Side::Right, cx);
    go(&app, &dir.join("top/b"), cx);
    split(&app, New::Term, Side::Down, cx);
    let c = ferry_core::platform::app_path(&dir.join("top/c"));
    let kept = app.update_in(cx, |a, window, cx| {
        a.open_tab(Some(("pc".into(), c)), window, cx);
        a.show_tab(0, window, cx);
        a.snapshot("w".into(), cx)
    });
    let of = |t: &SavedTab| {
        let all = t.layout.leaves().into_iter();
        all.map(|p| (basename(&p.path).to_string(), p.term))
            .collect::<Vec<_>>()
    };
    let (tabs, on) = kept.tabs();
    assert_eq!(on, 0);
    let row = |s: &str, term| (s.to_string(), term);
    assert_eq!(
        of(&tabs[0]),
        [row("top", false), row("b", false), row("b", true)]
    );
    assert_eq!(of(&tabs[1]), [row("c", false)]);
    // An older Ferry finds a file browser for each tab.
    assert_eq!((kept.sides.len(), kept.sides[0].len()), (1, 2));

    // Read back, with a folder gone since left out, its terminal with it.
    let json = serde_json::to_string(&kept).unwrap();
    let back: Workspace = serde_json::from_str(&json).unwrap();
    let put = |w: Workspace, gone: &[&str], cx: &mut VisualTestContext| {
        let gone = gone
            .iter()
            .map(|d| ferry_core::platform::app_path(&dir.join(d)));
        let gone: HashSet<String> = gone.collect();
        let done = app.update_in(cx, |a, window, cx| a.apply_now(w, &gone, window, cx));
        draw(cx);
        done
    };
    assert!(put(back.clone(), &[], cx));
    assert_eq!(shown(&app, cx), ["top", "b", "term*"]);
    assert!(put(back.clone(), &["top/b"], cx));
    assert_eq!(shown(&app, cx), ["top*"]);
    assert!(put(back.clone(), &["top/b", "top"], cx));
    assert_eq!(shown(&app, cx), ["c*"]);
    assert!(!put(back, &["top/b", "top", "top/c"], cx));
    assert_eq!(shown(&app, cx), ["c*"]);
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_pane_with_changes_not_saved_isnt_closed(cx: &mut TestAppContext) {
    let (app, dir, cx) = on_top("unsaved", cx);
    std::fs::write(dir.join("top/a.txt"), "one\n").unwrap();
    split(&app, New::Files, Side::Right, cx);
    let root = ferry_core::platform::app_path(&dir.join("top"));
    app.update(cx, |a, cx| {
        let path = format!("{root}/a.txt");
        a.active_pane()
            .update(cx, |p, cx| p.open_line(&root, path, 1, 0..1, cx));
    });
    super::window_tests::rest(cx);
    cx.simulate_input("typed");
    draw(cx);
    let unsaved = |cx: &mut VisualTestContext| {
        app.read_with(cx, |a, cx| {
            let on = a.every().into_iter();
            on.filter(|p| p.read(cx).unsaved(cx).is_some()).count()
        })
    };
    assert_eq!(unsaved(cx), 1);
    // Not the pane, nor "only this one" from its neighbour, nor its tab from another.
    app.update_in(cx, |a, window, cx| {
        a.close_tab(&CloseTab, window, cx);
        assert_eq!(a.tab().count(), 2);
        a.focus_leaf(0, window, cx);
        a.close_others(window, cx);
        assert_eq!((a.tab().count(), a.tab().focus), (2, 1));
        a.focus_leaf(0, window, cx);
        a.open_tab(None, window, cx);
        a.close_tab_of(0, window, cx);
        // It's shown, to be saved or thrown away.
        assert_eq!((a.tabs.len(), a.tab_on, a.tab().focus), (2, 0, 1));
    });
    assert_eq!(unsaved(cx), 1);
    std::fs::remove_dir_all(dir).unwrap();
}

/// The kinds of the shown tab's panes.
fn kinds(app: &Entity<Ferry>, cx: &mut VisualTestContext) -> Vec<Option<crate::pane::TabKind>> {
    app.read_with(cx, |a, cx| {
        let leaves = a.tab().tree.leaves().into_iter();
        leaves
            .map(|l| l.pane().map(|p| p.read(cx).kind()))
            .collect()
    })
}

/// Picks files `names` of the folder shown.
fn pick(app: &Entity<Ferry>, names: &[&str], cx: &mut VisualTestContext) {
    app.update(cx, |a, cx| {
        a.active_pane().update(cx, |p, cx| {
            p.pick_named(names);
            cx.notify();
        })
    });
    draw(cx);
}

/// Waits for what's read in the background.
fn settle(cx: &mut VisualTestContext) {
    for _ in 0..3 {
        cx.run_until_parked();
        draw(cx);
    }
}

#[gpui::test]
fn the_terminal_opens_under_its_files_and_is_used_again(cx: &mut TestAppContext) {
    let (app, dir, cx) = on_top("termdown", cx);
    split(&app, New::Files, Side::Right, cx);
    app.update_in(cx, |a, window, cx| a.focus_leaf(0, window, cx));
    draw(cx);
    cx.simulate_keystrokes("ctrl-`");
    draw(cx);
    assert_eq!(shown(&app, cx), ["top", "term*", "top"]);
    let (files, term, beside) = (at("paper-0", cx), at("paper-1", cx), at("paper-2", cx));
    assert!(files.bottom() < term.top() && files.left() == term.left());
    assert!(term.right() < beside.left());
    // From the files again: the same one.
    app.update_in(cx, |a, window, cx| a.focus_leaf(0, window, cx));
    draw(cx);
    cx.simulate_keystrokes("ctrl-`");
    draw(cx);
    assert_eq!(shown(&app, cx), ["top", "term*", "top"]);
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_new_tab_starts_as_the_kind_picked(cx: &mut TestAppContext) {
    let (app, dir, cx) = on_top("tabkind", cx);
    let to = at("new-tab", cx).center();
    cx.simulate_mouse_down(to, gpui::MouseButton::Right, Default::default());
    cx.simulate_mouse_up(to, gpui::MouseButton::Right, Default::default());
    draw(cx);
    all_named(&tree(cx));
    assert!(cx.debug_bounds("tab-kind-files").is_some());
    click("tab-kind-term", cx);
    assert_eq!(shown(&app, cx), ["term*"]);
    let kept = app.update(cx, |a, cx| {
        assert!(a.kind_menu.is_none());
        assert_eq!((a.tabs.len(), a.tab_on), (2, 1));
        a.snapshot("w".into(), cx)
    });
    all_named(&tree(cx));
    // It comes back as it was.
    let json = serde_json::to_string(&kept).unwrap();
    let back: Workspace = serde_json::from_str(&json).unwrap();
    assert!(app.update_in(cx, |a, window, cx| a.apply_now(
        back,
        &HashSet::new(),
        window,
        cx
    )));
    draw(cx);
    assert_eq!(app.read_with(cx, |a, _| (a.tabs.len(), a.tab_on)), (2, 1));
    assert_eq!(shown(&app, cx), ["term*"]);
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_pane_shows_one_file_and_comes_back(cx: &mut TestAppContext) {
    use crate::pane::TabKind;
    let (app, dir, cx) = on_top("onefile", cx);
    let top = dir.join("top");
    std::fs::write(top.join("new.txt"), "one\ntwo\n").unwrap();
    std::fs::write(top.join("old.txt"), "one\nthree\n").unwrap();
    let past = std::time::SystemTime::now() - std::time::Duration::from_secs(900);
    let old = std::fs::File::options()
        .write(true)
        .open(top.join("old.txt"))
        .unwrap();
    old.set_modified(past).unwrap();
    go(&app, &top, cx);

    pick(&app, &["new.txt"], cx);
    split(&app, New::Editor, Side::Right, cx);
    settle(cx);
    assert_eq!(named(&app, cx), ["top", "new.txt*"]);
    app.update_in(cx, |a, window, cx| a.focus_leaf(0, window, cx));
    split(&app, New::Document, Side::Down, cx);
    settle(cx);
    assert_eq!(named(&app, cx), ["top", "new.txt*", "new.txt"]);
    app.update_in(cx, |a, window, cx| a.focus_leaf(0, window, cx));
    pick(&app, &["new.txt", "old.txt"], cx);
    split(&app, New::Compare, Side::Down, cx);
    settle(cx);
    // The older is first.
    let want = ["top", "old.txt ↔ new.txt*", "new.txt", "new.txt"];
    assert_eq!(named(&app, cx), want);
    let all = [
        TabKind::Files,
        TabKind::Compare,
        TabKind::Document,
        TabKind::Editor,
    ];
    assert_eq!(kinds(&app, cx), all.map(Some));
    all_named(&tree(cx));

    let kept = app.update(cx, |a, cx| a.snapshot("w".into(), cx));
    let json = serde_json::to_string(&kept).unwrap();
    let back: Workspace = serde_json::from_str(&json).unwrap();
    std::fs::remove_file(top.join("old.txt")).unwrap();
    assert!(app.update_in(cx, |a, window, cx| a.apply_now(
        back,
        &HashSet::new(),
        window,
        cx
    )));
    settle(cx);
    assert_eq!(kinds(&app, cx), all.map(Some));
    // One that's gone says so in its pane.
    let said = format!("{:?}", tree(cx));
    assert!(said.contains("old.txt isn't there any more."), "{said}");
    cx.simulate_keystrokes("secondary-w");
    settle(cx);
    assert_eq!(named(&app, cx).len(), 3);
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn a_panes_kind_is_changed_and_changed_back(cx: &mut TestAppContext) {
    use crate::pane::TabKind;
    let (app, dir, cx) = on_top("changekind", cx);
    std::fs::write(dir.join("top/a.txt"), "one\n").unwrap();
    go(&app, &dir.join("top"), cx);
    let files = app.read_with(cx, |a, _| a.active_pane().entity_id());
    // The first thing in the status bar.
    let (pane, kind) = (at("paper-0", cx), at("pane-kind", cx));
    assert!(kind.left() - pane.left() < px(16.) && pane.bottom() - kind.bottom() < px(12.));
    click("pane-kind", cx);
    all_named(&tree(cx));
    click("kind-term", cx);
    assert_eq!(shown(&app, cx), ["term*"]);
    // No shell was started here, so nothing runs in it.
    let id = app.read_with(cx, |a, _| a.tab().leaf(0).unwrap().id());
    let back = super::kinds::Place::Change(id);
    let change = |new, cx: &mut VisualTestContext| {
        app.update_in(cx, |a, window, cx| a.make(new, back, window, cx));
        settle(cx);
    };
    change(New::Files, cx);
    assert_eq!(shown(&app, cx), ["top*"]);
    // The same one, as it was.
    assert_eq!(app.read_with(cx, |a, _| a.active_pane().entity_id()), files);

    // One file, then changed text: it stays until that's saved.
    pick(&app, &["a.txt"], cx);
    click("pane-kind", cx);
    click("kind-editor", cx);
    settle(cx);
    assert_eq!(kinds(&app, cx), [Some(TabKind::Editor)]);
    cx.simulate_input("x");
    draw(cx);
    click("pane-kind", cx);
    click("kind-files", cx);
    assert_eq!(kinds(&app, cx), [Some(TabKind::Editor)]);
    let said = format!("{:?}", tree(cx));
    assert!(said.contains("a.txt"), "{said}");
    cx.simulate_keystrokes("secondary-s");
    settle(cx);
    click("pane-kind", cx);
    click("kind-files", cx);
    settle(cx);
    assert_eq!(kinds(&app, cx), [Some(TabKind::Files)]);
    assert_eq!(shown(&app, cx), ["top*"]);
    assert!(
        std::fs::read_to_string(dir.join("top/a.txt"))
            .unwrap()
            .contains('x')
    );
    std::fs::remove_dir_all(dir).unwrap();
}
