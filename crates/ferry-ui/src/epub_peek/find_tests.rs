//! Going to a match found in the book, on GPUI's test platform.

use super::*;
use gpui::{TestAppContext, VisualTestContext};

/// A book of two chapters: a short one, then a long one whose only match is near its end.
pub(crate) fn book() -> Vec<u8> {
    let long: String = (0..80)
        .map(|i| {
            if i == 40 {
                "<p>Here is the needle.</p>".to_string()
            } else {
                format!("<p>Filler paragraph number {i}, with nothing to find.</p>")
            }
        })
        .collect();
    let c2 = format!(
        r#"<?xml version="1.0"?><html xmlns="http://www.w3.org/1999/xhtml"><head><title>Two</title></head><body>{long}</body></html>"#
    );
    let files = [
        (
            "META-INF/container.xml",
            r#"<?xml version="1.0"?><container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#.to_string(),
        ),
        (
            "OEBPS/content.opf",
            r#"<?xml version="1.0"?><package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="id"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:identifier id="id">x</dc:identifier><dc:title>Find</dc:title></metadata><manifest><item id="c1" href="c1.xhtml" media-type="application/xhtml+xml"/><item id="c2" href="c2.xhtml" media-type="application/xhtml+xml"/></manifest><spine><itemref idref="c1"/><itemref idref="c2"/></spine></package>"#.to_string(),
        ),
        (
            "OEBPS/c1.xhtml",
            r#"<?xml version="1.0"?><html xmlns="http://www.w3.org/1999/xhtml"><head><title>One</title></head><body><h1>One</h1><p>A short chapter.</p></body></html>"#.to_string(),
        ),
        ("OEBPS/c2.xhtml", c2),
    ];
    let mimetype = ("mimetype", &b"application/epub+zip"[..], false);
    let files = files
        .iter()
        .map(|(name, text)| (*name, text.as_bytes(), false));
    ferry_zip::write([mimetype].into_iter().chain(files)).unwrap()
}

/// The chapter in view, the paragraph at the top, and which match of its chapter is picked.
pub(crate) fn place(v: &EpubPeek) -> (Option<usize>, usize, Option<usize>) {
    let top = v.list.logical_scroll_top().item_ix;
    (v.at, top, v.hit.as_ref().map(|h| h.1))
}

struct Host(gpui::Entity<EpubPeek>);

impl Render for Host {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().flex().child(self.0.clone())
    }
}

fn settle(cx: &mut VisualTestContext) {
    for _ in 0..6 {
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.refresh();
            window.draw(cx).clear(cx)
        });
    }
}

#[gpui::test]
fn a_match_in_another_chapter_is_scrolled_to(cx: &mut TestAppContext) {
    let file = std::env::temp_dir().join(format!("ferry-find-{}.epub", std::process::id()));
    let bytes = book();
    std::fs::write(&file, &bytes).unwrap();
    let path = ferry_core::platform::app_path(&file);
    let dev = Arc::new(Device::new(Box::new(ferry_core::local::Local)));
    cx.update(|cx| {
        cx.set_global(crate::theme::Theme::new(
            gpui::WindowAppearance::Light,
            Default::default(),
        ));
        bind_keys(cx);
    });
    let size = bytes.len() as u64;
    let (host, cx) =
        cx.add_window_view(|_, cx| Host(cx.new(|cx| EpubPeek::new(dev, path, size, cx))));
    cx.simulate_resize(gpui::size(px(800.), px(600.)));
    let view = host.read_with(cx, |h, _| h.0.clone());
    settle(cx);
    view.update(cx, |v, cx| v.show(Some(0), cx));
    settle(cx);
    view.update(cx, |v, cx| {
        v.finding = true;
        v.search("needle".into(), cx);
    });
    settle(cx);
    let c2 = view.read_with(cx, |v, _| v.chapters[1].path.clone());
    view.update(cx, |v, cx| v.pick(c2, 0, cx));
    settle(cx);
    let _ = std::fs::remove_file(&file);
    let (at, top) = view.read_with(cx, |v, _| (v.at, v.list.logical_scroll_top().item_ix));
    assert_eq!(at, Some(1));
    assert_eq!(top, 40, "scrolled to the match's paragraph");
}
