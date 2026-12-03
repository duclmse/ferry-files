//! Reading a file to show: what kind it is, ZIP contents, and the card for files not shown.

use super::*;

impl Preview {
    /// Reads and shows `last`, the way it's `forced` to, if it is.
    pub(super) fn load(&mut self, cx: &mut Context<Self>) {
        let Some((key, dev, e)) = self.last.clone() else {
            return;
        };
        let id = (key.clone(), e.path.clone(), e.size, e.mtime);
        if self.showing.as_ref() == Some(&id) {
            return;
        }
        self.showing = Some(id);
        self.asked += 1;
        self.turning = None;
        self.free_picture(cx);
        let asked = self.asked;
        if e.dir {
            self.shown = Shown::About(e);
            cx.notify();
            return;
        }
        self.shown = Shown::Loading(e.name.clone());
        cx.notify();
        let colour = crate::settings::prefs(cx).colour;
        let forced = self.forced;
        cx.spawn(async move |this, cx| {
            let shown = cx
                .background_executor()
                .spawn(async move { read(&key, dev, e, colour, forced) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.asked == asked {
                    this.shown = match shown {
                        Shown::Opened(name, opened) => {
                            let (o, sizes, outline) = *opened;
                            let view = cx.new(|cx| PdfView::with(o, sizes, outline, cx));
                            this.view_sub = Some(cx.subscribe(&view, |_, _, _: &PdfPrefs, cx| {
                                cx.emit(PreviewEvent::Prefs)
                            }));
                            Shown::Pdf(name, view)
                        }
                        Shown::ToBytes(e) => {
                            let dev = this.last.as_ref().map(|l| l.1.clone());
                            match dev {
                                Some(dev) => Shown::Bytes(
                                    e.name.clone(),
                                    cx.new(|cx| HexView::new(dev, e.path, e.size, cx)),
                                ),
                                None => Shown::Nothing,
                            }
                        }
                        Shown::ToEpub(e) => match this.last.as_ref().map(|l| l.1.clone()) {
                            Some(dev) => {
                                let view = cx.new(|cx| EpubPeek::new(dev, e.path, e.size, cx));
                                this.view_sub = Some(cx.subscribe(
                                    &view,
                                    |_, _, ev: &EpubPeekEvent, cx| match ev {
                                        EpubPeekEvent::Edit(p) => {
                                            cx.emit(PreviewEvent::EditBook(p.clone()))
                                        }
                                    },
                                ));
                                Shown::Epub(e.name.clone(), view)
                            }
                            None => Shown::Nothing,
                        },
                        Shown::FontBytes(e, bytes) => this.load_font(e, bytes, cx),
                        other => other,
                    };
                    if let Shown::Text { lines, .. } = &this.shown {
                        this.wrapped.reset(lines.len() + 1);
                        let me = cx.entity().downgrade();
                        this.wrapped.set_scroll_handler(move |ev, _, cx| {
                            if ev.visible_range.end + 40 >= ev.count {
                                if let Some(me) = me.upgrade() {
                                    me.update(cx, |p, cx| p.more(cx));
                                }
                            }
                        });
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }
}

pub(super) fn picture_format(name: &str) -> Option<ImageFormat> {
    Some(match ext(name).as_str() {
        "jpg" | "jpeg" => ImageFormat::Jpeg,
        "png" => ImageFormat::Png,
        "gif" => ImageFormat::Gif,
        "webp" => ImageFormat::Webp,
        "bmp" => ImageFormat::Bmp,
        "tif" | "tiff" => ImageFormat::Tiff,
        "svg" => ImageFormat::Svg,
        _ => return None,
    })
}

pub(super) fn ext(name: &str) -> String {
    name.rsplit_once('.')
        .map(|(_, e)| e.to_lowercase())
        .unwrap_or_default()
}

/// Reads what the preview shows of `e`. Slow: on a background thread.
pub(super) fn read(
    key: &str,
    dev: Arc<Device>,
    e: Entry,
    colour: bool,
    forced: Option<As>,
) -> Shown {
    match forced {
        Some(As::Bytes) => return Shown::ToBytes(e),
        Some(As::Zip) => return zip(&dev, e),
        Some(As::Text) => return text(key, &dev, e, colour, true),
        None => {}
    }
    if ZIP_EXTS.contains(&ext(&e.name).as_str()) {
        return zip(&dev, e);
    }
    if ext(&e.name) == "epub" {
        return Shown::ToEpub(e);
    }
    if FONT_EXTS.contains(&ext(&e.name).as_str()) && e.size <= FONT_MAX {
        return match dev.read_range(&e.path, 0, e.size) {
            Ok(b) => match font_data(&e.name, b) {
                Ok(b) => Shown::FontBytes(e, b),
                Err(why) => Shown::Failed(why),
            },
            Err(why) => Shown::Failed(why.to_string()),
        };
    }
    if ext(&e.name) == "pdf" {
        // Without PDFium, it's shown as any other file.
        match PdfView::open(key, dev.clone(), &e.path, e.size, e.mtime) {
            Some(Ok(opened)) => return Shown::Opened(e.name, Box::new(opened)),
            Some(Err(why)) => return Shown::Failed(why),
            None => return Shown::About(e),
        }
    }
    if let Some(format) = picture_format(&e.name) {
        if e.size > thumbs::MAX_SOURCE {
            return Shown::About(e);
        }
        // Big photos come shrunk, as the Tauri app's preview has them (and cached alike).
        let got = if matches!(format, ImageFormat::Svg | ImageFormat::Tiff) {
            dev.read_range(&e.path, 0, e.size)
                .map(|b| (b, format))
                .map_err(|e| e.to_string())
        } else {
            thumbs::fitted(key, &dev, &e.path, e.size, e.mtime).map(|f| match f {
                thumbs::Fitted::Smaller(b, "image/png") => (b, ImageFormat::Png),
                thumbs::Fitted::Smaller(b, _) => (b, ImageFormat::Jpeg),
                thumbs::Fitted::Original(b) => match format {
                    // A GIF too big to hold all its frames decoded stays a still.
                    ImageFormat::Gif => match pictures::still_if_big(&b, pictures::GIF_BUDGET) {
                        Some(png) => (png, ImageFormat::Png),
                        None => (b, format),
                    },
                    _ => (b, format),
                },
            })
        };
        // Its width and height, from the header (a shrunk copy's would be smaller).
        let dims = dev
            .read_range(&e.path, 0, media::HEAD.min(e.size))
            .ok()
            .and_then(|head| media::picture(&head));
        return match got {
            Ok((bytes, format)) => {
                Shown::Picture(e.name, Arc::new(Image::from_bytes(format, bytes)), dims)
            }
            Err(why) => Shown::Failed(why),
        };
    }
    text(key, &dev, e, colour, false)
}

/// A ZIP's contents, from its directory at the end.
pub(super) fn zip(dev: &Device, e: Entry) -> Shown {
    let mut read = |at: u64, len: u64| dev.read_range(&e.path, at, len).map_err(|e| e.to_string());
    match archive::list(e.size, &mut read) {
        Ok(l) => Shown::Zip {
            name: e.name,
            rows: zip_rows(&l.items),
            total: l.total,
        },
        Err(why) => Shown::Failed(why),
    }
}

/// A ZIP's items as a tree: each folder (named in it or only in its items' paths) before what's
/// in it, all by name.
pub(crate) fn zip_rows(items: &[archive::Packed]) -> Vec<ZipRow> {
    use std::collections::BTreeMap;
    // Path parts to (dir, size); folders that are only in paths are added.
    let mut all: BTreeMap<Vec<String>, (bool, u64)> = BTreeMap::new();
    for it in items {
        let parts: Vec<String> = it
            .name
            .split('/')
            .filter(|p| !p.is_empty())
            .map(String::from)
            .collect();
        if parts.is_empty() {
            continue;
        }
        for n in 1..parts.len() {
            all.entry(parts[..n].to_vec()).or_insert((true, 0));
        }
        let me = all.entry(parts).or_insert((it.dir, it.size));
        me.0 |= it.dir;
        if !it.dir {
            me.1 = it.size;
        }
    }
    // Folders first among their neighbours: sort each part by (not a folder, name).
    // Each path with what it sorts by.
    type Keyed = (Vec<(bool, String)>, Vec<String>);
    let mut keys: Vec<Keyed> = all
        .keys()
        .map(|k| {
            let sort = (1..=k.len())
                .map(|n| (!all[&k[..n]].0, k[n - 1].to_lowercase()))
                .collect();
            (sort, k.clone())
        })
        .collect();
    keys.sort();
    keys.into_iter()
        .map(|(_, k)| {
            let (dir, size) = all[&k];
            ZipRow {
                depth: k.len() - 1,
                name: k.last().cloned().unwrap_or_default(),
                dir,
                size,
            }
        })
        .collect()
}

/// What's known about a file the preview doesn't show, or a folder.
pub(super) fn about(e: &Entry, t: Theme) -> gpui::Div {
    // The Info table: a label in the quiet colour, the value beside it, a hairline between.
    let row = |k: &'static str, v: String| {
        div()
            .flex()
            .flex_row()
            .gap_3()
            .py_1p5()
            .border_t_1()
            .border_color(t.line)
            .child(div().w(px(80.)).flex_none().text_color(t.muted).child(k))
            .child(div().flex_1().min_w_0().child(v))
    };
    div()
        .px_4()
        .pb_4()
        .flex()
        .flex_col()
        .child(
            div()
                .flex()
                .items_center()
                .justify_center()
                .h(px(140.))
                .mb_4()
                .rounded(crate::theme::size::r8())
                .bg(t.hover)
                .child(crate::widgets::sized_icon(
                    if e.dir { Icon::Folder } else { Icon::File },
                    32.,
                    if e.dir { t.accent } else { t.subtle },
                )),
        )
        .child(div().pb_2().child(crate::widgets::panel_label("Info", t)))
        .child(row("Kind", folder::kind(e)))
        .when(!e.dir, |d| {
            d.child(row(
                "Size",
                format!("{} ({} bytes)", folder::human_size(e.size), e.size),
            ))
        })
        .child(row("Modified", folder::date(e.mtime)))
}

#[cfg(test)]
mod tests {
    use ferry_core::preview::archive::Packed;

    #[test]
    fn a_zip_lists_as_a_tree_folders_first() {
        let p = |name: &str, size, dir| Packed {
            name: name.into(),
            size,
            dir,
            stored: false,
        };
        // "res/" is named only in its items' paths.
        let rows = super::zip_rows(&[
            p("b.txt", 3, false),
            p("res/x.png", 10, false),
            p("META-INF/", 0, true),
            p("META-INF/MANIFEST.MF", 5, false),
        ]);
        let got: Vec<(usize, &str, bool)> = rows
            .iter()
            .map(|r| (r.depth, r.name.as_str(), r.dir))
            .collect();
        assert_eq!(
            got,
            vec![
                (0, "META-INF", true),
                (1, "MANIFEST.MF", false),
                (0, "res", true),
                (1, "x.png", false),
                (0, "b.txt", false),
            ]
        );
    }
}
