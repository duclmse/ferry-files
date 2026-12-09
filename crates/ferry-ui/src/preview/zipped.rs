//! A file inside a ZIP shown in the preview: a PDF, video or sound read in place, a picture read
//! into memory, and the way back to the ZIP's listing.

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

    /// Asks for the password of the archive whose read failed with `why`, then reads it again:
    /// the file in it shown, or the archive's own listing.
    pub(super) fn ask_password(&mut self, why: &str, cx: &mut Context<Self>) {
        let inner = self
            .zip_showing
            .is_some()
            .then(|| self.zip_file.clone())
            .flatten();
        let (dev, path) = match (&inner, &self.last) {
            (Some((_, dev, f, _)), _) => (dev.clone(), f.zip.path.clone()),
            (None, Some((_, dev, e))) => (dev.clone(), e.path.clone()),
            (None, None) => return,
        };
        let me = cx.weak_entity();
        crate::password_ask::ask_for(
            dev,
            &path,
            why,
            move |_, cx| {
                let _ = me.update(cx, |this, cx| match inner.clone() {
                    Some((key, dev, f, back)) => {
                        this.zip_showing = None;
                        this.show_zip_file(key, dev, f, back, cx);
                    }
                    None => {
                        this.showing = None;
                        this.load(cx);
                    }
                });
            },
            cx,
        );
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

    /// Shows a file packed in a ZIP when it's a kind the preview reads in place (a PDF, a video
    /// or sound stored as it is, a picture): true when it's taken, false when the caller should
    /// unpack it and show that.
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
        let media =
            crate::player::plays(&name) && f.stored && ferry_core::preview::ffmpeg::available();
        let picture = zipped_picture(&name, f.size);
        if ext(&name) != "pdf" && !media && picture.is_none() {
            return false;
        }
        self.asked += 1;
        self.showing = None;
        self.free_picture(cx);
        self.zip_showing = Some((id, inner));
        self.zip_file = Some((key.clone(), dev.clone(), f.clone(), back));
        self.context = Some(ZipContext::of(&f.path, back));
        self.shown = Shown::Loading(name.clone());
        cx.notify();
        let asked = self.asked;
        if media {
            self.play_zipped(dev, f, name, asked, cx);
            return true;
        }
        if let Some(format) = picture {
            self.picture_zipped(dev, f, name, format, asked, cx);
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

    /// Shows the picture `f` from its ZIP, read into memory (its range when it's stored as it
    /// is, else unpacked as it's read): no copy of it is made on the computer.
    fn picture_zipped(
        &mut self,
        dev: Arc<Device>,
        f: ZipFile,
        name: String,
        format: ImageFormat,
        asked: u64,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |this, cx| {
            let shown = cx
                .background_executor()
                .spawn(async move {
                    match zipped::read_inner(
                        &dev,
                        &f.zip.path,
                        f.zip.size,
                        &f.path,
                        thumbs::PREVIEW_MAX,
                    ) {
                        Ok(data) => loading::picture_bytes(name, format, data),
                        Err(why) => Shown::Failed(why),
                    }
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.asked != asked {
                    if let Shown::Picture(_, pic, _) = shown {
                        pic.forget(cx);
                    }
                    return;
                }
                this.fresh_view(cx);
                this.shown = shown;
                cx.notify();
            });
        })
        .detach();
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
                    Ok(None) => Shown::Failed(format!("{name} is compressed in the archive.")),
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

/// The picture type of the file `name` in a ZIP, `size` bytes unpacked, when the preview reads
/// it from the ZIP into memory.
pub fn zipped_picture(name: &str, size: u64) -> Option<ImageFormat> {
    picture_format(name).filter(|_| size <= thumbs::PREVIEW_MAX)
}

impl ZipContext {
    /// For the file `path` in a ZIP.
    pub fn of(path: &str, back: bool) -> Self {
        ZipContext {
            path: path.to_string(),
            back,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_in_a_zip_are_read_in_memory_up_to_a_size() {
        assert_eq!(zipped_picture("a/b.JPG", 1000), Some(ImageFormat::Jpeg));
        assert_eq!(
            zipped_picture("a/b.png", thumbs::MAX_SOURCE + 1),
            Some(ImageFormat::Png)
        );
        assert_eq!(zipped_picture("a/b.png", thumbs::PREVIEW_MAX + 1), None);
        assert_eq!(zipped_picture("a/b.txt", 10), None);
    }
}
