//! The book view on GPUI's test platform: going to a match found in the reader, and adding the
//! contents from the chapters.

use super::*;
use gpui::{TestAppContext, VisualTestContext};

/// A book of two chapters: a short one, then a long one whose only match is near its end.
fn book() -> Vec<u8> {
    let long: String = (0..80)
        .map(|i| {
            if i == 40 {
                "<p>Here is the needle.</p>".to_string()
            } else {
                format!(
                    "<p>Filler paragraph number {i}, {}</p>",
                    "with nothing to find in it. ".repeat(12)
                )
            }
        })
        .collect::<Vec<_>>()
        .join("\n");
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

struct Host(gpui::Entity<BookView>);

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
    let file = std::env::temp_dir().join(format!("ferry-find-read-{}.epub", std::process::id()));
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
    let (host, cx) = cx.add_window_view(|_, cx| Host(cx.new(|cx| BookView::new(dev, path, cx))));
    cx.simulate_resize(gpui::size(px(800.), px(600.)));
    let view = host.read_with(cx, |h, _| h.0.clone());
    settle(cx);
    view.update(cx, |v, cx| {
        v.open_find(cx);
        let f = v.find.as_ref().unwrap().0.clone();
        f.update(cx, |f, cx| f.set_text("needle", cx));
        v.search(cx);
    });
    settle(cx);
    let c2 = view.read_with(cx, |v, _| v.chapters[1].path.clone());
    cx.update(|window, cx| view.update(cx, |v, cx| v.open_hit(&c2, 0, window, cx)));
    settle(cx);
    let _ = std::fs::remove_file(&file);
    let (at, top, current) = view.read_with(cx, |v, _| {
        (v.at, v.list.logical_scroll_top().item_ix, v.mark_at)
    });
    assert_eq!(at, 1);
    assert_eq!(top, 40, "scrolled to the match's paragraph");
    // Marked apart from the others: the paragraph's first match.
    assert_eq!(current, Some((40, 0)));
}

#[gpui::test]
fn a_match_in_another_chapter_is_scrolled_to_in_raw_content(cx: &mut TestAppContext) {
    let file = std::env::temp_dir().join(format!("ferry-find-raw-{}.epub", std::process::id()));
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
        crate::editor::bind_keys(cx);
        cx.set_global(crate::settings::Prefs {
            wrap_code: true,
            ..Default::default()
        });
    });
    let (host, cx) = cx.add_window_view(|_, cx| Host(cx.new(|cx| BookView::new(dev, path, cx))));
    cx.simulate_resize(gpui::size(px(800.), px(600.)));
    let view = host.read_with(cx, |h, _| h.0.clone());
    settle(cx);
    view.update(cx, |v, cx| {
        v.set_mode(Mode::Source, cx);
        v.open_find(cx);
        let f = v.find.as_ref().unwrap().0.clone();
        f.update(cx, |f, cx| f.set_text("needle", cx));
        v.search(cx);
    });
    settle(cx);
    let c2 = view.read_with(cx, |v, _| v.chapters[1].path.clone());
    cx.update(|window, cx| view.update(cx, |v, cx| v.open_hit(&c2, 0, window, cx)));
    settle(cx);
    let _ = std::fs::remove_file(&file);
    let (at, top) = view.read_with(cx, |v, cx| {
        (v.at, v.editor.as_ref().map(|e| e.0.read(cx).top_line()))
    });
    assert_eq!(at, 1);
    let top = top.expect("Raw content is open");
    assert!(
        (20..=40).contains(&top),
        "line {top} at the top, the match is on line 40"
    );
}

