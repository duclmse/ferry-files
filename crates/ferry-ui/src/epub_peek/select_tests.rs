//! Selecting a book's text with the mouse, on GPUI's test platform.

use super::*;
use gpui::{Modifiers, MouseButton, TestAppContext, VisualTestContext};
use std::io::Write;

/// A book of one chapter: a heading and a paragraph.
fn book() -> Vec<u8> {
    let files = [
        (
            "META-INF/container.xml",
            r#"<?xml version="1.0"?><container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#,
        ),
        (
            "OEBPS/content.opf",
            r#"<?xml version="1.0"?><package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="id"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:identifier id="id">x</dc:identifier><dc:title>Select</dc:title></metadata><manifest><item id="c1" href="c1.xhtml" media-type="application/xhtml+xml"/></manifest><spine><itemref idref="c1"/></spine></package>"#,
        ),
        (
            "OEBPS/c1.xhtml",
            r#"<?xml version="1.0"?><html xmlns="http://www.w3.org/1999/xhtml"><head><title>One</title></head><body><h1>The Heading</h1><p>Some words to select here.</p></body></html>"#,
        ),
    ];
    let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let stored =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    w.start_file("mimetype", stored).unwrap();
    w.write_all(b"application/epub+zip").unwrap();
    for (name, text) in files {
        w.start_file(name, stored).unwrap();
        w.write_all(text.as_bytes()).unwrap();
    }
    w.finish().unwrap().into_inner()
}

/// The preview filling the window, as a pane gives it its height.
struct Host(gpui::Entity<EpubPeek>);

impl Render for Host {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().flex().child(self.0.clone())
    }
}

fn settle(cx: &mut VisualTestContext) {
    for _ in 0..4 {
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.refresh();
            window.draw(cx).clear(cx)
        });
    }
}

#[gpui::test]
fn dragging_over_a_chapter_selects_its_text_to_copy(cx: &mut TestAppContext) {
    let file = std::env::temp_dir().join(format!("ferry-select-{}.epub", std::process::id()));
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
    let _ = std::fs::remove_file(&file);
    let spots: Vec<(usize, Bounds<Pixels>)> = view.read_with(cx, |v, _| {
        let mut s: Vec<_> = v
            .spots
            .borrow()
            .iter()
            .map(|(&u, (b, _))| (u, *b))
            .collect();
        s.sort_by_key(|x| x.0);
        s
    });
    assert!(spots.len() >= 2, "the chapter's text was drawn: {spots:?}");
    let (head, para) = (spots[0].1, spots[1].1);
    // From the heading's left edge to the middle of the paragraph.
    let from = gpui::point(head.left() + px(1.), head.center().y);
    let to = gpui::point(para.left() + para.size.width * 0.3, para.center().y);
    cx.simulate_mouse_move(from, None, Modifiers::none());
    cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
    for k in 1..=5 {
        let f = k as f32 / 5.;
        let at = gpui::point(from.x + (to.x - from.x) * f, from.y + (to.y - from.y) * f);
        cx.simulate_mouse_move(at, MouseButton::Left, Modifiers::none());
    }
    cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
    settle(cx);
    let picked = view.read_with(cx, |v, _| match (&v.text, v.sel) {
        (Some(Ok(doc)), Some(sel)) => Some(doc.selected(sel)),
        _ => None,
    });
    let picked = picked.expect("something is selected");
    assert!(
        picked.starts_with("The Heading\nSome"),
        "selected {picked:?}"
    );
    cx.simulate_keystrokes("secondary-c");
    let copied = cx.read_from_clipboard().and_then(|c| c.text());
    assert_eq!(copied.as_deref(), Some(picked.as_str()));
}
