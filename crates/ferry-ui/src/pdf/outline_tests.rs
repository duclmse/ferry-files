//! A PDF's contents list edited in the reader, on GPUI's test platform.

use super::link_tests::linked_pdf;
use super::outline::Edit;
use super::*;
use ferry_core::device::Entry;
use ferry_core::preview::pdf_outline::{self, Move};
use gpui::{TestAppContext, VisualTestContext};

pub(crate) fn draw(cx: &mut VisualTestContext) {
    for _ in 0..4 {
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.refresh();
            window.draw(cx).clear(cx)
        });
    }
}

/// Adds a heading called `name` for the page in view, as the panel's buttons and keys do.
pub(crate) fn add(view: &gpui::Entity<PdfView>, name: &str, cx: &mut VisualTestContext) {
    view.update(cx, |v, cx| {
        v.outline_on = true;
        v.side = Side::Contents;
        v.start_edit(cx)
    });
    draw(cx);
    view.update_in(cx, |v, window, cx| v.add_heading(window, cx));
    draw(cx);
    // The name it has is picked, so typing takes its place.
    cx.simulate_input(name);
    cx.simulate_keystrokes("enter");
    draw(cx);
}

pub(crate) fn save(view: &gpui::Entity<PdfView>, cx: &mut VisualTestContext) {
    view.update(cx, |v, cx| v.save_contents(cx));
    draw(cx);
}

pub(crate) fn end(view: &gpui::Entity<PdfView>, cx: &mut VisualTestContext) {
    view.update(cx, |v, cx| v.end_edit(cx));
    draw(cx);
}

pub(crate) fn said(view: &gpui::Entity<PdfView>, cx: &mut VisualTestContext) -> Option<String> {
    view.read_with(cx, |v, _| v.error.clone())
}

fn names(view: &gpui::Entity<PdfView>, cx: &mut VisualTestContext) -> Vec<(String, usize)> {
    view.read_with(cx, |v, _| match &v.edit {
        Edit::On(d) => (d.items.iter())
            .map(|h| (h.title.clone(), h.level))
            .collect(),
        _ => panic!("not being edited"),
    })
}

#[gpui::test]
fn headings_are_added_named_moved_and_saved(cx: &mut TestAppContext) {
    if ferry_core::preview::pdfium::pdfium().is_none() {
        return;
    }
    let dir = std::env::temp_dir().join(format!("ferry-outline-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("a.pdf"), linked_pdf(20, 15)).unwrap();
    let path = ferry_core::platform::app_path(&dir.join("a.pdf"));
    let dev = Arc::new(Device::new(Box::new(ferry_core::local::Local)));
    let entry: Entry = dev.stat(&path).unwrap().unwrap();
    let opened = PdfView::open("pc", dev.clone(), &path, entry.size, entry.mtime);
    let (o, sizes, outline) = opened.expect("a PDF").expect("opened");
    cx.update(|cx| {
        cx.set_global(crate::theme::Theme::new(
            gpui::WindowAppearance::Light,
            Default::default(),
        ));
        super::bind_keys(cx);
        crate::text_field::bind_keys(cx);
    });
    let (view, cx) = cx.add_window_view(|_, cx| {
        let mut v = PdfView::with(o, sizes, outline, cx);
        v.allow_edits("pc".into(), dev.clone(), entry);
        v
    });
    cx.executor().allow_parking();
    draw(cx);
    add(&view, "One", cx);
    view.update(cx, |v, cx| v.go_page(5, cx));
    draw(cx);
    add(&view, "Two", cx);
    let two = |a: &str, b: usize| vec![("One".to_string(), 1), (a.to_string(), b)];
    assert_eq!(names(&view, cx), two("Two", 1));

    view.update(cx, |v, cx| v.move_heading(Move::In, cx));
    assert_eq!(names(&view, cx), two("Two", 2));
    // Deleting the first takes the one under it, and ⌘Z brings both back.
    view.update(cx, |v, cx| {
        if let Edit::On(d) = &mut v.edit {
            d.at = Some(0);
        }
        v.delete_heading(cx)
    });
    assert!(names(&view, cx).is_empty());
    draw(cx);
    cx.simulate_keystrokes("secondary-z");
    assert_eq!(names(&view, cx), two("Two", 2));

    // One added and not named (Escape) is gone again.
    view.update_in(cx, |v, window, cx| v.add_heading(window, cx));
    draw(cx);
    assert_eq!(names(&view, cx).len(), 3);
    cx.simulate_keystrokes("escape");
    draw(cx);
    assert_eq!(names(&view, cx), two("Two", 2));

    let page = view.read_with(cx, |v, _| v.page_now());
    assert!(view.read_with(cx, |v, _| v.unsaved()));
    cx.simulate_keystrokes("secondary-s");
    draw(cx);
    assert_eq!(said(&view, cx), None);
    view.read_with(cx, |v, _| {
        assert!(!v.unsaved());
        assert_eq!(v.page_now(), page, "the reader stays where it was");
        let now = dev.stat(&path).unwrap().unwrap();
        assert_eq!((v.src.key.size, v.src.key.mtime), (now.size, now.mtime));
        let shown: Vec<_> = v.outline.iter().map(|h| (&*h.title, h.page)).collect();
        assert_eq!(shown, [("One", 1), ("Two", 5)]);
    });
    let (items, _) = pdf_outline::open(&dev, &path).unwrap();
    let there: Vec<_> = (items.iter())
        .map(|h| (&*h.title, h.level, h.page))
        .collect();
    assert_eq!(there, [("One", 1, Some(1)), ("Two", 2, Some(5))]);
    // Saved again, from what it wrote.
    add(&view, "Three", cx);
    save(&view, cx);
    assert_eq!(said(&view, cx), None);
    assert_eq!(pdf_outline::open(&dev, &path).unwrap().0.len(), 3);
    // With nothing to lose, it ends without asking.
    end(&view, cx);
    assert!(view.read_with(cx, |v, _| matches!(v.edit, Edit::Off)));
    let _ = std::fs::remove_dir_all(&dir);
}