#[gpui::test]
fn the_reading_place_is_kept_between_the_page_and_raw_content(cx: &mut TestAppContext) {
    let file = std::env::temp_dir().join(format!("ferry-place-{}.epub", std::process::id()));
    std::fs::write(&file, book()).unwrap();
    let path = ferry_core::platform::app_path(&file);
    let dev = Arc::new(Device::new(Box::new(ferry_core::local::Local)));
    cx.update(|cx| {
        cx.set_global(crate::theme::Theme::new(
            gpui::WindowAppearance::Light,
            Default::default(),
        ));
        bind_keys(cx);
        crate::editor::bind_keys(cx);
        cx.set_global(crate::settings::Prefs {
            wrap_code: true,
            ..Default::default()
        });
    });
    let (host, cx) = cx.add_window_view(|_, cx| Host(cx.new(|cx| BookView::new(dev, path, cx))));
    cx.simulate_resize(gpui::size(px(800.), px(600.)));
    let view = host.read_with(cx, |h, _| h.0.clone());
    settle(cx);
    view.update(cx, |v, cx| v.show(1, cx));
    settle(cx);
    view.update(cx, |v, _| {
        v.list.scroll_to(gpui::ListOffset {
            item_ix: 40,
            offset_in_item: px(0.),
        })
    });
    settle(cx);
    view.update(cx, |v, cx| v.set_mode(Mode::Source, cx));
    settle(cx);
    let line = view.read_with(cx, |v, cx| {
        v.editor.as_ref().map(|e| e.0.read(cx).top_line())
    });
    view.update(cx, |v, cx| v.set_mode(Mode::Read, cx));
    settle(cx);
    let top = view.read_with(cx, |v, _| (v.at, v.list.logical_scroll_top().item_ix));
    let _ = std::fs::remove_file(&file);
    assert_eq!(line, Some(40), "Raw content opens on paragraph 40's line");
    assert_eq!(top, (1, 40), "the page comes back to paragraph 40");
}

#[gpui::test]
fn contents_are_added_from_the_chapters(cx: &mut TestAppContext) {
    let file = std::env::temp_dir().join(format!("ferry-add-toc-{}.epub", std::process::id()));
    std::fs::write(&file, book()).unwrap();
    let path = ferry_core::platform::app_path(&file);
    let dev = Arc::new(Device::new(Box::new(ferry_core::local::Local)));
    cx.update(|cx| {
        cx.set_global(crate::theme::Theme::new(
            gpui::WindowAppearance::Light,
            Default::default(),
        ));
        bind_keys(cx);
    });
    let (host, cx) = cx.add_window_view(|_, cx| Host(cx.new(|cx| BookView::new(dev, path, cx))));
    cx.simulate_resize(gpui::size(px(800.), px(600.)));
    let view = host.read_with(cx, |h, _| h.0.clone());
    settle(cx);
    view.update(cx, |v, cx| {
        assert!(v.toc.is_empty());
        v.side = true;
        v.pane = Pane::Contents;
        v.add_chapters(cx);
    });
    settle(cx);
    let _ = std::fs::remove_file(&file);
    let (toc, chapters, note) = view.read_with(cx, |v, _| {
        (
            v.toc.iter().map(|e| e.label.clone()).collect::<Vec<_>>(),
            v.chapters
                .iter()
                .map(|c| c.label.clone())
                .collect::<Vec<_>>(),
            v.note.clone(),
        )
    });
    assert_eq!(toc, ["One", "Two"]);
    // The contents page is a row of its own, and there's nothing left to add.
    assert_eq!(chapters, ["Table of contents", "One", "Two"]);
    assert!(view.read_with(cx, |v, _| v.toc_page_shown() && v.unlisted() == 0));
    // A new chapter after One is listed there and shown.
    view.update(cx, |v, cx| v.add_chapter(1, "New".into(), cx));
    settle(cx);
    let (names, at) = view.read_with(cx, |v, _| {
        let names: Vec<_> = v.chapters.iter().map(|c| c.label.clone()).collect();
        (names, v.at)
    });
    assert_eq!(names, ["Table of contents", "One", "New", "Two"]);
    assert_eq!(at, 2);
    // A bookmark in the middle of Two, and back to it from the book's start.
    view.update(cx, |v, cx| v.show(3, cx));
    settle(cx);
    view.update_in(cx, |v, window, cx| v.start_bookmark_at(40, window, cx));
    settle(cx);
    let typed = view.read_with(cx, |v, cx| {
        v.adding.as_ref().map(|a| a.1.read(cx).text().to_string())
    });
    assert_eq!(typed.as_deref(), Some("Here is the needle."));
    view.update(cx, |v, cx| v.add_bookmark_at(40, "Needle".into(), cx));
    settle(cx);
    let row = view.read_with(cx, |v, _| {
        let e = v.toc.last().unwrap();
        assert_eq!((e.label.as_str(), e.depth), ("Needle", 2));
        v.row.clone().unwrap()
    });
    view.update(cx, |v, cx| v.show(0, cx));
    settle(cx);
    view.update(cx, |v, cx| v.go_row(&row, cx));
    settle(cx);
    let top = view.read_with(cx, |v, _| (v.at, v.list.logical_scroll_top().item_ix));
    assert_eq!(top, (3, 40));
    // The contents page has it a level in.
    view.update(cx, |v, cx| v.show(0, cx));
    settle(cx);
    let deep = view.read_with(cx, |v, _| list_depth(v.text.last().unwrap().0));
    assert_eq!(deep, 2);
    if let Some((text, bad)) = note {
        assert!(!bad, "{text}");
    }
}

