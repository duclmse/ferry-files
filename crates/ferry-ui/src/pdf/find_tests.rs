//! Going to what Find in folder found in a PDF, on GPUI's test platform.

use super::outline_tests::draw;
use super::*;
use crate::find_in::Look;
use ferry_core::find_in::Place;
use gpui::TestAppContext;

#[gpui::test]
fn a_match_of_find_in_folder_is_gone_to(cx: &mut TestAppContext) {
    if ferry_core::preview::pdf::pdfium::pdfium().is_none() {
        return;
    }
    let file = std::env::temp_dir().join(format!("ferry-look-{}.pdf", std::process::id()));
    let pages = ["a needle", "nothing", "nothing", "needle and needle", "end"];
    std::fs::write(&file, link_tests::text_pdf(&pages)).unwrap();
    let path = ferry_core::platform::app_path(&file);
    let size = std::fs::metadata(&file).unwrap().len();
    let dev = Arc::new(ferry_core::device::Device::new(Box::new(
        ferry_core::local::Local,
    )));
    let (o, sizes, outline) = PdfView::open("pc", dev, &path, size, 0)
        .expect("a PDF")
        .expect("opened");
    cx.update(|cx| {
        cx.set_global(crate::theme::Theme::new(
            gpui::WindowAppearance::Light,
            Default::default(),
        ))
    });
    let look = |page, nth| Look {
        text: "needle".into(),
        opts: Default::default(),
        place: Place::Page(page),
        nth,
    };
    // Asked for before the pages are laid out, as it is when the preview opens the file for it.
    let (view, cx) = cx.add_window_view(|_, cx| {
        let mut v = PdfView::with(o, sizes, outline, cx);
        v.look(&look(4, 1), cx);
        v
    });
    draw(cx);
    let at = |cx: &mut gpui::VisualTestContext| {
        view.read_with(cx, |v, _| (v.total, v.cur, v.page_now()))
    };
    assert_eq!(at(cx), (3, Some(2), 4));
    // Another in the PDF that's shown now.
    view.update(cx, |v, cx| v.look(&look(1, 0), cx));
    draw(cx);
    assert_eq!(at(cx), (3, Some(0), 1));
    // A page that no longer has it is shown all the same.
    view.update(cx, |v, cx| v.look(&look(3, 0), cx));
    draw(cx);
    assert_eq!(at(cx), (3, None, 3));
    let _ = std::fs::remove_file(&file);
}
