//! A PDF's links, clicked in the reader on GPUI's test platform.

use super::*;
use gpui::{Modifiers, TestAppContext};

/// A PDF of `pages` Letter pages; the first has a link (72, 600)-(300, 700) to page `to`, over
/// words in it, as a link's words are.
fn linked_pdf(pages: usize, to: usize) -> Vec<u8> {
    let mut objs: Vec<String> = vec![];
    let page_id = |i: usize| 4 + i;
    objs.push("<< /Type /Catalog /Pages 2 0 R >>".into());
    let kids: Vec<String> = (0..pages).map(|i| format!("{} 0 R", page_id(i))).collect();
    objs.push(format!(
        "<< /Type /Pages /Kids [{}] /Count {pages} >>",
        kids.join(" ")
    ));
    objs.push(format!(
        "<< /Type /Annot /Subtype /Link /Rect [72 600 300 700] /Border [0 0 0] \
         /Dest [{} 0 R /Fit] >>",
        page_id(to - 1)
    ));
    let (font, words) = (page_id(pages), page_id(pages) + 1);
    for i in 0..pages {
        let first = if i == 0 {
            format!(
                " /Annots [3 0 R] /Contents {words} 0 R                  /Resources << /Font << /F1 {font} 0 R >> >>"
            )
        } else {
            String::new()
        };
        objs.push(format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792]{first} >>"
        ));
    }
    objs.push("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".into());
    let text = "BT /F1 40 Tf 80 640 Td (Go to fifteen) Tj ET";
    objs.push(format!(
        "<< /Length {} >>
stream
{text}
endstream",
        text.len()
    ));
    let mut out = b"%PDF-1.5\n".to_vec();
    let mut at = vec![];
    for (i, o) in objs.iter().enumerate() {
        at.push(out.len());
        out.extend(format!("{} 0 obj\n{o}\nendobj\n", i + 1).bytes());
    }
    let xref = out.len();
    out.extend(format!("xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1).bytes());
    for a in at {
        out.extend(format!("{a:010} 00000 n \n").bytes());
    }
    out.extend(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            objs.len() + 1
        )
        .bytes(),
    );
    out
}

#[gpui::test]
fn a_click_on_a_link_goes_to_its_page(cx: &mut TestAppContext) {
    if ferry_core::preview::pdfium::pdfium().is_none() {
        return;
    }
    let file = std::env::temp_dir().join(format!("ferry-link-{}.pdf", std::process::id()));
    std::fs::write(&file, linked_pdf(20, 15)).unwrap();
    let path = ferry_core::platform::app_path(&file);
    let meta = std::fs::metadata(&file).unwrap();
    let dev = Arc::new(ferry_core::device::Device::new(Box::new(
        ferry_core::local::Local,
    )));
    let opened = PdfView::open("mac", dev, &path, meta.len(), 0);
    let _ = std::fs::remove_file(&file);
    let (o, sizes, outline) = opened.expect("a PDF").expect("opened");
    cx.update(|cx| {
        cx.set_global(crate::theme::Theme::new(
            gpui::WindowAppearance::Light,
            Default::default(),
        ))
    });
    let (view, cx) = cx.add_window_view(|_, cx| PdfView::with(o, sizes, outline, cx));
    for _ in 0..3 {
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear());
    }
    let (bounds, links, top) = view.read_with(cx, |v, _| {
        (
            v.page_bounds.borrow().get(&0).copied(),
            v.links.get(&0).map(|l| l.len()),
            v.page_now(),
        )
    });
    assert_eq!(top, 1);
    assert_eq!(links, Some(1), "the first page's link was read");
    let b = bounds.expect("the first page was drawn");
    // The link is from 72/612 to 300/612 across, (792-700)/792 to (792-600)/792 down.
    // A hand moves a little while it clicks: over the link's words, that's still a click,
    // wherever on them it is.
    let mut missed = vec![];
    for step in 0..40 {
        let fx = 0.13 + 0.008 * step as f32;
        let at = gpui::point(
            b.origin.x + b.size.width * fx,
            b.origin.y + b.size.height * 0.18,
        );
        let moved = gpui::point(at.x + gpui::px(2.), at.y);
        cx.simulate_mouse_move(at, None, Modifiers::none());
        cx.simulate_mouse_down(at, gpui::MouseButton::Left, Modifiers::none());
        // The page's text is read meanwhile, as it is while a hand clicks.
        cx.run_until_parked();
        cx.simulate_mouse_move(moved, gpui::MouseButton::Left, Modifiers::none());
        cx.run_until_parked();
        cx.simulate_mouse_up(moved, gpui::MouseButton::Left, Modifiers::none());
        for _ in 0..2 {
            cx.run_until_parked();
            cx.update(|window, cx| window.draw(cx).clear());
        }
        if view.read_with(cx, |v, _| v.page_now()) != 15 {
            missed.push(fx);
        }
        view.update(cx, |v, cx| v.go_page(1, cx));
        for _ in 0..2 {
            cx.run_until_parked();
            cx.update(|window, cx| window.draw(cx).clear());
        }
    }
    assert!(missed.is_empty(), "missed at {missed:?}");
}
