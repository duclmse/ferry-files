//! A file inside a ZIP shown in the preview: a PDF read in place, where it is told from, and the
//! way back to the ZIP's listing.

use super::*;
use ferry_core::preview::zipped;

impl Preview {
    /// The row `at` of the ZIP's tree was clicked: a folder opens or closes, a PDF is shown.
    pub(super) fn zip_row(&mut self, at: usize, cx: &mut Context<Self>) {
        let Shown::Zip { tree, .. } = &mut self.shown else {
            return;
        };
        let Some(node) = tree.nodes.get(at).cloned() else {
            return;
        };
        if node.dir {
            tree.toggle(&node.path);
            cx.notify();
            return;
        }
        let Some((key, dev, zip)) = self.last.clone() else {
            return;
        };
        self.zip_from = Some((key.clone(), dev.clone(), zip.clone()));
        let from = ZipFile {
            zip,
            path: node.path,
            size: node.size,
            stored: node.stored,
        };
        self.show_zip_file(key, dev, from, true, cx);
    }

    /// Goes back from a file opened from the ZIP to the ZIP's listing.
    pub(super) fn zip_back(&mut self, cx: &mut Context<Self>) {
        let Some(from) = self.zip_from.take() else {
            return;
        };
        self.context = None;
        self.last = Some(from);
        self.showing = None;
        self.load(cx);
    }

    /// Tells where the file shown comes from (in a ZIP), or that it isn't from one.
    pub fn set_context(&mut self, context: Option<ZipContext>, cx: &mut Context<Self>) {
        if context.is_none() {
            self.zip_from = None;
        }
        self.context = context;
        cx.notify();
    }

    /// Shows words in place of a file's preview, with the file's name.
    pub fn say(&mut self, name: String, words: String, cx: &mut Context<Self>) {
        self.showing = None;
        self.last = None;
        self.asked += 1;
        self.free_picture(cx);
        self.shown = Shown::Message(name, words);
        cx.notify();
    }

    /// Shows a file packed in a ZIP when it's a kind the preview reads in place (a PDF): true
    /// when it's taken, false when the caller should unpack it and show that.
    pub fn show_zip_file(
        &mut self,
        key: String,
        dev: Arc<Device>,
        f: ZipFile,
        back: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        let name = f.path.rsplit('/').next().unwrap_or(&f.path).to_string();
        let id = (key.clone(), f.zip.path.clone(), f.zip.size, f.zip.mtime);
        let inner = format!("{}\n{}", f.path, f.size);
        if self.zip_showing.as_ref() == Some(&(id.clone(), inner.clone())) {
            return true;
        }
        // A video or sound stored as it is plays in place; one that's compressed is unpacked by
        // the caller.
        let media = crate::player::plays(&name)
            && f.stored
            && ferry_core::preview::ffmpeg::tools().is_some();
        if ext(&name) != "pdf" && !media {
            return false;
        }
        self.asked += 1;
        self.showing = None;
        self.free_picture(cx);
        self.zip_showing = Some((id, inner));
        self.context = Some(ZipContext::of(&f.zip.name, &f.path, back));
        self.shown = Shown::Loading(name.clone());
        cx.notify();
        let asked = self.asked;
        if media {
            self.play_zipped(dev, f, name, asked, cx);
            return true;
        }
        cx.spawn(async move |this, cx| {
            let opened = cx
                .background_executor()
                .spawn(async move {
                    PdfView::open_in(
                        &key,
                        dev,
                        &f.zip.path,
                        f.zip.size,
                        f.zip.mtime,
                        Some(&f.path),
                    )
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.asked != asked {
                    return;
                }
                this.shown = match opened {
                    Some(Ok((o, sizes, outline))) => {
                        let view = cx.new(|cx| PdfView::with(o, sizes, outline, cx));
                        this.view_sub = Some(cx.subscribe(&view, |_, _, _: &PdfPrefs, cx| {
                            cx.emit(PreviewEvent::Prefs)
                        }));
                        Shown::Pdf(name, view)
                    }
                    Some(Err(why)) => Shown::Failed(why),
                    None => Shown::Message(name, "PDFium isn't there to read the PDF.".into()),
                };
                cx.notify();
            });
        })
        .detach();
        true
    }

    /// Plays the video or sound `f`, stored as it is in its ZIP, from where it lies in the ZIP.
    fn play_zipped(
        &mut self,
        dev: Arc<Device>,
        f: ZipFile,
        name: String,
        asked: u64,
        cx: &mut Context<Self>,
    ) {
        let (src, mac) = self
            .media_src
            .clone()
            .unwrap_or_else(|| ("mac".into(), dev.clone()));
        cx.spawn(async move |this, cx| {
            let span = {
                let (dev, zip, inner) = (dev.clone(), f.zip.clone(), f.path.clone());
                cx.background_executor()
                    .spawn(async move { zipped::stored_span(&dev, &zip.path, zip.size, &inner) })
                    .await
            };
            let _ = this.update(cx, |this, cx| {
                if this.asked != asked {
                    return;
                }
                this.shown = match span {
                    Ok(Some((at, len))) => {
                        let m = crate::player::Media {
                            dev,
                            path: f.zip.path.clone(),
                            size: len,
                            mtime: f.zip.mtime,
                            on_computer: false,
                            name,
                            src,
                            mac,
                            part: Some((at, len)),
                        };
                        this.player_for(m, cx)
                    }
                    Ok(None) => Shown::Failed(format!("{name} is compressed in the ZIP.")),
                    Err(why) => Shown::Failed(why),
                };
                cx.notify();
            });
        })
        .detach();
    }
}

/// A file packed in a ZIP: the ZIP, the file's full name in it, its unpacked size, and whether
/// it's stored as it is.
#[derive(Clone)]
pub struct ZipFile {
    pub zip: Entry,
    pub path: String,
    pub size: u64,
    pub stored: bool,
}

impl ZipContext {
    /// "In a ZIP · name/folder" and the file's inner path, for the file `path` in the ZIP `zip`.
    pub fn of(zip: &str, path: &str, back: bool) -> Self {
        let folder = path.rsplit_once('/').map(|(d, _)| d).unwrap_or("");
        ZipContext {
            line: format!(
                "In a ZIP · {zip}{}{folder}",
                if folder.is_empty() { "" } else { "/" }
            ),
            path: path.to_string(),
            back,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_context_names_the_zip_and_folder() {
        let c = ZipContext::of("a.zip", "docs/deep/x.pdf", false);
        assert_eq!(c.line, "In a ZIP · a.zip/docs/deep");
        assert_eq!(c.path, "docs/deep/x.pdf");
        assert_eq!(
            ZipContext::of("a.zip", "x.pdf", true).line,
            "In a ZIP · a.zip"
        );
    }
}
