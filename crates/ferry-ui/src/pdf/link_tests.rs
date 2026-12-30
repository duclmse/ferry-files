//! A PDF's links, clicked in the reader on GPUI's test platform.

use super::*;
use gpui::{Modifiers, TestAppContext};

/// Five pages with headings, locked with the password "sesame" (AES-128; made with lopdf from the
/// `sample` of ferry-core's `pdf::pages` tests).
pub const LOCKED: &[u8] = include_bytes!("locked.pdf");

/// A PDF of `pages` Letter pages; the first has a link (72, 600)-(300, 700) to page `to`, over
/// words in it, as a link's words are.
pub(crate) fn linked_pdf(pages: usize, to: usize) -> Vec<u8> {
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
    pdf_of(&objs)
}

/// A PDF of these objects, numbered from 1, the first being its catalog.
fn pdf_of(objs: &[String]) -> Vec<u8> {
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

/// A PDF of Letter pages, each with its line of text.
pub(crate) fn text_pdf(pages: &[&str]) -> Vec<u8> {
    let kids: Vec<String> = (0..pages.len())
        .map(|i| format!("{} 0 R", 4 + 2 * i))
        .collect();
    let mut objs = vec![
        "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
        format!(
            "<< /Type /Pages /Kids [{}] /Count {} >>",
            kids.join(" "),
            pages.len()
        ),
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_string(),
    ];
    for (i, text) in pages.iter().enumerate() {
        objs.push(format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents {} 0 R \
             /Resources << /Font << /F1 3 0 R >> >> >>",
            5 + 2 * i
        ));
        let text = format!("BT /F1 20 Tf 80 200 Td ({text}) Tj ET");
        objs.push(format!(
            "<< /Length {} >>\nstream\n{text}\nendstream",
            text.len()
        ));
    }
    pdf_of(&objs)
}

#[gpui::test]
fn a_click_on_a_link_goes_to_its_page(cx: &mut TestAppContext) {
    if ferry_core::preview::pdf::pdfium::pdfium().is_none() {
        return;
    }
    let file = std::env::temp_dir().join(format!("ferry-link-{}.pdf", std::process::id()));
    std::fs::write(&file, linked_pdf(20, 15)).unwrap();
    let path = ferry_core::platform::app_path(&file);
    let meta = std::fs::metadata(&file).unwrap();
    let dev = Arc::new(ferry_core::device::Device::new(Box::new(
        ferry_core::local::Local,
    )));
    let opened = PdfView::open("pc", dev, &path, meta.len(), 0);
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
        cx.update(|window, cx| window.draw(cx).clear(cx));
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
            cx.update(|window, cx| window.draw(cx).clear(cx));
        }
        if view.read_with(cx, |v, _| v.page_now()) != 15 {
            missed.push(fx);
        }
        view.update(cx, |v, cx| v.go_page(1, cx));
        for _ in 0..2 {
            cx.run_until_parked();
            cx.update(|window, cx| window.draw(cx).clear(cx));
        }
    }
    assert!(missed.is_empty(), "missed at {missed:?}");
    // Not sooner: a page opens the file again after other tests opened theirs.
    let _ = std::fs::remove_file(&file);
}

/// A reader beside the files, as wide as the pane gives it: the pane is drawn again only when it
/// changed, as the app's are.
struct Beside {
    pdf: gpui::Entity<PdfView>,
    w: f32,
}

impl Render for Beside {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .child(div().w(px(self.w)).h_full().child(self.pdf.clone()))
    }
}

struct Panes(gpui::Entity<Beside>);

impl Render for Panes {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(
            gpui::AnyView::from(self.0.clone())
                .cached(gpui::StyleRefinement::default().size_full()),
        )
    }
}

#[gpui::test]
fn pages_are_drawn_sharp_again_in_a_wider_reader(cx: &mut TestAppContext) {
    if ferry_core::preview::pdf::pdfium::pdfium().is_none() {
        return;
    }
    let file = std::env::temp_dir().join(format!("ferry-wider-{}.pdf", std::process::id()));
    std::fs::write(&file, linked_pdf(5, 2)).unwrap();
    let path = ferry_core::platform::app_path(&file);
    let meta = std::fs::metadata(&file).unwrap();
    let dev = Arc::new(ferry_core::device::Device::new(Box::new(
        ferry_core::local::Local,
    )));
    let opened = PdfView::open("pc", dev, &path, meta.len(), 0);
    let (o, sizes, outline) = opened.expect("a PDF").expect("opened");
    cx.update(|cx| {
        cx.set_global(crate::theme::Theme::new(
            gpui::WindowAppearance::Light,
            Default::default(),
        ))
    });
    let (panes, cx) = cx.add_window_view(|_, cx| {
        let pdf = cx.new(|cx| PdfView::with(o, sizes, outline, cx));
        Panes(cx.new(|_| Beside { pdf, w: 400. }))
    });
    cx.simulate_resize(gpui::size(px(1400.), px(900.)));
    let beside = panes.read_with(cx, |p, _| p.0.clone());
    let view = beside.read_with(cx, |b, _| b.pdf.clone());
    // Drawn until the reader keeps still and its pages are drawn.
    let settle = |cx: &mut gpui::VisualTestContext| {
        for _ in 0..6 {
            cx.run_until_parked();
            cx.update(|window, cx| window.draw(cx).clear(cx));
            cx.executor()
                .advance_clock(std::time::Duration::from_millis(SETTLE_MS * 2));
        }
    };
    // The pages in view, as wide as they're drawn and as they're shown, in pixels.
    let widths = |cx: &mut gpui::VisualTestContext| {
        view.read_with(cx, |v, _| {
            let s = v.scale();
            let mut shown: Vec<usize> = v.page_bounds.borrow().keys().copied().collect();
            shown.sort();
            shown
                .into_iter()
                .map(|i| {
                    let want = (v.sizes[i][0] * s * 2.0).round() as u32;
                    (i, v.pages.get(&i).map(|d| d.shot.w), want)
                })
                .collect::<Vec<_>>()
        })
    };
    settle(cx);
    // A little wider, and much wider: drawn again each time, not stretched.
    for w in [418., 1200.] {
        beside.update(cx, |b, cx| {
            b.w = w;
            cx.notify();
        });
        settle(cx);
        let drawn = widths(cx);
        assert!(!drawn.is_empty());
        for (i, got, want) in drawn {
            let got = got.expect("drawn sharp");
            assert!(
                got.abs_diff(want) <= 1,
                "page {i} drawn {got} px, shown {want} px, at {w}"
            );
        }
    }
    // Not sooner: a page opens the file again after other tests opened theirs.
    let _ = std::fs::remove_file(&file);
}
