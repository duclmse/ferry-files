//! Tests of the whole window: what a screen reader is told of it, and its buttons reached from
//! the keyboard. It reads a scratch folder, no device and none of the user's settings.

use super::Ferry;
use crate::store::{Saved, SavedPane};
use gpui::{Entity, TestAppContext, VisualTestContext};
use serde_json::Value;

/// The window on a scratch folder with `b`, a folder, and `a.txt`.
pub(super) fn window<'a>(
    name: &str,
    cx: &'a mut TestAppContext,
) -> (Entity<Ferry>, std::path::PathBuf, &'a mut VisualTestContext) {
    let dir = std::env::temp_dir().join(format!("ferry-window-{name}-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("b")).unwrap();
    std::fs::write(dir.join("a.txt"), "x").unwrap();
    let path = ferry_core::platform::app_path(&dir);
    cx.update(|cx| {
        cx.set_global(crate::theme::Theme::new(
            gpui::WindowAppearance::Light,
            Default::default(),
        ));
        cx.set_global(crate::settings::Prefs::default());
        crate::keys::bind_all(&Default::default(), cx);
    });
    let saved = Saved {
        panes: vec![SavedPane {
            path,
            ..Default::default()
        }],
        ..Default::default()
    };
    let (app, cx) =
        cx.add_window_view(|window, cx| Ferry::new(Default::default(), None, saved, window, cx));
    cx.executor().allow_parking();
    cx.simulate_accessibility_activation();
    cx.simulate_resize(gpui::size(gpui::px(1200.), gpui::px(800.)));
    draw(cx);
    (app, dir, cx)
}

pub(super) fn draw(cx: &mut VisualTestContext) {
    for _ in 0..4 {
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.simulate_next_frame(cx);
            window.refresh();
            window.draw(cx).clear(cx)
        });
    }
}

pub(super) fn tree(cx: &mut VisualTestContext) -> Value {
    let json = cx.update(|window, _| window.debug_a11y_tree_json());
    serde_json::from_str(&json.expect("a tree")).unwrap()
}

/// What each node is called: "Role label".
fn nodes(tree: &Value) -> Vec<String> {
    let nodes = tree["nodes"].as_object().unwrap().values();
    nodes
        .map(|n| {
            let said = |k: &str| n["aria"][k].as_str().unwrap_or_default().to_string();
            format!("{} {}", said("role"), said("label"))
        })
        .collect()
}

/// Every node that can be pressed says what it is.
pub(super) fn all_named(tree: &Value) {
    for n in tree["nodes"].as_object().unwrap().values() {
        let a = &n["aria"];
        let presses = a["on_action"]
            .as_array()
            .is_some_and(|l| l.iter().any(|x| x == "Click"));
        let named = ["label", "value", "placeholder"]
            .iter()
            .any(|k| a[*k].as_str().is_some_and(|s| !s.is_empty()));
        assert!(!presses || named, "no name: {n:#}");
    }
}

/// The name of what has the keyboard.
fn focused(cx: &mut VisualTestContext) -> String {
    let t = tree(cx);
    let id = t["gpui_focus"].as_str().unwrap_or_default().to_string();
    let a = &t["nodes"][&id]["aria"];
    a["label"].as_str().unwrap_or_default().to_string()
}

