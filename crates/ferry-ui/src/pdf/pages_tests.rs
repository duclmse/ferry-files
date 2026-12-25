//! A PDF's pages changed in the reader's Pages panel, on GPUI's test platform.

use super::link_tests::linked_pdf;
use super::outline_tests::{add, draw, end, said};
use super::*;
use gpui::{Modifiers, MouseButton, TestAppContext, VisualTestContext, point};

/// A PDF of `n` pages in a folder of its own, open to edits, with the Pages panel on.
fn opened<'a>(
    name: &str,
    n: usize,
    cx: &'a mut TestAppContext,
) -> (
    std::path::PathBuf,
    Arc<Device>,
    String,
    gpui::Entity<PdfView>,
    &'a mut VisualTestContext,
) {
    let dir = std::env::temp_dir().join(format!("ferry-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("a.pdf"), linked_pdf(n, n - 1)).unwrap();
    let path = ferry_core::platform::app_path(&dir.join("a.pdf"));
    let dev = Arc::new(Device::new(Box::new(ferry_core::local::Local)));
    let entry = dev.stat(&path).unwrap().unwrap();
    let got = PdfView::open("pc", dev.clone(), &path, entry.size, entry.mtime);
    let (o, sizes, outline) = got.expect("a PDF").expect("opened");
    cx.update(|cx| {
        cx.set_global(crate::theme::Theme::new(
            gpui::WindowAppearance::Light,
            Default::default(),
        ));
        super::bind_keys(cx);
        crate::text_field::bind_keys(cx);
    });
    let on = dev.clone();
    let (view, cx) = cx.add_window_view(|_, cx| {
        let mut v = PdfView::with(o, sizes, outline, cx);
        v.allow_edits("pc".into(), on, entry);
        v.outline_on = true;
        v.side = Side::Pages;
        v
    });
    cx.executor().allow_parking();
    cx.simulate_resize(gpui::size(px(900.), px(1000.)));
    draw(cx);
    (dir, dev, path, view, cx)
}

fn bounds(id: &str, k: usize, cx: &mut VisualTestContext) -> gpui::Bounds<Pixels> {
    let id: &'static str = Box::leak(format!("{id}-{k}").into_boxed_str());
    cx.debug_bounds(id)
        .unwrap_or_else(|| panic!("{id} isn't drawn"))
}

fn click(k: usize, m: Modifiers, cx: &mut VisualTestContext) {
    let at = bounds("thumb", k, cx).center();
    cx.simulate_click(at, m);
    draw(cx);
}

/// Drags from the middle of one row to `to`.
fn drag(from: gpui::Point<Pixels>, to: gpui::Point<Pixels>, cx: &mut VisualTestContext) {
    let (left, none) = (Some(MouseButton::Left), Modifiers::none());
    cx.simulate_mouse_down(from, MouseButton::Left, none);
    cx.simulate_mouse_move(from + point(px(0.), px(8.)), left, none);
    draw(cx);
    assert!(cx.update(|_, cx| cx.has_active_drag()));
    cx.simulate_mouse_move(to, left, none);
    draw(cx);
    cx.simulate_mouse_up(to, MouseButton::Left, none);
    draw(cx);
}

/// The pages now (from 1) with their turns, and the places picked.
fn now(view: &gpui::Entity<PdfView>, cx: &mut VisualTestContext) -> (Vec<(usize, u8)>, Vec<usize>) {
    view.read_with(cx, |v, _| {
        let n = v.pages_count();
        let pages = (0..n)
            .filter_map(|k| v.pick_at(k))
            .map(|p| (p.page + 1, p.turn));
        (pages.collect(), v.thumbs.picked.iter().copied().collect())
    })
}

fn order(view: &gpui::Entity<PdfView>, cx: &mut VisualTestContext) -> Vec<usize> {
    now(view, cx).0.into_iter().map(|p| p.0).collect()
}

#[gpui::test]
fn pages_are_picked_changed_and_saved(cx: &mut TestAppContext) {
    if pdfium::pdfium().is_none() {
        return;
    }
    let (dir, dev, path, view, cx) = opened("pages", 6, cx);
    let before = std::fs::read(dir.join("a.pdf")).unwrap();
    click(1, Modifiers::none(), cx);
    click(3, Modifiers::shift(), cx);
    assert_eq!(now(&view, cx).1, [1, 2, 3]);
    let toggle = cx.update(|_, cx| Modifiers::secondary_key(cx));
    click(2, toggle, cx);
    assert_eq!(now(&view, cx).1, [1, 3]);

    // Delete takes the pages picked, and ⌘Z brings them back.
    cx.simulate_keystrokes("delete");
    draw(cx);
    assert_eq!(order(&view, cx), [1, 3, 5, 6]);
    cx.simulate_keystrokes("secondary-z");
    draw(cx);
    assert_eq!(order(&view, cx), [1, 2, 3, 4, 5, 6]);
    assert_eq!(now(&view, cx).1, [1, 3]);
    assert!(!view.read_with(cx, |v, _| v.unsaved()), "nothing to save");

    // Not every page.
    cx.simulate_keystrokes("secondary-a backspace");
    draw(cx);
    assert_eq!(now(&view, cx).1.len(), 6);
    assert_eq!(order(&view, cx).len(), 6);

    // The first dragged under the third, then turned.
    let (from, to) = (bounds("thumb", 0, cx), bounds("thumb", 2, cx));
    click(0, Modifiers::none(), cx);
    drag(from.center(), to.center() + point(px(0.), px(30.)), cx);
    assert_eq!(order(&view, cx), [2, 3, 1, 4, 5, 6]);
    assert_eq!(now(&view, cx).1, [2]);
    view.update(cx, |v, cx| v.turn_pages(1, cx));
    click(3, Modifiers::none(), cx);
    cx.simulate_keystrokes("delete");
    draw(cx);
    let made = [(2, 0), (3, 0), (1, 1), (5, 0), (6, 0)];
    assert_eq!(now(&view, cx).0, made);
    assert_eq!(std::fs::read(dir.join("a.pdf")).unwrap(), before);

    // The contents aren't edited meanwhile.
    view.update(cx, |v, cx| v.start_edit(cx));
    assert!(said(&view, cx).unwrap().contains("pages"));
    assert!(view.read_with(cx, |v, _| matches!(v.edit, outline::Edit::Off)));

    let tall = view.read_with(cx, |v, _| v.sizes[0]);
    cx.simulate_keystrokes("secondary-s");
    draw(cx);
    assert_eq!(said(&view, cx), None);
    view.read_with(cx, |v, _| {
        assert!(!v.unsaved());
        assert_eq!(v.sizes.len(), 5);
        assert_eq!(v.sizes[2], [tall[1], tall[0]], "turned");
        let e = dev.stat(&path).unwrap().unwrap();
        assert_eq!((v.src.key.size, v.src.key.mtime), (e.size, e.mtime));
    });
    assert_eq!(order(&view, cx), [1, 2, 3, 4, 5]);

    // Saved again, from what it wrote.
    click(4, Modifiers::none(), cx);
    cx.simulate_keystrokes("delete secondary-s");
    draw(cx);
    view.update(cx, |v, cx| v.save_pages(cx));
    draw(cx);
    assert_eq!(said(&view, cx), None);
    assert_eq!(view.read_with(cx, |v, _| v.sizes.len()), 4);

    // Two of them made a PDF beside it; this one stays as it is.
    let saved = std::fs::read(dir.join("a.pdf")).unwrap();
    click(0, Modifiers::none(), cx);
    click(1, Modifiers::shift(), cx);
    view.update(cx, |v, cx| v.extract_pages(cx));
    draw(cx);
    assert_eq!(said(&view, cx), None);
    assert_eq!(std::fs::read(dir.join("a.pdf")).unwrap(), saved);
    assert!(
        view.read_with(cx, |v, _| v.thumbs.said.clone())
            .unwrap()
            .starts_with("Made ")
    );
    let made = std::fs::read_dir(&dir).unwrap().flatten().map(|f| f.path());
    let made = made.into_iter().find(|p| !p.ends_with("a.pdf")).unwrap();
    let app = ferry_core::platform::app_path(&made);
    let e = dev.stat(&app).unwrap().unwrap();
    let got = PdfView::open("pc", dev.clone(), &app, e.size, e.mtime);
    assert_eq!(got.unwrap().unwrap().1.len(), 2);
    let _ = std::fs::remove_dir_all(&dir);
}

#[gpui::test]
fn pages_changed_elsewhere_or_discarded_are_not_saved(cx: &mut TestAppContext) {
    if pdfium::pdfium().is_none() {
        return;
    }
    let (dir, _, _, view, cx) = opened("pages-else", 5, cx);
    click(1, Modifiers::none(), cx);
    cx.simulate_keystrokes("delete");
    draw(cx);
    assert!(view.read_with(cx, |v, _| v.unsaved()));
    std::fs::write(dir.join("a.pdf"), linked_pdf(9, 4)).unwrap();
    view.update(cx, |v, cx| v.save_pages(cx));
    draw(cx);
    assert!(said(&view, cx).is_some());
    assert_eq!(std::fs::read(dir.join("a.pdf")).unwrap(), linked_pdf(9, 4));
    view.update(cx, |v, cx| v.end_pages(cx));
    cx.update(crate::ask::say_yes);
    draw(cx);
    assert!(!view.read_with(cx, |v, _| v.unsaved()));
    // The reader still has the PDF as it was: a change to it is refused.
    click(1, Modifiers::none(), cx);
    cx.simulate_keystrokes("delete");
    draw(cx);
    assert!(said(&view, cx).unwrap().contains("changed elsewhere"));
    assert!(!view.read_with(cx, |v, _| v.unsaved()));
    let _ = std::fs::remove_dir_all(&dir);
}

#[gpui::test]
fn headings_are_dragged_to_a_place_and_a_level(cx: &mut TestAppContext) {
    if pdfium::pdfium().is_none() {
        return;
    }
    let (dir, _, _, view, cx) = opened("drag-heading", 6, cx);
    for name in ["One", "Two", "Three"] {
        add(&view, name, cx);
    }
    // While they're not saved, the pages aren't changed.
    view.update(cx, |v, cx| {
        v.thumbs.picked = [0].into();
        v.turn_pages(1, cx)
    });
    assert!(said(&view, cx).unwrap().contains("contents"));
    assert!(!view.read_with(cx, |v, _| v.pages_unsaved()));

    let names = |cx: &mut VisualTestContext| {
        view.read_with(cx, |v, _| match &v.edit {
            outline::Edit::On(d) => (d.items.iter())
                .map(|h| (h.title.clone(), h.level))
                .collect::<Vec<_>>(),
            _ => panic!("not being edited"),
        })
    };
    let is = |want: &[(&str, usize)]| -> Vec<(String, usize)> {
        want.iter().map(|(n, l)| (n.to_string(), *l)).collect()
    };
    // Three to under One, a level in.
    let (from, one) = (bounds("heading", 2, cx).center(), bounds("heading", 0, cx));
    drag(from, point(from.x + px(13.), one.bottom() - px(3.)), cx);
    assert_eq!(names(cx), is(&[("One", 1), ("Three", 2), ("Two", 1)]));
    // One goes under Two with what's in it.
    let two = bounds("heading", 2, cx);
    let from = one.center();
    drag(from, point(from.x, two.bottom() - px(3.)), cx);
    assert_eq!(names(cx), is(&[("Two", 1), ("One", 1), ("Three", 2)]));
    cx.simulate_keystrokes("secondary-z");
    draw(cx);
    assert_eq!(names(cx), is(&[("One", 1), ("Three", 2), ("Two", 1)]));
    end(&view, cx);
    let _ = std::fs::remove_dir_all(&dir);
}