/// Info's Remove cover takes the cover out of the book and says it's still to be saved.
#[gpui::test]
fn a_cover_is_removed_in_info(cx: &mut TestAppContext) {
    let file = std::env::temp_dir().join(format!("ferry-no-cover-{}.epub", std::process::id()));
    let mut b = Book::open(&book(), String::new(), String::new()).unwrap();
    b.set_cover(b"JPG".to_vec(), "jpg").unwrap();
    std::fs::write(&file, b.to_bytes().unwrap()).unwrap();
    let path = ferry_core::platform::app_path(&file);
    let dev = Arc::new(Device::new(Box::new(ferry_core::local::Local)));
    cx.update(|cx| {
        cx.set_global(crate::theme::Theme::new(
            gpui::WindowAppearance::Light,
            Default::default(),
        ));
        bind_keys(cx);
    });
    let (host, cx) = cx.add_window_view(|_, cx| Host(cx.new(|cx| BookView::new(dev, path, cx))));
    cx.simulate_resize(gpui::size(px(800.), px(600.)));
    let view = host.read_with(cx, |h, _| h.0.clone());
    settle(cx);
    view.update(cx, |v, cx| v.open_meta(cx));
    settle(cx);
    assert!(view.read_with(cx, |v, _| v.has_cover));
    // Read before the next draw, which hands it to the notifications.
    let note = view.update(cx, |v, cx| {
        v.remove_cover(cx);
        v.note.clone()
    });
    assert_eq!(
        note,
        Some((
            "Cover removed from the book. Save the book to write it.".into(),
            false
        ))
    );
    view.read_with(cx, |v, _| {
        assert!(!v.has_cover);
        let b = v.book.as_ref().unwrap().borrow();
        assert_eq!(b.cover_named(), None);
    });
    settle(cx);
    // The file itself isn't touched before Save.
    let on_disk = Book::open(&std::fs::read(&file).unwrap(), String::new(), String::new()).unwrap();
    assert!(on_disk.cover_path().is_some());
    let _ = std::fs::remove_file(&file);
}

/// Save in Raw content puts the chapter in the book, which is still to be saved; a chapter that
/// isn't well formed is refused, and stays open with its changes.
#[gpui::test]
fn raw_content_is_kept_in_the_book(cx: &mut TestAppContext) {
    let file = std::env::temp_dir().join(format!("ferry-raw-{}.epub", std::process::id()));
    std::fs::write(&file, book()).unwrap();
    let path = ferry_core::platform::app_path(&file);
    let dev = Arc::new(Device::new(Box::new(ferry_core::local::Local)));
    cx.update(|cx| {
        cx.set_global(crate::theme::Theme::new(
            gpui::WindowAppearance::Light,
            Default::default(),
        ));
        bind_keys(cx);
    });
    let (host, cx) = cx.add_window_view(|_, cx| Host(cx.new(|cx| BookView::new(dev, path, cx))));
    cx.simulate_resize(gpui::size(px(800.), px(600.)));
    let view = host.read_with(cx, |h, _| h.0.clone());
    settle(cx);
    view.update(cx, |v, cx| v.set_mode(Mode::Source, cx));
    settle(cx);
    let save = |text: &str, cx: &mut gpui::VisualTestContext| {
        let ed = view.read_with(cx, |v, _| v.editor.as_ref().unwrap().0.clone());
        ed.update(cx, |e, cx| {
            e.put_text(text.into(), cx);
            cx.emit(EditorEvent::Save);
        });
        settle(cx);
        view.read_with(cx, |v, cx| {
            let b = v.book.as_ref().unwrap().borrow();
            let dirty = v.editor.as_ref().unwrap().0.read(cx).is_dirty();
            (b.text(&v.chapters[v.at].path).unwrap(), b.dirty, dirty)
        })
    };
    let (before, dirty, unsaved) = save("<html><body><p>open</body></html>", cx);
    assert!(!dirty && unsaved && !before.contains("open"));
    let good = r#"<html xmlns="http://www.w3.org/1999/xhtml"><head><title>t</title></head><body><p>new words</p></body></html>"#;
    assert_eq!(save(good, cx), (good.to_string(), true, false));
    // The file itself isn't written yet.
    assert_eq!(std::fs::read(&file).unwrap(), book());
    let _ = std::fs::remove_file(&file);
}