#[gpui::test]
fn a_screen_reader_is_told_the_files_and_every_button(cx: &mut TestAppContext) {
    let (app, dir, cx) = window("said", cx);
    let t = tree(cx);
    all_named(&t);
    let all = nodes(&t);
    for start in [
        "ListBoxOption a.txt, ",
        "ListBoxOption b, ",
        "TabList Tabs",
        "Tab ",
        "Group Sidebar",
        "Group Path",
        "Button Sort by Name",
    ] {
        assert!(
            all.iter().any(|n| n.starts_with(start)),
            "{start}: {all:#?}"
        );
    }
    // Settings, over the window: each of its tabs.
    app.update_in(cx, |a, window, cx| a.open_settings(window, cx));
    draw(cx);
    let more = tree(cx);
    all_named(&more);
    assert!(nodes(&more).len() > all.len());
    // Only the pages that look at nothing of the user's as they open.
    use crate::settings::Tab;
    for tab in [Tab::Files, Tab::Keys] {
        app.update_in(cx, |a, window, cx| {
            let view = a.settings.as_ref().unwrap().0.clone();
            view.update(cx, |v, cx| v.show_tab(tab, window, cx));
        });
        draw(cx);
        all_named(&tree(cx));
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[gpui::test]
fn buttons_are_reached_from_the_keyboard_and_left_again(cx: &mut TestAppContext) {
    let (app, dir, cx) = window("reach", cx);
    let files = focused(cx);
    assert!(!files.is_empty());
    // Until it's asked for, no button can take the keyboard from the files.
    assert!(!crate::reach::on());
    cx.simulate_keystrokes("secondary-f6");
    draw(cx);
    let first = focused(cx);
    assert!(!first.is_empty() && first != files, "{first}");
    cx.simulate_keystrokes("tab");
    draw(cx);
    let second = focused(cx);
    assert!(!second.is_empty() && second != first, "{second}");
    cx.simulate_keystrokes("shift-tab");
    draw(cx);
    assert_eq!(focused(cx), first);
    cx.simulate_keystrokes("escape");
    draw(cx);
    assert_eq!(focused(cx), files);
    assert!(!crate::reach::on());

    // Settings open: only what's in it is gone to, however often.
    app.update_in(cx, |a, window, cx| a.open_settings(window, cx));
    draw(cx);
    cx.simulate_keystrokes("secondary-f6");
    draw(cx);
    for _ in 0..80 {
        let inside = cx.update(|window, _| {
            let stack = window.context_stack();
            stack.iter().any(|c| c.contains("OverSettings"))
        });
        assert!(inside, "{}", focused(cx));
        cx.simulate_keystrokes("tab");
        draw(cx);
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[gpui::test]
fn quick_open_lists_the_folder_and_opens_what_is_picked(cx: &mut TestAppContext) {
    let (app, dir, cx) = window("quick", cx);
    std::fs::write(dir.join("b/inner.txt"), "inside").unwrap();
    std::fs::write(dir.join("b/gone.txt"), "x").unwrap();
    let said = |cx: &mut VisualTestContext| nodes(&tree(cx)).join("\n");

    cx.simulate_keystrokes("secondary-o");
    draw(cx);
    let t = tree(cx);
    all_named(&t);
    for row in ["a.txt, File", "b/gone.txt, File", "b/inner.txt, File"] {
        let row = format!("ListBoxOption {row}");
        assert!(nodes(&t).contains(&row), "{row}: {:#?}", nodes(&t));
    }
    cx.simulate_input("inner");
    draw(cx);
    cx.simulate_keystrokes("enter");
    draw(cx);
    assert!(app.read_with(cx, |a, _| a.palette.is_none()));
    assert!(said(cx).contains("Button Close inner.txt"), "{}", said(cx));

    // Gone by the time it's picked: it says so.
    cx.simulate_keystrokes("secondary-o");
    draw(cx);
    cx.simulate_input("gone");
    draw(cx);
    std::fs::remove_file(dir.join("b/gone.txt")).unwrap();
    cx.simulate_keystrokes("enter");
    draw(cx);
    assert!(said(cx).contains("Can't open"), "{}", said(cx));
    let _ = std::fs::remove_dir_all(dir);
}

/// A key down and up again: a button is pressed as it comes up.
fn press(key: &'static str, cx: &mut VisualTestContext) {
    let keystroke = gpui::Keystroke::parse(key).unwrap();
    cx.simulate_event(gpui::KeyDownEvent {
        keystroke: keystroke.clone(),
        is_held: false,
        prefer_character_input: false,
    });
    cx.simulate_event(gpui::KeyUpEvent { keystroke });
    draw(cx);
}

/// Goes on with Tab until what's called `name` has the keyboard.
fn tab_to(name: &str, cx: &mut VisualTestContext) {
    let mut seen = vec![];
    for _ in 0..150 {
        let now = focused(cx);
        if now.starts_with(name) {
            return;
        }
        seen.push(now);
        cx.simulate_keystrokes("tab");
        draw(cx);
    }
    panic!("no {name}: {seen:#?}");
}

#[gpui::test]
fn space_presses_a_button_gone_to_and_the_mouse_ends_it(cx: &mut TestAppContext) {
    let (_, dir, cx) = window("press", cx);
    let files = focused(cx);
    let order = |cx: &mut VisualTestContext| {
        let all = nodes(&tree(cx));
        all.into_iter()
            .find(|n| n.starts_with("Button Sort by Name"))
    };
    let was = order(cx).unwrap();
    cx.simulate_keystrokes("secondary-f6");
    draw(cx);
    tab_to("Sort by Name", cx);
    press("space", cx);
    assert_ne!(order(cx).unwrap(), was);
    // Pressing the mouse, wherever: no button keeps the keyboard.
    let at = gpui::point(gpui::px(700.), gpui::px(600.));
    cx.simulate_mouse_down(at, gpui::MouseButton::Left, Default::default());
    cx.simulate_mouse_up(at, gpui::MouseButton::Left, Default::default());
    draw(cx);
    assert!(!crate::reach::on());
    assert_eq!(focused(cx), files);
    let _ = std::fs::remove_dir_all(dir);
}

#[gpui::test]
fn a_dialogs_choices_are_gone_through_with_tab(cx: &mut TestAppContext) {
    use crate::ask::options::{Row, ask, asking};
    let (_, dir, cx) = window("dialog", cx);
    let files = focused(cx);
    let done = std::rc::Rc::new(std::cell::RefCell::new(None));
    let show = |cx: &mut VisualTestContext| {
        let done = done.clone();
        cx.update(|_, cx| {
            let rows = vec![Row::new("Size", &["Small", "Large"], 0)];
            let end = move |lit: Vec<usize>, _: &mut _, _: &mut _| *done.borrow_mut() = Some(lit);
            ask(("Convert", "About it", "Convert it"), rows, end, cx)
        });
        draw(cx);
    };
    show(cx);
    all_named(&tree(cx));
    // The first Tab makes the buttons ones that can be gone to, and goes to one.
    cx.simulate_keystrokes("tab");
    draw(cx);
    tab_to("Size: Large", cx);
    // Enter on a choice picks it, and doesn't answer the dialog.
    press("enter", cx);
    assert!(cx.update(|_, cx| asking(cx)));
    tab_to("Convert it", cx);
    press("space", cx);
    assert_eq!(done.borrow_mut().take(), Some(vec![1]));
    assert!(!cx.update(|_, cx| asking(cx)));
    assert_eq!(focused(cx), files);

    // Cancel, from the keyboard too.
    show(cx);
    cx.simulate_keystrokes("tab");
    draw(cx);
    tab_to("Cancel", cx);
    press("space", cx);
    assert!(!cx.update(|_, cx| asking(cx)));
    assert_eq!(*done.borrow(), None);
    let _ = std::fs::remove_dir_all(dir);
}

#[gpui::test]
fn the_palette_and_a_question_say_what_they_are(cx: &mut TestAppContext) {
    let (app, dir, cx) = window("layers", cx);
    app.update_in(cx, |a, window, cx| a.open_palette(window, cx));
    draw(cx);
    let t = tree(cx);
    all_named(&t);
    let options = nodes(&t)
        .into_iter()
        .filter(|n| n.starts_with("ListBoxOption"));
    assert!(options.count() > 5);
    cx.simulate_keystrokes("escape");
    draw(cx);
    cx.update(|_, cx| {
        crate::ask::Ask::new("Delete a.txt?", "It's gone.", "Delete", |_, _| {}).show(cx)
    });
    draw(cx);
    let t = tree(cx);
    all_named(&t);
    let all = nodes(&t);
    for n in [
        "AlertDialog Delete a.txt?",
        "Button Delete",
        "Button Cancel",
    ] {
        assert!(all.iter().any(|a| a == n), "{n}: {all:#?}");
    }
    assert_eq!(focused(cx), "Delete");
    let _ = std::fs::remove_dir_all(dir);
}

/// The row a screen reader is told the arrows are on: what it says, its place and how many.
fn at_cursor(cx: &mut VisualTestContext) -> (String, u64, u64) {
    let t = tree(cx);
    let id = t["active_descendant_focus"].as_str().expect("a row");
    let a = &t["nodes"][id]["aria"];
    assert_eq!(a["selected"], true, "{a}");
    let said = a["label"].as_str().unwrap().split(',').next().unwrap();
    let number = |k: &str| a[k].as_u64().unwrap();
    (
        said.into(),
        number("position_in_set"),
        number("size_of_set"),
    )
}

#[gpui::test]
fn arrows_past_the_rows_shown_are_followed(cx: &mut TestAppContext) {
    let (app, dir, cx) = window("long", cx);
    for i in 0..300 {
        std::fs::write(dir.join(format!("c{i:03}.txt")), "x").unwrap();
    }
    let pane = app.read_with(cx, |a, _| a.active_pane());
    pane.update_in(cx, |p, _, cx| p.reload(true, cx));
    draw(cx);
    // `b`, `a.txt`, then the 300: far more than fit in the window.
    for i in 0..200 {
        cx.simulate_keystrokes("down");
        draw(cx);
        if i >= 2 {
            let name = format!("c{:03}.txt", i - 2);
            assert_eq!(at_cursor(cx), (name, i + 1, 302));
        }
    }
    // And back up, past the top of what's shown.
    for i in (150..199).rev() {
        cx.simulate_keystrokes("up");
        draw(cx);
        assert_eq!(at_cursor(cx), (format!("c{:03}.txt", i - 2), i + 1, 302));
    }
    let _ = std::fs::remove_dir_all(dir);
}

/// A heading's buttons lie over its name, which folds the section away when clicked.
#[gpui::test]
fn a_headings_button_doesnt_fold_its_section(cx: &mut TestAppContext) {
    let (_app, _dir, cx) = window("heading", cx);
    let folded = |cx: &mut VisualTestContext| {
        cx.update(|_, cx| crate::settings::prefs(cx).side_folded.contains("devices"))
    };
    let was = folded(cx);
    let over = cx.debug_bounds("head-buttons-devices").unwrap();
    let last = gpui::point(over.right() - gpui::px(13.), over.center().y);
    cx.simulate_click(last, gpui::Modifiers::default());
    draw(cx);
    assert!(
        nodes(&tree(cx))
            .iter()
            .any(|n| n.contains("Receive files from paired"))
    );
    assert_eq!(folded(cx), was);
    // Its name still does.
    let name = gpui::point(over.left() - gpui::px(20.), over.center().y);
    cx.simulate_click(name, gpui::Modifiers::default());
    assert_ne!(folded(cx), was);
}

#[gpui::test]
fn an_offer_waits_in_the_notifications_and_a_code_in_its_panel(cx: &mut TestAppContext) {
    use ferry_core::nearby::Event;
    let (app, dir, cx) = window("nearby", cx);
    let files = focused(cx);
    let has = |cx: &mut VisualTestContext, n: &str| {
        let t = tree(cx);
        all_named(&t);
        nodes(&t).iter().any(|x| x == n)
    };
    let offer = |cx: &mut VisualTestContext| {
        let (answer, heard) = std::sync::mpsc::channel();
        let ev = Event::Offer {
            from: "Two".into(),
            names: vec!["x.txt".into()],
            more: 0,
            files: 1,
            bytes: 5,
            answer,
        };
        app.update(cx, |a, cx| a.nearby_said(ev, cx));
        draw(cx);
        heard
    };
    // It's told of, and takes neither the keyboard nor an Enter typed for something else.
    let heard = offer(cx);
    assert!(has(cx, "Status Two offers “x.txt” (1 file, 5 B)."));
    assert_eq!(focused(cx), files);
    assert!(heard.try_recv().is_err());
    let to = ferry_core::platform::app_path(&dir);
    app.update(cx, |a, cx| a.take_offer(to.clone(), cx));
    let take = heard.try_recv().unwrap();
    assert_eq!(take.to, to);
    draw(cx);
    assert!(has(cx, "ProgressIndicator Receiving from Two"));
    app.update(cx, |a, cx| {
        let ev = Event::Received {
            job: take.job,
            from: "Two".into(),
            report: Default::default(),
        };
        a.nearby_said(ev, cx)
    });
    draw(cx);
    assert!(!has(cx, "ProgressIndicator Receiving from Two"));
    // Taken as it ended there: no job stays.
    let heard = offer(cx);
    app.update(cx, |a, cx| a.take_offer(to.clone(), cx));
    drop(heard);
    app.update(cx, |a, cx| a.nearby_said(Event::OfferOver, cx));
    draw(cx);
    assert!(!has(cx, "ProgressIndicator Receiving from Two"));

    // A code without the panel is a no.
    let code = || {
        let (answer, heard) = std::sync::mpsc::channel();
        let ev = Event::Pairing {
            name: "Three".into(),
            code: "012 345".into(),
            answer,
        };
        (ev, heard)
    };
    let (ev, heard) = code();
    app.update(cx, |a, cx| a.nearby_said(ev, cx));
    assert!(matches!(
        heard.try_recv(),
        Err(std::sync::mpsc::TryRecvError::Disconnected)
    ));
    app.update(cx, |a, cx| a.open_nearby(None, cx));
    draw(cx);
    assert!(has(cx, "CheckBox Receive files from paired computers"));
    let (ev, heard) = code();
    app.update(cx, |a, cx| a.nearby_said(ev, cx));
    draw(cx);
    assert!(has(cx, "Button Same number"));
    cx.simulate_keystrokes("secondary-f6");
    draw(cx);
    tab_to("Same number", cx);
    press("space", cx);
    assert_eq!(heard.try_recv(), Ok(true));
    // Closed, the files have the keyboard again.
    cx.simulate_keystrokes("secondary-f6");
    draw(cx);
    tab_to("Close", cx);
    press("space", cx);
    assert!(!has(cx, "CheckBox Receive files from paired computers"));
    assert_eq!(focused(cx), files);
    let _ = std::fs::remove_dir_all(super::nearby::dir());
    let _ = std::fs::remove_dir_all(dir);
}

/// A disk's menu offers what fsd said of that disk, and stopping asks what becomes of its files.
#[cfg(feature = "fsd")]
#[gpui::test]
fn a_disks_menu_has_ferry_service_index_it_or_stop(cx: &mut TestAppContext) {
    use ferry_core::fsd::disks::DiskIndex;
    let (app, dir, cx) = window("disk", cx);
    let disk = "/Volumes/Ferry test";
    let mut offered = |path: &str, how: DiskIndex| {
        app.update(cx, |app, cx| {
            let at = gpui::point(gpui::px(20.), gpui::px(20.));
            app.open_place_menu(at, "row".into(), "pc".into(), path.into(), cx);
            app.place_disk = Some((disk.into(), how));
        });
        draw(cx);
        let said = nodes(&tree(cx));
        assert!(said.iter().any(|n| n.ends_with("Copy path")), "{said:?}");
        let mut said = said.into_iter().filter(|n| n.contains("this disk"));
        said.next()
    };
    let ends = |said: Option<String>, with: &str| said.is_some_and(|s| s.ends_with(with));
    assert!(ends(offered(disk, DiskIndex::Out), " Index this disk"));
    assert!(ends(
        offered(disk, DiskIndex::In),
        "Stop indexing this disk…"
    ));
    assert_eq!(offered(disk, DiskIndex::Within), None);
    // Another folder's menu, opened before the answer came.
    assert_eq!(offered("/Volumes/Other", DiskIndex::Out), None);

    app.update(cx, |app, cx| app.ask_leave_disk(disk.into(), cx));
    draw(cx);
    let t = tree(cx);
    let said = nodes(&t);
    for button in ["Keep in searches", "Take out of searches"] {
        assert!(said.iter().any(|n| n.ends_with(button)), "{said:?}");
    }
    all_named(&t);
    std::fs::remove_dir_all(dir).unwrap();
}

/// The sidebar's tags are one under the other, and go off the list and back on it.
#[cfg(target_os = "macos")]
#[gpui::test]
fn the_sidebars_tags_are_a_list_to_add_to_and_take_from(cx: &mut TestAppContext) {
    let (app, dir, cx) = window("tags", cx);
    let red = "Button Find what's tagged Red";
    let has = |cx: &mut VisualTestContext, what: &str| nodes(&tree(cx)).iter().any(|n| n == what);
    assert!(has(cx, red));

    let at = gpui::point(gpui::px(20.), gpui::px(20.));
    let open = |cx: &mut VisualTestContext, of: Option<ferry_core::files::tags::Tag>| {
        app.update(cx, |app, cx| {
            app.tag_menu = Some((at, of));
            cx.notify();
        });
        draw(cx);
        let t = tree(cx);
        all_named(&t);
        nodes(&t)
    };
    let said = open(cx, Some(ferry_core::files::tags::named("Red")));
    assert!(said.iter().any(|n| n.contains("Take off this list")));
    // Finder's own keep their colours.
    assert!(!said.iter().any(|n| n.ends_with(" No colour")));
    let said = open(cx, Some(ferry_core::files::tags::named("Work")));
    assert!(said.iter().any(|n| n.ends_with(" No colour")), "{said:?}");

    cx.update(|_, cx| {
        let mut p = crate::settings::prefs(cx);
        p.side_tags_off.insert("Red".into());
        cx.set_global(p);
    });
    let said = open(cx, None);
    assert!(!said.iter().any(|n| n == red));
    assert!(said.iter().any(|n| n.ends_with(" Red")), "{said:?}");
    assert!(said.iter().any(|n| n.ends_with(" New tag…")));
    std::fs::remove_dir_all(dir).unwrap();
}

/// A section's heading stays at the top of the sidebar while what's under it scrolls, and an
/// open folder's under it; folded there, the section's heading is still in view.
#[gpui::test]
fn the_sidebars_headings_stay_at_the_top(cx: &mut TestAppContext) {
    let (app, dir, cx) = window("sticky", cx);
    for i in 0..60 {
        std::fs::create_dir_all(dir.join(format!("many/d{i:02}"))).unwrap();
    }
    let many = ferry_core::platform::app_path(&dir.join("many"));
    app.update(cx, |a, _| a.favs = vec![many.clone()]);
    app.update(cx, |a, cx| a.side_toggle("pc".into(), many.clone(), cx));
    draw(cx);
    let scroll = app.read_with(cx, |a, _| a.side_held.scroll.clone());
    let head = |cx: &mut VisualTestContext| cx.debug_bounds("side-head-favs");
    let first = head(cx).expect("Favorites");
    scroll.set_offset(gpui::point(
        gpui::px(0.),
        first.top() * -1. - gpui::px(600.),
    ));
    draw(cx);
    let there = head(cx).expect("Favorites stays");
    assert!(
        (there.top() - scroll.bounds().top()).abs() <= gpui::px(1.),
        "{there:?}"
    );
    cx.simulate_mouse_move(there.center(), None, gpui::Modifiers::none());
    let at = there.origin + gpui::point(gpui::px(30.), there.size.height / 2.);
    cx.simulate_click(at, gpui::Modifiers::none());
    draw(cx);
    let folded = cx.update(|_, cx| crate::settings::prefs(cx).side_folded);
    assert!(folded.contains("favs"), "{folded:?}");
    let now = head(cx).expect("still in view");
    assert!(now.top() >= scroll.bounds().top() && now.bottom() <= scroll.bounds().bottom());
    let _ = std::fs::remove_dir_all(&dir);
}

/// The Editor shown in any tab: its file's name and the text selected in it.
fn selected_in_editor(app: &Entity<Ferry>, cx: &mut VisualTestContext) -> (String, String) {
    app.read_with(cx, |a, cx| {
        let p = a.active_pane();
        let ed = p.read(cx).shown_editor().expect("an editor shown").read(cx);
        let text = ed.text.read(cx);
        let all = text.all_text();
        (
            ferry_core::device::basename(ed.path()).to_string(),
            all[text.selected_range()].to_string(),
        )
    })
}

/// Lets typing rest, and the search and what it opens finish.
pub(super) fn rest(cx: &mut VisualTestContext) {
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(300));
    draw(cx);
}

/// Goes on with Tab until the keyboard is in the group of fields called `name`.
fn tab_to_field(name: &str, cx: &mut VisualTestContext) {
    let n = ["Find", "Names to look in", "Names to leave out"]
        .iter()
        .position(|x| *x == name)
        .unwrap();
    for _ in 0..n {
        cx.simulate_keystrokes("tab");
        draw(cx);
    }
}

#[gpui::test]
fn find_in_folder_lists_lines_and_opens_them(cx: &mut TestAppContext) {
    let (app, dir, cx) = window("findin", cx);
    std::fs::write(
        dir.join("b/inner.txt"),
        "one needle\nsecond\nNeedle too needle\n",
    )
    .unwrap();
    std::fs::write(dir.join("c.rs"), "    let needle = 1;\n").unwrap();
    let said = |cx: &mut VisualTestContext| nodes(&tree(cx)).join("\n");
    let has = |cx: &mut VisualTestContext, what: &str| {
        let all = said(cx);
        assert!(all.contains(what), "{what}: {all}");
    };

    cx.simulate_keystrokes("alt-secondary-f");
    draw(cx);
    // A dialog over the files, which stay as they are.
    let open = |cx: &mut VisualTestContext| {
        draw(cx);
        let tabs = app.read_with(cx, |a, _| a.tabs.len());
        (tabs, cx.debug_bounds("dialog").is_some())
    };
    assert_eq!(open(cx), (1, true));
    has(cx, "Dialog Find in folder");
    cx.simulate_input("needle");
    rest(cx);
    all_named(&tree(cx));
    has(cx, "Status 3 lines in 2 files, of 3 files searched.");
    has(cx, "ListBoxOption b/inner.txt, 2 lines");
    has(cx, "ListBoxOption b/inner.txt, line 3: Needle too needle");
    has(cx, "ListBoxOption c.rs, line 1: let needle = 1;");
    has(cx, "Group Names to look in");
    has(cx, "Button Include ignored files");

    // The options have the keys of the Editor's find bar.
    cx.simulate_keystrokes("secondary-a");
    cx.simulate_input("Needle");
    rest(cx);
    has(cx, "Status 3 lines in 2 files");
    cx.simulate_keystrokes("alt-secondary-c");
    rest(cx);
    has(cx, "Status 1 line in 1 file");
    cx.simulate_keystrokes("alt-secondary-c secondary-a");
    cx.simulate_input("needl.");
    rest(cx);
    has(cx, "Status No matches in 3 files.");
    cx.simulate_keystrokes("alt-secondary-r");
    rest(cx);
    has(cx, "Status 3 lines in 2 files");
    cx.simulate_keystrokes("alt-secondary-r secondary-a");
    cx.simulate_input("needle");
    rest(cx);

    // The names to leave out take a file away.
    app.update_in(cx, |a, window, cx| {
        let v = a.find_in.as_ref().unwrap().0.clone();
        v.update(cx, |v, cx| v.focus_text(window, cx));
    });
    tab_to_field("Names to leave out", cx);
    cx.simulate_input("*.rs");
    rest(cx);
    has(cx, "Status 2 lines in 1 file, of 2 files searched.");
    assert!(!said(cx).contains("c.rs, line 1"), "{}", said(cx));

    // Down and Enter from the field: the second line found, opened with its match selected,
    // in a tab of its own, and the dialog is out of its way.
    cx.simulate_keystrokes("down");
    draw(cx);
    cx.simulate_keystrokes("enter");
    rest(cx);
    assert_eq!(
        selected_in_editor(&app, cx),
        ("inner.txt".into(), "Needle".into())
    );
    assert_eq!(open(cx), (2, false));

    // Typed in the Editor and not saved, it's searched as typed. The key again shows the same
    // results.
    cx.simulate_input("thimble");
    draw(cx);
    cx.update(|window, cx| {
        window.dispatch_action(Box::new(super::FindInFolder), cx);
    });
    assert_eq!(open(cx), (2, true));
    has(cx, "ListBoxOption b/inner.txt, line 1: one needle");
    cx.simulate_input("thimble");
    rest(cx);
    // The names to leave out are still there.
    has(cx, "Status 1 line in 1 file");
    has(cx, "ListBoxOption b/inner.txt, line 3: thimble too needle");
    cx.simulate_keystrokes("enter");
    rest(cx);
    assert_eq!(
        selected_in_editor(&app, cx),
        ("inner.txt".into(), "thimble".into())
    );
    assert_eq!(open(cx), (2, false));

    // A folder's menu opens it on that folder's project; Escape closes it.
    let inner = ferry_core::platform::app_path(&dir.join("b"));
    cx.update(|window, cx| {
        window.dispatch_action(Box::new(super::FindInDir(inner)), cx);
    });
    draw(cx);
    // Not a git project: the folder itself, with nothing found there yet.
    assert_eq!(open(cx), (2, true));
    let root = |cx: &mut VisualTestContext| {
        app.read_with(cx, |a, cx| {
            a.find_in.as_ref().unwrap().0.read(cx).root().to_string()
        })
    };
    assert_eq!(root(cx), ferry_core::platform::app_path(&dir.join("b")));
    assert!(!said(cx).contains("ListBoxOption b/inner.txt"));
    cx.simulate_keystrokes("escape");
    assert_eq!(open(cx), (2, false));

    // So do a click beside it, the tab's Close key, which leaves the tab, and a tab shown.
    let again = |cx: &mut VisualTestContext| {
        cx.update(|window, cx| window.dispatch_action(Box::new(super::FindInFolder), cx));
        assert_eq!(open(cx), (2, true));
    };
    again(cx);
    let on = cx.debug_bounds("dialog").unwrap();
    cx.simulate_click(
        on.origin + gpui::point(gpui::px(300.), gpui::px(300.)),
        Default::default(),
    );
    assert_eq!(open(cx), (2, true));
    cx.simulate_click(
        gpui::point(gpui::px(8.), gpui::px(400.)),
        Default::default(),
    );
    assert_eq!(open(cx), (2, false));
    again(cx);
    cx.simulate_keystrokes("secondary-w");
    assert_eq!(open(cx), (2, false));
    again(cx);
    app.update_in(cx, |a, window, cx| a.show_tab(0, window, cx));
    assert_eq!(open(cx), (2, false));
    let _ = std::fs::remove_dir_all(dir);
}

#[gpui::test]
fn what_takes_space_is_a_dialog_over_the_files(cx: &mut TestAppContext) {
    let (app, dir, cx) = window("spacedialog", cx);
    std::fs::write(dir.join("b/big.bin"), vec![0; 40_000]).unwrap();
    let open = |cx: &mut VisualTestContext| {
        cx.update(|window, cx| window.dispatch_action(Box::new(super::ShowSpace), cx));
        rest(cx);
        assert!(cx.debug_bounds("dialog").is_some());
    };
    open(cx);
    let t = tree(cx);
    all_named(&t);
    assert!(nodes(&t).iter().any(|n| n == "Dialog What takes space"));
    // Tab stays in it, and Escape gives the keyboard back to the files.
    for _ in 0..12 {
        cx.simulate_keystrokes("tab");
        draw(cx);
        let inside = cx.update(|window, _| {
            let all = window.context_stack();
            all.iter().any(|c| c.contains("OverSpace"))
        });
        assert!(inside);
    }
    cx.simulate_keystrokes("escape");
    draw(cx);
    cx.simulate_keystrokes("escape");
    draw(cx);
    assert!(cx.debug_bounds("dialog").is_none());
    app.update_in(cx, |a, window, cx| {
        let files = gpui::Focusable::focus_handle(a.active_pane().read(cx), cx);
        assert!(files.is_focused(window));
    });
    // An item shown is picked in the pane behind it.
    open(cx);
    let v = app.read_with(cx, |a, _| a.space.as_ref().unwrap().0.clone());
    let path = ferry_core::platform::app_path(&dir.join("b/big.bin"));
    v.update(cx, |_, cx| cx.emit(crate::space::SpaceEvent::Show(path)));
    rest(cx);
    assert!(cx.debug_bounds("dialog").is_none());
    let at = app.read_with(cx, |a, cx| a.active_pane().read(cx).path.clone());
    assert_eq!(at, ferry_core::platform::app_path(&dir.join("b")));
    let _ = std::fs::remove_dir_all(dir);
}

#[gpui::test]
fn find_in_folder_looks_in_documents_when_asked(cx: &mut TestAppContext) {
    let (app, dir, cx) = window("findindocs", cx);
    std::fs::write(dir.join("b/inner.txt"), "one needle\n").unwrap();
    std::fs::write(dir.join("book.epub"), crate::epub_peek::find_tests::book()).unwrap();
    let said = |cx: &mut VisualTestContext| nodes(&tree(cx)).join("\n");
    let has = |cx: &mut VisualTestContext, what: &str| {
        let all = said(cx);
        assert!(all.contains(what), "{what}: {all}");
    };
    let press = |cx: &mut VisualTestContext, id: &'static str| {
        let at = cx.debug_bounds(id).expect(id).center();
        cx.simulate_click(at, gpui::Modifiers::none());
        rest(cx);
    };
    cx.simulate_keystrokes("alt-secondary-f");
    draw(cx);
    cx.simulate_input("needle");
    rest(cx);
    has(cx, "Status 1 line in 1 file");
    assert!(!said(cx).contains("book.epub, "), "{}", said(cx));

    press(cx, "findin-documents");
    all_named(&tree(cx));
    has(cx, "Status 2 lines in 2 files");
    has(cx, "ListBoxOption book.epub, chapter 2");
    has(cx, "Here is the needle.");

    // Replace leaves it out, and says so.
    press(cx, "findin-replace");
    all_named(&tree(cx));
    has(cx, "Documents are only searched, not changed.");
    let all = said(cx);
    assert!(all.contains("Replace in b/inner.txt"), "{all}");
    assert!(!all.contains("Replace in book.epub"), "{all}");

    // It opens in the preview, at the match.
    let v = app.read_with(cx, |a, _| a.find_in.as_ref().unwrap().0.clone());
    v.update_in(cx, |v, window, cx| v.focus_text(window, cx));
    cx.simulate_keystrokes("down down");
    draw(cx);
    cx.simulate_keystrokes("enter");
    rest(cx);
    rest(cx);
    let place = app.read_with(cx, |a, cx| {
        let p = a.active_pane().read(cx);
        let book = p.preview().read(cx).shown_book().expect("the book shown");
        crate::epub_peek::find_tests::place(book.read(cx))
    });
    assert_eq!((place.0, place.2), (Some(1), Some(0)));
    assert!(place.1 > 0, "scrolled to the match: {place:?}");
    let _ = std::fs::remove_dir_all(dir);
}

/// The text in the Editor tab that has `name` open, and whether it's saved.
fn open_text(app: &Entity<Ferry>, name: &str, cx: &mut VisualTestContext) -> (String, bool) {
    app.read_with(cx, |a, cx| {
        for p in a.every() {
            for ed in p.read(cx).editors() {
                let e = ed.read(cx);
                if e.path().ends_with(name) {
                    return (e.text.read(cx).saved_text(), !e.is_dirty(cx));
                }
            }
        }
        panic!("{name} isn't open");
    })
}

#[gpui::test]
fn find_in_folder_replaces_and_takes_it_back(cx: &mut TestAppContext) {
    let (app, dir, cx) = window("replacein", cx);
    let inner = "one needle\r\nsecond\r\nNeedle too needle";
    std::fs::write(dir.join("b/inner.txt"), inner).unwrap();
    std::fs::write(dir.join("clean.rs"), "let needle = 1;\n").unwrap();
    std::fs::write(dir.join("dirty.rs"), "// top\nlet needle = 2;\n").unwrap();
    let read = |name: &str| std::fs::read_to_string(dir.join(name)).unwrap();
    let said = |cx: &mut VisualTestContext| nodes(&tree(cx)).join("\n");
    let has = |cx: &mut VisualTestContext, what: &str| {
        let all = said(cx);
        assert!(all.contains(what), "{what}: {all}");
    };
    // Two files open in the Editor, one with a change not saved.
    for name in ["clean.rs", "dirty.rs"] {
        let path = ferry_core::platform::app_path(&dir.join(name));
        app.update_in(cx, |a, window, cx| {
            let p = a.add_tab(cx);
            p.update(cx, |p, cx| p.edit_file(path.clone(), cx));
            p.update(cx, |p, cx| p.focus(window, cx));
        });
        draw(cx);
    }
    cx.simulate_input("x");
    draw(cx);
    assert!(!open_text(&app, "dirty.rs", cx).1);

    // In the Editor the key is its own replace.
    cx.update(|window, cx| window.dispatch_action(Box::new(super::FindInFolder), cx));
    draw(cx);
    cx.simulate_input("needle");
    rest(cx);
    has(cx, "Status 4 lines in 3 files, of 4 files searched.");
    let at = cx.debug_bounds("findin-replace").unwrap().center();
    cx.simulate_click(at, gpui::Modifiers::none());
    draw(cx);
    cx.simulate_input("pin");
    draw(cx);
    all_named(&tree(cx));
    has(cx, "ListBoxOption b/inner.txt, line 3 becomes: pin too pin");
    has(cx, "ListBoxOption dirty.rs, line 2 becomes: let pin = 2;");
    // Preserve case: what's put in takes each match's.
    cx.simulate_keystrokes("alt-secondary-p");
    draw(cx);
    has(cx, "ListBoxOption b/inner.txt, line 3 becomes: Pin too pin");
    cx.simulate_keystrokes("alt-secondary-p");
    draw(cx);
    has(cx, "ListBoxOption b/inner.txt, line 3 becomes: pin too pin");

    let view = app.read_with(cx, |a, _| a.find_in.as_ref().unwrap().0.clone());
    let plan = |cx: &mut VisualTestContext| {
        view.read_with(cx, |v, cx| {
            let p = v.plan(cx).expect("something to replace");
            (p.matches, p.unticked, p.files.len())
        })
    };
    assert_eq!(plan(cx), (5, 0, 3));
    // The first line listed is unticked.
    let at = cx.debug_bounds("found-tick-1").unwrap().center();
    cx.simulate_click(at, gpui::Modifiers::none());
    draw(cx);
    has(cx, "becomes: Left as it is");
    let (matches, unticked, files) = plan(cx);
    assert_eq!(unticked, 1);
    // And ticked again.
    let at = cx.debug_bounds("found-tick-1").unwrap().center();
    cx.simulate_click(at, gpui::Modifiers::none());
    draw(cx);
    assert_eq!(plan(cx), (5, 0, 3));
    assert!(matches < 5 && files <= 3);

    // A file's box takes all its lines, and gives them all back.
    let at = cx.debug_bounds("found-tick-0").unwrap().center();
    cx.simulate_click(at, gpui::Modifiers::none());
    draw(cx);
    assert_eq!(plan(cx).2, 2);
    cx.simulate_click(at, gpui::Modifiers::none());
    draw(cx);
    assert_eq!(plan(cx), (5, 0, 3));

    // Space ticks and unticks the line picked in the list.
    cx.simulate_keystrokes("down down space");
    draw(cx);
    assert_eq!(plan(cx).1, 1);
    cx.simulate_keystrokes("space");
    draw(cx);
    assert_eq!(plan(cx), (5, 0, 3));

    // The button asks, and nothing is written before the answer.
    let at = cx
        .debug_bounds("word-Replace 5 matches in 3 files…")
        .unwrap()
        .center();
    cx.simulate_click(at, gpui::Modifiers::none());
    draw(cx);
    let asked = cx.update(|_, cx| crate::ask::asked(cx));
    assert_eq!(asked.as_deref(), Some("Replace 5 matches in 3 files?"));
    assert_eq!(read("b/inner.txt"), inner);
    cx.update(crate::ask::say_yes);
    // While it writes, another isn't started.
    app.update(cx, |a, cx| {
        assert!(a.replacing);
        a.ask_replace(&view, cx);
    });
    // Nor is the window closed.
    assert!(!app.update_in(cx, |a, window, cx| a.may_close(window, cx)));
    assert_eq!(cx.update(|_, cx| crate::ask::asked(cx)), None);
    rest(cx);
    assert!(!app.read_with(cx, |a, _| a.replacing));

    assert_eq!(read("b/inner.txt"), "one pin\r\nsecond\r\npin too pin");
    assert_eq!(read("clean.rs"), "let pin = 1;\n");
    assert_eq!(
        open_text(&app, "clean.rs", cx),
        ("let pin = 1;\n".into(), true)
    );
    // The one with a change not saved is changed in its tab, not on the disk.
    assert_eq!(read("dirty.rs"), "// top\nlet needle = 2;\n");
    let (text, saved) = open_text(&app, "dirty.rs", cx);
    assert!(
        text.contains("pin") && !text.contains("needle") && !saved,
        "{text}"
    );

    // ⌘Z right after takes it back, and ⇧⌘Z does it again.
    cx.simulate_keystrokes("secondary-z");
    rest(cx);
    assert_eq!(read("b/inner.txt"), inner);
    let (back, saved) = open_text(&app, "dirty.rs", cx);
    assert!(back.contains("needle") && !back.contains("pin") && !saved);
    cx.simulate_keystrokes("shift-secondary-z");
    rest(cx);
    assert_eq!(open_text(&app, "dirty.rs", cx), (text.clone(), false));
    assert_eq!(read("dirty.rs"), "// top\nlet needle = 2;\n");
    assert_eq!(read("clean.rs"), "let pin = 1;\n");
    assert_eq!(
        open_text(&app, "clean.rs", cx),
        ("let pin = 1;\n".into(), true)
    );

    // Taken back after the results are closed: the files, and the clean tab.
    let backups: Vec<String> = app.read_with(cx, |a, _| {
        let step = a.undos.last().expect("no undo");
        let Some(ferry_core::undo::Undo::Replaced { items }) = &step.act else {
            panic!("no undo of the files");
        };
        assert_eq!(step.what, "Replaced “needle” in 3 files");
        assert_eq!(step.tabs.len(), 1);
        items.iter().map(|i| i.backup.clone()).collect()
    });
    assert_eq!(backups.len(), 2);
    app.update_in(cx, |a, window, cx| a.close_dialog(window, cx));
    draw(cx);
    // One edited meanwhile stays, and is kept to be tried again.
    std::fs::write(dir.join("b/inner.txt"), "mine").unwrap();
    cx.update(|window, cx| window.dispatch_action(Box::new(super::UndoLast), cx));
    rest(cx);
    assert_eq!(read("b/inner.txt"), "mine");
    assert_eq!(open_text(&app, "dirty.rs", cx), (back, false));
    app.read_with(cx, |a, _| {
        assert_eq!(a.past().0, ["Replaced “needle” in 3 files (what was left)"]);
        assert_eq!(a.redos.len(), 1);
    });
    std::fs::write(dir.join("b/inner.txt"), "one pin\r\nsecond\r\npin too pin").unwrap();
    app.update(cx, |a, cx| a.undo_at(0, cx));
    rest(cx);
    assert_eq!(read("b/inner.txt"), inner);
    assert!(app.read_with(cx, |a, _| a.undos.is_empty()));
    assert_eq!(read("clean.rs"), "let needle = 1;\n");
    assert_eq!(
        open_text(&app, "clean.rs", cx),
        ("let needle = 1;\n".into(), true)
    );
    for b in backups {
        let _ = std::fs::remove_file(b);
    }
    let _ = std::fs::remove_dir_all(dir);
}

/// fsd's code index as these tests have it: in memory, noting what was asked of it.
#[cfg(feature = "fsd")]
#[derive(Default)]
struct Index {
    folders: std::sync::Mutex<Vec<fs_protocol::code::CodeFolder>>,
    said: std::sync::Mutex<Vec<String>>,
    listed: std::sync::atomic::AtomicUsize,
    /// None: there's no fsd to ask.
    off: bool,
    /// The folders asked about are in no watch path.
    unwatched: bool,
    /// Adding a folder fails.
    refuses: std::sync::atomic::AtomicBool,
    /// How long a search takes.
    slow: std::time::Duration,
}

#[cfg(feature = "fsd")]
impl Index {
    fn covering(&self, dir: &str) -> Option<fs_protocol::code::CodeFolder> {
        let folders = self.folders.lock().unwrap();
        let mut over = folders
            .iter()
            .filter(|f| std::path::Path::new(dir).starts_with(&f.path));
        over.next().cloned()
    }

    fn said(&self) -> Vec<String> {
        std::mem::take(&mut self.said.lock().unwrap())
    }

    fn set(self: &std::sync::Arc<Self>, cx: &mut VisualTestContext) {
        let api = self.clone();
        cx.update(|_, cx| cx.set_global(crate::code_index::Seam(api)));
    }
}

#[cfg(feature = "fsd")]
fn code_folder(path: &str, state: fs_protocol::code::CodeState) -> fs_protocol::code::CodeFolder {
    fs_protocol::code::CodeFolder {
        path: path.to_string(),
        state,
        files: 3,
        bytes: 3000,
        disk_bytes: 1024,
    }
}

#[cfg(feature = "fsd")]
impl crate::code_index::Api for Index {
    fn of(&self, dir: &str) -> Option<ferry_core::fsd::code::CodeOf> {
        let folder = self.covering(dir);
        (!self.off).then(|| ferry_core::fsd::code::CodeOf {
            own: folder.as_ref().is_some_and(|f| f.path == dir),
            folder,
            watched: !self.unwatched,
        })
    }

    fn folders(&self) -> Result<Option<Vec<fs_protocol::code::CodeFolder>>, String> {
        self.listed
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Ok((!self.off).then(|| self.folders.lock().unwrap().clone()))
    }

    fn add(&self, dir: &str, watch: bool) -> Result<Vec<fs_protocol::code::CodeFolder>, String> {
        self.said.lock().unwrap().push(format!("add {dir} {watch}"));
        if self.refuses.load(std::sync::atomic::Ordering::Relaxed) {
            return Err("Not now.".into());
        }
        let mut folders = self.folders.lock().unwrap();
        folders.push(code_folder(dir, fs_protocol::code::CodeState::Reading));
        Ok(folders.clone())
    }

    fn remove(&self, dir: &str) -> Result<Vec<fs_protocol::code::CodeFolder>, String> {
        self.said.lock().unwrap().push(format!("remove {dir}"));
        let mut folders = self.folders.lock().unwrap();
        folders.retain(|f| f.path != dir);
        Ok(folders.clone())
    }

    fn search(
        &self,
        root: &str,
        options: ferry_core::walk::Options,
        unsaved: &std::collections::HashMap<String, ferry_core::find_in::Unsaved>,
        query: &ferry_core::find_in::Query,
        stop: &std::sync::atomic::AtomicBool,
        emit: &(dyn Fn(ferry_core::find_in::Found) + Sync),
    ) -> Result<ferry_core::find_in::Done, String> {
        use ferry_core::find_in::{self, How};
        std::thread::sleep(self.slow);
        let mut done = find_in::in_folder(root, options, unsaved, query, stop, emit)?;
        done.how = match self.covering(root) {
            Some(_) => How::Indexed,
            None => How::Read(fs_protocol::code::CodeState::NotIndexed),
        };
        Ok(done)
    }
}

#[cfg(feature = "fsd")]
fn said_all(cx: &mut VisualTestContext) -> String {
    nodes(&tree(cx)).join("\n")
}

/// Clicks what `word_button` drew with `words`.
#[cfg(feature = "fsd")]
fn click_word(words: &'static str, cx: &mut VisualTestContext) {
    let at = cx.debug_bounds(words).unwrap_or_else(|| panic!("{words}"));
    cx.simulate_click(at.center(), gpui::Modifiers::none());
    draw(cx);
}

/// A git project opened in the Editor is offered once, and what's answered is remembered.
#[cfg(feature = "fsd")]
#[gpui::test]
fn a_git_project_in_the_editor_is_offered_to_the_index_once(cx: &mut TestAppContext) {
    let (app, dir, cx) = window("offer", cx);
    let index = std::sync::Arc::new(Index {
        unwatched: true,
        ..Default::default()
    });
    index.set(cx);
    let project = |name: &str| {
        let at = dir.join(name);
        std::fs::create_dir_all(at.join(".git")).unwrap();
        std::fs::write(at.join("main.rs"), "fn main() {}\n").unwrap();
        ferry_core::platform::app_path(&at)
    };
    let (one, two, three) = (project("one"), project("two"), project("three"));
    let open = |root: &str, cx: &mut VisualTestContext| {
        app.update_in(cx, |a, _, cx| {
            let p = a.add_tab(cx);
            p.update(cx, |p, cx| p.edit_file(format!("{root}/main.rs"), cx));
        });
        draw(cx);
        draw(cx);
    };
    let asks = |name: &str| {
        format!(
            "Status Index the code in {name}, so searches in it are faster? Ferry Service will \
             watch the folder too."
        )
    };
    let prefs = |cx: &mut VisualTestContext| cx.update(|_, cx| crate::settings::prefs(cx));

    // A folder that's no project isn't asked about, nor one only listed.
    open(&ferry_core::platform::app_path(&dir), cx);
    assert!(!said_all(cx).contains("Index the code"), "{}", said_all(cx));
    app.update_in(cx, |a, window, cx| {
        a.go("pc".into(), one.clone(), window, cx)
    });
    draw(cx);

    open(&one, cx);
    let said = said_all(cx);
    assert!(said.contains(&asks("one")), "{said}");
    all_named(&tree(cx));
    // Opened again: still one offer.
    open(&one, cx);
    assert_eq!(said_all(cx).matches(&asks("one")).count(), 1);
    assert!(index.said().is_empty());

    click_word("word-Not now", cx);
    assert!(!said_all(cx).contains(&asks("one")));
    assert!(prefs(cx).code_asked.contains(&one));
    open(&one, cx);
    assert!(!said_all(cx).contains(&asks("one")));

    // One that couldn't be added isn't taken as answered.
    let failing = project("failing");
    let refuse = |on| {
        index
            .refuses
            .store(on, std::sync::atomic::Ordering::Relaxed)
    };
    refuse(true);
    open(&failing, cx);
    click_word("word-Index", cx);
    assert_eq!(index.said(), [format!("add {failing} true")]);
    assert!(!prefs(cx).code_asked.contains(&failing));
    refuse(false);

    open(&two, cx);
    click_word("word-Index", cx);
    assert_eq!(index.said(), [format!("add {two} true")]);
    assert!(prefs(cx).code_asked.contains(&two));

    open(&three, cx);
    click_word("word-Never ask", cx);
    assert!(!prefs(cx).code_ask);
    assert!(!said_all(cx).contains("Index the code"));
    open(&project("four"), cx);
    assert!(!said_all(cx).contains("Index the code"));
    assert!(index.said().is_empty());
    std::fs::remove_dir_all(dir).unwrap();
}

/// A folder's menu has it indexed or stops that, and says nothing without an fsd for it.
#[cfg(feature = "fsd")]
#[gpui::test]
fn a_folders_menu_has_its_code_indexed_or_stops(cx: &mut TestAppContext) {
    let (app, dir, cx) = window("codemenu", cx);
    let index = std::sync::Arc::new(Index {
        unwatched: true,
        ..Default::default()
    });
    index.set(cx);
    let root = ferry_core::platform::app_path(&dir);
    let offered = |cx: &mut VisualTestContext| {
        app.update(cx, |a, cx| {
            let at = gpui::point(gpui::px(400.), gpui::px(300.));
            a.active_pane()
                .update(cx, |p, cx| p.open_menu(at, false, cx));
        });
        draw(cx);
        let said = nodes(&tree(cx));
        assert!(said.iter().any(|n| n.ends_with("New folder…")), "{said:?}");
        let mut code = said
            .into_iter()
            .filter(|n| n.ends_with("code in this folder") || n.ends_with("indexing code…"));
        let code = code.next();
        cx.simulate_keystrokes("escape");
        draw(cx);
        code
    };
    let ends = |said: Option<String>, with: &str| said.is_some_and(|s| s.ends_with(with));
    assert!(ends(offered(cx), " Index code in this folder"));

    cx.update(|window, cx| window.dispatch_action(Box::new(super::IndexCode(root.clone())), cx));
    draw(cx);
    // It's in no watch path: asked before anything changes.
    let asked = cx.update(|_, cx| crate::ask::asked(cx));
    let name = crate::code_index::name(&root);
    assert_eq!(asked, Some(format!("Index the code in {name}?")));
    assert!(index.said().is_empty());
    cx.update(crate::ask::say_yes);
    draw(cx);
    assert_eq!(index.said(), [format!("add {root} true")]);
    assert!(ends(offered(cx), "Stop indexing code…"));

    let stop = Box::new(super::StopIndexingCode(root.clone()));
    cx.update(|window, cx| window.dispatch_action(stop, cx));
    draw(cx);
    let asked = cx.update(|_, cx| crate::ask::asked(cx));
    assert_eq!(asked, Some(format!("Stop indexing the code in {name}?")));
    assert!(index.said().is_empty());
    cx.update(crate::ask::say_yes);
    draw(cx);
    assert_eq!(index.said(), [format!("remove {root}")]);
    assert!(cx.update(|_, cx| crate::settings::prefs(cx).code_asked.contains(&root)));

    // Inside a code folder further up: nothing to do there.
    let above = ferry_core::platform::app_path(dir.parent().unwrap());
    let ready = fs_protocol::code::CodeState::Ready;
    index
        .folders
        .lock()
        .unwrap()
        .push(code_folder(&above, ready));
    assert_eq!(offered(cx), None);
    std::sync::Arc::new(Index {
        off: true,
        ..Default::default()
    })
    .set(cx);
    assert_eq!(offered(cx), None);
    std::fs::remove_dir_all(dir).unwrap();
}

#[cfg(feature = "fsd")]
fn find_view(
    app: &Entity<Ferry>,
    cx: &mut VisualTestContext,
) -> Entity<crate::find_in::FindInView> {
    app.read_with(cx, |a, _| a.find_in.as_ref().unwrap().0.clone())
}

/// A slow search says it read the files and offers to have the folder indexed.
#[cfg(feature = "fsd")]
#[gpui::test]
fn a_slow_find_in_folder_offers_to_index(cx: &mut TestAppContext) {
    let (app, dir, cx) = window("codefind", cx);
    std::fs::write(dir.join("b/inner.txt"), "one needle\n").unwrap();
    let index = std::sync::Arc::new(Index {
        slow: std::time::Duration::from_millis(1100),
        ..Default::default()
    });
    index.set(cx);
    cx.update(|window, cx| window.dispatch_action(Box::new(super::FindInFolder), cx));
    draw(cx);
    cx.simulate_input("needle");
    rest(cx);
    draw(cx);
    let said = said_all(cx);
    assert!(
        said.contains("Status 1 line in 1 file, of 2 files searched."),
        "{said}"
    );
    assert!(said.contains("Status Reading files"), "{said}");
    all_named(&tree(cx));
    click_word("word-Index this folder", cx);
    let root = ferry_core::platform::app_path(&dir);
    assert_eq!(index.said(), [format!("add {root} false")]);
    assert!(!said_all(cx).contains("Index this folder"));

    // Searched again, the index answers.
    let view = find_view(&app, cx);
    view.update(cx, |v, cx| v.again(cx));
    draw(cx);
    let said = said_all(cx);
    assert!(said.contains("Status Indexed"), "{said}");
    assert!(said.contains("Status 1 line in 1 file."), "{said}");
    assert!(!said.contains("Index this folder"), "{said}");
    std::fs::remove_dir_all(dir).unwrap();
}

/// Settings lists the code folders, asks again only while one is read and the page is shown,
/// and shows nothing of them without an fsd that has them.
#[cfg(feature = "fsd")]
#[gpui::test]
fn settings_lists_the_code_folders(cx: &mut TestAppContext) {
    use fs_protocol::code::CodeState;
    use std::sync::atomic::Ordering;
    let (app, dir, cx) = window("codeset", cx);
    let root = ferry_core::platform::app_path(&dir);
    let index = std::sync::Arc::new(Index::default());
    index
        .folders
        .lock()
        .unwrap()
        .push(code_folder(&root, CodeState::Reading));
    index.set(cx);
    app.update_in(cx, |a, window, cx| a.open_settings(window, cx));
    draw(cx);
    let view = app.read_with(cx, |a, _| a.settings.as_ref().unwrap().0.clone());
    view.update(cx, |v, cx| {
        v.search_for_test(cx);
        cx.notify();
    });
    draw(cx);
    let shown = ferry_core::platform::shown(&root);
    let row = |state: &str| format!("Group {shown}: 3 files, 1.0 KB on disk, {state}");
    let said = said_all(cx);
    assert!(said.contains(&row("Reading files…")), "{said}");
    assert!(said.contains("CheckBox Ask to index git projects when they open"));
    all_named(&tree(cx));

    index.folders.lock().unwrap()[0].state = CodeState::Ready;
    let later = |cx: &mut VisualTestContext| {
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(3));
        draw(cx);
    };
    later(cx);
    assert!(said_all(cx).contains(&row("Ready")), "{}", said_all(cx));
    // Ready: nothing more to ask for.
    let asked = index.listed.load(Ordering::Relaxed);
    later(cx);
    assert_eq!(index.listed.load(Ordering::Relaxed), asked);

    // Another page shown: nothing more is asked, though a folder is being read.
    index.folders.lock().unwrap()[0].state = CodeState::Reading;
    view.update(cx, |v, cx| v.search_for_test(cx));
    draw(cx);
    view.update_in(cx, |v, window, cx| {
        v.show_tab(crate::settings::Tab::Files, window, cx)
    });
    draw(cx);
    later(cx);
    let asked = index.listed.load(Ordering::Relaxed);
    later(cx);
    later(cx);
    assert_eq!(index.listed.load(Ordering::Relaxed), asked);

    std::sync::Arc::new(Index {
        off: true,
        ..Default::default()
    })
    .set(cx);
    view.update(cx, |v, cx| v.search_for_test(cx));
    draw(cx);
    assert!(!said_all(cx).contains("Code folders"), "{}", said_all(cx));
    assert!(
        !said_all(cx).contains("Ask to index git"),
        "{}",
        said_all(cx)
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[gpui::test]
fn each_layout_puts_the_tabs_in_their_place_and_works(cx: &mut TestAppContext) {
    use crate::settings::{Layout, Prefs};
    let (app, dir, cx) = window("layouts", cx);
    app.update_in(cx, |a, window, cx| {
        a.open_tab(None, window, cx);
        a.show_tab(0, window, cx);
        a.toggle_split(window, cx);
    });
    let count = |cx: &mut VisualTestContext| {
        app.read_with(cx, |a, _| a.tabs.iter().map(|t| t.count()).sum::<usize>())
    };
    assert_eq!(count(cx), 3);
    for l in Layout::ALL {
        cx.update(|window, cx| {
            cx.global_mut::<Prefs>().layout = l;
            window.refresh();
        });
        draw(cx);
        all_named(&tree(cx));
        let at = |name: &'static str, cx: &mut VisualTestContext| cx.debug_bounds(name).unwrap();
        for paper in ["paper-0", "paper-1"] {
            let (tabs, paper) = (at("tabs", cx), at(paper, cx));
            assert!(
                paper.size.width > gpui::px(180.) && paper.size.height > gpui::px(500.),
                "{l:?}: {paper:?}"
            );
            match l {
                Layout::Tiles | Layout::Studio => assert!(tabs.bottom() <= paper.top(), "{l:?}"),
                Layout::Rail => assert!(tabs.right() <= paper.left(), "{l:?}"),
                Layout::Dock => assert!(tabs.top() >= paper.bottom(), "{l:?}"),
            }
        }
        // Only the one surface reaches the window's edges, with nothing but a line between.
        let (first, last) = (at("paper-0", cx), at("paper-1", cx));
        let flush = last.right() == gpui::px(1200.) && last.bottom() == gpui::px(800.);
        assert_eq!(flush, l == Layout::Studio, "{last:?}");
        if flush {
            assert_eq!(last.left() - first.right(), gpui::px(1.));
        }

        // A click shows a tab, and one dragged goes after the one it's dropped on.
        let (one, two) = (at("tab-0", cx), at("tab-1", cx));
        assert_eq!(one.left() == two.left(), l == Layout::Rail, "{l:?}");
        let ids = |cx: &mut VisualTestContext| {
            app.read_with(cx, |a, _| {
                a.tabs
                    .iter()
                    .map(|t| t.files.entity_id())
                    .collect::<Vec<_>>()
            })
        };
        cx.simulate_click(two.center(), Default::default());
        draw(cx);
        assert_eq!(app.read_with(cx, |a, _| a.tab_on), 1, "{l:?}");
        cx.simulate_click(one.center(), Default::default());
        draw(cx);
        assert_eq!(app.read_with(cx, |a, _| a.tab_on), 0, "{l:?}");
        let was = ids(cx);
        drag(one.center(), two.center(), cx);
        assert_eq!(ids(cx), [was[1], was[0]], "{l:?}");
        assert_eq!(count(cx), 3);
        let split = app.read_with(cx, |a, _| a.tabs.iter().position(|t| t.count() > 1));
        app.update_in(cx, |a, window, cx| {
            a.show_tab(split.unwrap(), window, cx);
            a.move_tab(a.tab_on, 0, cx);
        });
    }

    // The list is made wider by its edge, taking the room from the panes.
    cx.update(|window, cx| {
        cx.global_mut::<Prefs>().layout = Layout::Rail;
        window.refresh();
    });
    draw(cx);
    let (first, second) = (
        cx.debug_bounds("tabs").unwrap(),
        cx.debug_bounds("paper-0").unwrap(),
    );
    let edge = gpui::point(second.left() - gpui::px(2.), gpui::px(500.));
    drag(edge, edge + gpui::point(gpui::px(30.), gpui::px(0.)), cx);
    let now = cx.debug_bounds("tabs").unwrap();
    assert_eq!(now.left(), first.left());
    assert!(now.right() > first.right());
    let moved = cx.debug_bounds("paper-0").unwrap().left() - second.left();
    assert!((f32::from(moved) - 30.).abs() < 4., "{moved:?}");
    std::fs::remove_dir_all(dir).unwrap();
}

pub(super) fn drag(
    from: gpui::Point<gpui::Pixels>,
    to: gpui::Point<gpui::Pixels>,
    cx: &mut VisualTestContext,
) {
    let left = gpui::MouseButton::Left;
    cx.simulate_mouse_down(from, left, Default::default());
    for i in 1..=4 {
        cx.simulate_mouse_move(
            from + (to - from) * (i as f32 / 4.),
            left,
            Default::default(),
        );
        draw(cx);
    }
    cx.simulate_mouse_up(to, left, Default::default());
    draw(cx);
}

#[gpui::test]
fn tabs_in_the_title_bar_keep_clear_of_its_buttons(cx: &mut TestAppContext) {
    use crate::settings::{Layout, Prefs};
    use gpui::px;
    let (app, dir, cx) = window("title", cx);
    let show = |l: Layout, title: bool, side: bool, cx: &mut VisualTestContext| {
        app.update(cx, |a, _| (a.title_tabs, a.sidebar_on) = (title, side));
        cx.update(|window, cx| {
            cx.global_mut::<Prefs>().layout = l;
            window.refresh();
        });
        draw(cx);
    };
    let press = |at: gpui::Point<gpui::Pixels>, cx: &mut VisualTestContext| {
        cx.simulate_mouse_down(at, gpui::MouseButton::Left, Default::default());
        let moves = app.read_with(cx, |a, _| a.gripped);
        cx.simulate_mouse_up(at, gpui::MouseButton::Left, Default::default());
        moves
    };
    for l in Layout::ALL {
        // The system's own title bar: nothing is kept free, and nothing moves the window.
        show(l, false, true, cx);
        assert!(cx.debug_bounds("top-activity").is_none());
        let end = cx.debug_bounds("tabs-end").unwrap().center();
        assert!(!press(end, cx), "{l:?}");
        let plain = cx.debug_bounds("paper-0").unwrap();

        for side in [true, false] {
            show(l, true, side, cx);
            // What's under the buttons, which end at 72: a strip that moves the window, or
            // nothing.
            let top = cx.debug_bounds("top-activity").unwrap();
            assert!(press(top.center(), cx), "{l:?}");
            let (paper, tab) = (
                cx.debug_bounds("paper-0").unwrap(),
                cx.debug_bounds("tab-0").unwrap(),
            );
            assert_eq!(paper.top(), top.bottom(), "{l:?}");
            let over = matches!(l, Layout::Tiles | Layout::Studio);
            if over {
                // The tabs are up there with them, where they were, so no room is taken.
                assert_eq!(paper.top(), plain.top(), "{l:?}");
                assert!(tab.left() >= px(80.), "{l:?}: {tab:?}");
                assert!(!press(tab.center(), cx), "a tab is pressed, not the window");
                let end = cx.debug_bounds("tabs-end").unwrap().center();
                assert!(press(end, cx), "{l:?}");
            } else {
                assert!(tab.top() >= top.bottom(), "{l:?}: {tab:?}");
                let strip = cx.debug_bounds("top-panes").unwrap();
                assert!(press(strip.center(), cx), "{l:?}");
            }
        }
        // Full screen has no buttons to keep clear of.
        cx.update(|window, _| window.toggle_fullscreen());
        draw(cx);
        assert!(cx.debug_bounds("top-activity").is_none(), "{l:?}");
        cx.update(|window, _| window.toggle_fullscreen());
    }
    // A panel has no tabs over it.
    show(Layout::Tiles, true, false, cx);
    app.update(cx, |a, cx| a.open_scripts(cx));
    draw(cx);
    assert!(cx.debug_bounds("top-panes").is_some());
    std::fs::remove_dir_all(dir).unwrap();
}
