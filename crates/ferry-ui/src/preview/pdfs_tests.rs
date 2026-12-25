//! PDFs whose contents are edited in the preview, while other files are picked.

use super::*;
use crate::pdf::link_tests::{LOCKED, linked_pdf};
use crate::pdf::outline_tests::{add, draw, end, said, save};
use gpui::{TestAppContext, VisualTestContext};

fn shown(p: &gpui::Entity<Preview>, cx: &mut VisualTestContext) -> gpui::Entity<PdfView> {
    p.read_with(cx, |p, _| match &p.shown {
        Shown::Pdf(_, v) => v.clone(),
        _ => panic!("no PDF shown"),
    })
}

#[gpui::test]
fn contents_not_saved_are_kept_while_other_files_are_shown(cx: &mut TestAppContext) {
    if ferry_core::preview::pdf::pdfium::pdfium().is_none() {
        return;
    }
    let dir = std::env::temp_dir().join(format!("ferry-kept-pdf-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("a.pdf"), linked_pdf(20, 15)).unwrap();
    std::fs::write(dir.join("b.txt"), "words").unwrap();
    let at = |n: &str| ferry_core::platform::app_path(&dir.join(n));
    let dev = Arc::new(Device::new(Box::new(ferry_core::local::Local)));
    cx.update(|cx| {
        cx.set_global(crate::theme::Theme::new(
            gpui::WindowAppearance::Light,
            Default::default(),
        ));
        cx.set_global(crate::settings::Prefs::default());
        crate::pdf::bind_keys(cx);
        crate::text_field::bind_keys(cx);
    });
    let (p, cx) = cx.add_window_view(|_, cx| {
        let mut p = Preview::new(cx);
        p.edits_pdf = true;
        p
    });
    cx.executor().allow_parking();
    let show = |n: Option<&str>, cx: &mut VisualTestContext| {
        let e = n.map(|n| dev.stat(&at(n)).unwrap().unwrap());
        p.update(cx, |p, cx| p.show("pc".into(), dev.clone(), e, cx));
        draw(cx);
    };
    let unsaved = |cx: &mut VisualTestContext| p.read_with(cx, |p, cx| p.unsaved_pdf(cx));

    show(Some("a.pdf"), cx);
    let view = shown(&p, cx);
    assert_eq!(unsaved(cx), None);
    add(&view, "One", cx);
    assert_eq!(unsaved(cx).as_deref(), Some("a.pdf"));
    for other in [Some("b.txt"), None] {
        show(other, cx);
        assert_eq!(unsaved(cx).as_deref(), Some("a.pdf"));
        show(Some("a.pdf"), cx);
        assert!(shown(&p, cx) == view, "the same reader is back");
    }
    // Asked for because something is closing.
    show(Some("b.txt"), cx);
    p.update(cx, |p, cx| p.show_unsaved_pdf(cx));
    draw(cx);
    assert!(shown(&p, cx) == view);

    // The file saved is another size: the folder read again doesn't open it again.
    save(&view, cx);
    assert_eq!(said(&view, cx), None);
    assert_eq!(unsaved(cx), None);
    show(Some("a.pdf"), cx);
    assert!(shown(&p, cx) == view);

    // Changed elsewhere meanwhile: saving is refused, and discarding reads it as it is now.
    add(&view, "Two", cx);
    std::fs::write(dir.join("a.pdf"), linked_pdf(9, 4)).unwrap();
    show(Some("a.pdf"), cx);
    assert!(shown(&p, cx) == view);
    save(&view, cx);
    assert!(said(&view, cx).is_some());
    assert_eq!(unsaved(cx).as_deref(), Some("a.pdf"));
    assert_eq!(std::fs::read(dir.join("a.pdf")).unwrap(), linked_pdf(9, 4));
    end(&view, cx);
    assert!(cx.update(|_, cx| crate::ask::asked(cx)).is_some());
    cx.update(crate::ask::say_yes);
    draw(cx);
    assert_eq!(unsaved(cx), None);
    assert!(shown(&p, cx) != view, "read again");

    // With nothing changed, another file leaves nothing behind.
    show(Some("b.txt"), cx);
    assert!(p.read_with(cx, |p, _| p.kept_pdfs.is_empty()));
    let _ = std::fs::remove_dir_all(&dir);
}

#[gpui::test]
fn a_locked_pdf_opens_with_its_own_password(cx: &mut TestAppContext) {
    if ferry_core::preview::pdf::pdfium::pdfium().is_none() {
        return;
    }
    let dir = std::env::temp_dir().join(format!("ferry-locked-pdf-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("a.pdf"), LOCKED).unwrap();
    let zip = ferry_zip::write([("in/b.pdf", LOCKED, true)]).unwrap();
    std::fs::write(dir.join("z.zip"), zip).unwrap();
    let at = |n: &str| ferry_core::platform::app_path(&dir.join(n));
    let dev = Arc::new(Device::new(Box::new(ferry_core::local::Local)));
    cx.update(|cx| {
        cx.set_global(crate::theme::Theme::new(
            gpui::WindowAppearance::Light,
            Default::default(),
        ));
        cx.set_global(crate::settings::Prefs::default());
    });
    let (p, cx) = cx.add_window_view(|_, cx| Preview::new(cx));
    cx.executor().allow_parking();
    let asks = |path: &str, cx: &mut VisualTestContext| {
        for (typed, wrong) in [("simsim", false), ("sesame", true)] {
            draw(cx);
            let asked = cx.update(|_, cx| crate::ask::password::asked(cx));
            assert_eq!(asked, Some((path.to_string(), wrong)));
            cx.update(|window, cx| crate::ask::password::say(typed, window, cx));
        }
        draw(cx);
        assert_eq!(cx.update(|_, cx| crate::ask::password::asked(cx)), None);
        shown(&p, cx);
    };
    let e = |n: &str| dev.stat(&at(n)).unwrap().unwrap();
    p.update(cx, |p, cx| {
        p.show("pc".into(), dev.clone(), Some(e("a.pdf")), cx)
    });
    asks(&at("a.pdf"), cx);

    // One in a ZIP, read in place, and in the ZIP opened as a folder: one password for both.
    let inside = format!("{}!/in/b.pdf", at("z.zip"));
    let f = ZipFile {
        zip: e("z.zip"),
        path: "in/b.pdf".into(),
        size: LOCKED.len() as u64,
        stored: false,
    };
    p.update(cx, |p, cx| {
        assert!(p.show_zip_file("pc".into(), dev.clone(), f, cx))
    });
    asks(&inside, cx);
    let b = dev.stat(&inside).unwrap().unwrap();
    p.update(cx, |p, cx| p.show("pc".into(), dev.clone(), Some(b), cx));
    draw(cx);
    shown(&p, cx);
    let _ = std::fs::remove_dir_all(&dir);
}