/// Only the contents' rows in view are built; ⇧ picks rows across those that aren't, and a name
/// is typed in a row as high as the others, scrolled to.
#[gpui::test]
fn long_contents_build_the_rows_in_view(cx: &mut TestAppContext) {
    let file = std::env::temp_dir().join(format!("ferry-toc-long-{}.epub", std::process::id()));
    std::fs::write(&file, book()).unwrap();
    let path = ferry_core::platform::app_path(&file);
    let dev = Arc::new(Device::new(Box::new(ferry_core::local::Local)));
    cx.update(|cx| {
        cx.set_global(crate::theme::Theme::new(
            gpui::WindowAppearance::Light,
            Default::default(),
        ));
        bind_keys(cx);
        crate::text_field::bind_keys(cx);
    });
    let (host, cx) = cx.add_window_view(|_, cx| Host(cx.new(|cx| BookView::new(dev, path, cx))));
    cx.simulate_resize(gpui::size(px(800.), px(600.)));
    let view = host.read_with(cx, |h, _| h.0.clone());
    settle(cx);
    view.update(cx, |v, cx| {
        v.pane = Pane::Contents;
        v.side = true;
        // The two chapters, then rows of the contents to places in the last.
        let path = v.chapters[1].path.clone();
        v.toc = (0..3000)
            .map(|i| TocEntry {
                label: format!("Place {i}"),
                path: path.clone(),
                fragment: Some(format!("p{i}")),
                depth: 1,
            })
            .collect();
        cx.notify();
    });
    settle(cx);
    let first = cx.debug_bounds("toc-row-0").unwrap();
    assert!(cx.debug_bounds("toc-row-40").is_none());
    let to = |i: usize, cx: &mut VisualTestContext| {
        view.update(cx, |v, cx| {
            v.toc_scroll
                .scroll_to_item_strict(i, gpui::ScrollStrategy::Top);
            cx.notify();
        });
        settle(cx);
    };
    to(3, cx);
    let row = cx.debug_bounds("toc-row-5").unwrap();
    assert_eq!(row.size, first.size);
    cx.simulate_click(row.center(), gpui::Modifiers::default());
    to(2000, cx);
    assert!(cx.debug_bounds("toc-row-5").is_none());
    let row = cx.debug_bounds("toc-row-2004").unwrap();
    cx.simulate_click(row.center(), gpui::Modifiers::shift());
    settle(cx);
    view.read_with(cx, |v, _| assert_eq!(v.picks.len(), 2000));
    // Row 5 alone, out of view: renamed, it's scrolled to and has the keyboard.
    let label = cx.update(|window, cx| {
        view.update(cx, |v, cx| {
            v.picks.clear();
            v.start_rename(window, cx);
            v.renaming.as_ref().unwrap().0.clone()
        })
    });
    settle(cx);
    let row = cx.debug_bounds("toc-row-5").unwrap();
    assert_eq!(row.size, first.size);
    cx.simulate_input("New");
    assert_eq!(label.read_with(cx, |f, _| f.text().to_string()), "New");
    cx.simulate_keystrokes("escape");
    settle(cx);
    // A bookmark's name has a row of its own over its chapter's, the first.
    to(2000, cx);
    cx.update(|window, cx| {
        view.update(cx, |v, cx| {
            v.start_adding(contents::Adding::Bookmark(0), window, cx)
        })
    });
    settle(cx);
    let field = cx.debug_bounds("toc-bookmark-field").unwrap();
    let chapter = cx.debug_bounds("toc-row-0").unwrap();
    assert_eq!(field.size, chapter.size);
    assert_eq!(field.bottom(), chapter.top());
    let _ = std::fs::remove_file(&file);
}
