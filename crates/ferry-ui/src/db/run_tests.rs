//! Running SQL from the keyboard, and dragging the view's parts, on GPUI's test platform.

use super::*;
use crate::editor::Editor;
use crate::file_editor::{FileEditor, FileEvent};
use gpui::{point, size, Modifiers, MouseButton, Pixels, Point, TestAppContext, VisualTestContext};

/// A view with `sql` open as its script, the keyboard in it.
fn view<'a>(
    sql: &str,
    cx: &'a mut TestAppContext,
) -> (Entity<DbView>, Entity<Editor>, &'a mut VisualTestContext) {
    cx.update(|cx| {
        cx.set_global(crate::theme::Theme::new(
            gpui::WindowAppearance::Light,
            Default::default(),
        ));
        cx.set_global(crate::settings::Prefs::default());
        crate::editor::bind_keys(cx);
        crate::text_field::bind_keys(cx);
        bind_keys(cx);
    });
    let mac = Arc::new(Device::new(Box::new(ferry_core::local::Local)));
    let (view, cx) = cx
        .add_window_view(|_, cx| DbView::blank(mac.clone(), mac.clone(), "/t.db".into(), None, cx));
    cx.simulate_resize(size(px(800.), px(600.)));
    let ed = cx.update(|_, cx| {
        cx.new(|cx| FileEditor::new(mac, "/t.sql".into(), sql.into(), String::new(), cx))
    });
    let text = ed.read_with(cx, |e, _| e.text.clone());
    view.update(cx, |v, cx| {
        v.script = Some(scripts::Script {
            path: "/t.sql".into(),
            ed: ed.clone(),
            _sub: cx.subscribe(&ed, |_, _, _: &FileEvent, _| {}),
        });
        v.tab = Tab::Script;
        v.focus_script = true;
        cx.notify();
    });
    cx.run_until_parked();
    (view, text, cx)
}

fn drag(from: Point<Pixels>, to: Point<Pixels>, cx: &mut VisualTestContext) {
    cx.simulate_mouse_move(from, None, Modifiers::none());
    cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
    for part in [0.5, 1.] {
        let at = from + (to - from) * part;
        cx.simulate_mouse_move(at, MouseButton::Left, Modifiers::none());
        cx.run_until_parked();
    }
    cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
}

#[gpui::test]
fn ctrl_enter_runs_what_is_selected_or_all(cx: &mut TestAppContext) {
    let (view, ed, cx) = view("SELECT 1;\nSELECT 2;", cx);
    let ran = |cx: &mut VisualTestContext| view.read_with(cx, |v, _| v.last_sql.clone());
    cx.simulate_keystrokes("ctrl-enter");
    assert_eq!(ran(cx).as_deref(), Some("SELECT 1;\nSELECT 2;"));
    // The first line, selected.
    cx.simulate_keystrokes("shift-down ctrl-enter");
    assert_eq!(ran(cx).as_deref(), Some("SELECT 1;"));
    // Nothing typed in the script.
    assert_eq!(
        ed.read_with(cx, |e, _| e.all_text()),
        "SELECT 1;\nSELECT 2;"
    );
}

#[gpui::test]
fn ctrl_enter_runs_the_rows_tabs_sql(cx: &mut TestAppContext) {
    let (view, _, cx) = view("SELECT 1", cx);
    let sql = view.update(cx, |v, cx| {
        v.tab = Tab::Rows;
        cx.notify();
        v.sql.clone()
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        sql.update(cx, |f, cx| f.set_text("SELECT 3", cx));
        window.focus(&gpui::Focusable::focus_handle(sql.read(cx), cx), cx);
    });
    cx.run_until_parked();
    let ran = |cx: &mut VisualTestContext| view.read_with(cx, |v, _| v.last_sql.clone());
    cx.simulate_keystrokes("ctrl-enter");
    assert_eq!(ran(cx).as_deref(), Some("SELECT 3"));
    cx.simulate_keystrokes("shift-left ctrl-enter");
    assert_eq!(ran(cx).as_deref(), Some("3"));
}

#[gpui::test]
fn the_results_top_edge_is_dragged(cx: &mut TestAppContext) {
    let (_view, _, cx) = view("SELECT 1", cx);
    let was = cx.debug_bounds("db-results").unwrap();
    let from = point(was.center().x, was.top() + px(2.));
    drag(from, from - point(px(0.), px(100.)), cx);
    let now = cx.debug_bounds("db-results").unwrap();
    assert_eq!(now.bottom(), was.bottom());
    let grown = f32::from(now.size.height - was.size.height);
    assert!((grown - 100.).abs() <= 3., "{grown}");
}

#[gpui::test]
fn the_structures_columns_are_dragged(cx: &mut TestAppContext) {
    let (view, _, cx) = view("SELECT 1", cx);
    view.update(cx, |v, cx| {
        v.tab = Tab::Structure;
        v.structure = Some(Ok(ferry_core::db::Structure {
            kind: "table".into(),
            columns: vec![],
            indexes: vec![],
            foreign: vec![],
            create: vec![],
            rowid: true,
        }));
        cx.notify();
    });
    cx.run_until_parked();
    let width = |key, cx: &mut VisualTestContext| cx.debug_bounds(key).unwrap().size.width;
    assert_eq!(width("db-structure-name", cx), px(200.));
    let b = cx.debug_bounds("db-structure-name").unwrap();
    let from = point(b.right() - px(2.), b.center().y);
    drag(from, from + point(px(80.), px(0.)), cx);
    assert_eq!(width("db-structure-name", cx), px(278.));
    assert_eq!(width("db-structure-type", cx), px(140.));
}
