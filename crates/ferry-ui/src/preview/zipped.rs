//! A file inside an archive shown in the preview. Picked in the preview's own listing, it's shown
//! as when the archive is opened as a folder, with the way back to the listing. Picked in the
//! pane's columns, a PDF, video or sound is read in place and a picture into memory.

use super::*;
use ferry_core::preview::{archive::zipped, password};

impl Preview {
    /// The row `at` of the ZIP's tree was clicked: a folder opens or closes, a file is shown.
    pub(super) fn zip_row(&mut self, at: usize, cx: &mut Context<Self>) {
        let Shown::Zip { tree, .. } = &mut self.shown else {
            return;
        };
        let Some(node) = tree.node(at).cloned() else {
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
        let shown = std::mem::replace(&mut self.shown, Shown::Loading(node.name.clone()));
        self.zip_from.push(ZipFrom {
            key: key.clone(),
            dev: dev.clone(),
            zip: zip.clone(),
            shown,
            forced: self.forced.take(),
            context: self.context.take(),
            scroll: std::mem::take(&mut self.tree_scroll),
        });
        self.lang = None;
        self.zip_menu = None;
        let Some(path) = ferry_core::inside::path_in(&zip.path, &node.path) else {
            let f = ZipFile {
                zip,
                path: node.path,
                size: node.size,
                stored: node.stored,
            };
            self.show_unpacked(key, dev, f, cx);
            return;
        };
        self.context = Some(ZipContext::of(&node.path, true));
        let e = Entry {
            name: node.name,
            path,
            dir: false,
            size: node.size,
            mtime: node.mtime,
            hidden: false,
        };
        self.last = Some((key, dev, e));
        self.showing = None;
        self.load(cx);
    }

    /// Shows a file in a ZIP that doesn't open as a folder (a document shown as an archive):
    /// copied out into this run's scratch folder first.
    fn show_unpacked(&mut self, key: String, dev: Arc<Device>, f: ZipFile, cx: &mut Context<Self>) {
        let name = f.path.rsplit('/').next().unwrap_or(&f.path).to_string();
        self.asked += 1;
        self.showing = None;
        self.context = Some(ZipContext::of(&f.path, true));
        self.shown = Shown::Loading(name.clone());
        let id = (key.clone(), f.zip.path.clone(), f.zip.size, f.zip.mtime);
        self.zip_showing = Some((id, format!("{}\n{}", f.path, f.size)));
        self.zip_file = Some((key, dev.clone(), f.clone(), true));
        cx.notify();
        let asked = self.asked;
        cx.spawn(async move |this, cx| {
            let made = cx
                .background_executor()
                .spawn(async move {
                    let dir = ferry_core::inside::scratch().join("preview");
                    zipped::extracted(&dev, &f.zip.path, f.zip.size, &f.path, &dir)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.asked != asked {
                    return;
                }
                match made {
                    Ok(file) => {
                        let e = Entry {
                            name,
                            path: ferry_core::platform::app_path(&file),
                            dir: false,
                            size: std::fs::metadata(&file).map_or(f.size, |m| m.len()),
                            mtime: 0,
                            hidden: false,
                        };
                        let mac = this.media_src.as_ref().map(|m| m.1.clone());
                        let mac = mac.unwrap_or_else(|| {
                            Arc::new(Device::new(Box::new(ferry_core::local::Local)))
                        });
                        this.zip_showing = None;
                        this.last = Some(("pc".into(), mac, e));
                        this.load(cx);
                    }
                    Err(why) => this.shown = Shown::Failed(why),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Reads what's shown again: a file in an archive that's read in place or unpacked first, or
    /// the file itself.
    pub(super) fn again(&mut self, cx: &mut Context<Self>) {
        let inner = self.zip_showing.take().and_then(|_| self.zip_file.clone());
        match inner {
            Some((key, dev, f, true)) => self.show_unpacked(key, dev, f, cx),
            Some((key, dev, f, false)) => {
                self.show_zip_file(key, dev, f, cx);
            }
            None => {
                self.showing = None;
                self.load(cx);
            }
        }
    }

    /// Asks for the password of the archive whose read failed with `why`, then reads it again:
    /// the file in it shown, or the archive's own listing.
    pub(super) fn ask_password(&mut self, why: &str, cx: &mut Context<Self>) {
        let inner = self
            .zip_file
            .as_ref()
            .filter(|_| self.zip_showing.is_some());
        // A locked PDF asks for its own password, an archive for the one of what's in it.
        let pdf = password::asks_for_pdf(why);
        let (dev, path) = match (inner, &self.last) {
            (Some((_, dev, f, _)), _) => {
                let inner = pdf.then_some(&*f.path);
                (dev.clone(), password::place(&f.zip.path, inner))
            }
            (None, Some((_, dev, e))) if pdf => (dev.clone(), e.path.clone()),
            (None, Some((_, dev, e))) => (dev.clone(), locked(&e.path).to_string()),
            (None, None) => return,
        };
        let (me, asked) = (cx.weak_entity(), self.asked);
        crate::ask::password::ask_for(
            dev,
            &path,
            why,
            move |_, cx| {
                let _ = me.update(cx, |this, cx| {
                    // Something else is shown by now.
                    if this.asked == asked {
                        this.again(cx);
                    }
                });
            },
            cx,
        );
    }

    /// ‹ or › (`by` -1 or 1): in a file opened from the preview's listing of an archive, to the
    /// archive's picture, video or sound before or after it; else the pane steps through its
    /// folder.
    pub(super) fn step(&mut self, by: isize, cx: &mut Context<Self>) {
        if self.zip_from_listing() {
            if let Some(at) = self.zip_media_step(by) {
                self.zip_back(cx);
                self.zip_row(at, cx);
            }
            return;
        }
        cx.emit(PreviewEvent::Step(by));
    }

    /// Whether what's shown was opened from the preview's own listing of an archive.
    pub(super) fn zip_from_listing(&self) -> bool {
        self.context.as_ref().is_some_and(|c| c.back)
            && matches!(
                self.zip_from.last(),
                Some(ZipFrom {
                    shown: Shown::Zip { .. },
                    ..
                })
            )
    }

    /// The archive's node `by` media files on from the one shown, in its listing.
    pub(super) fn zip_media_step(&self, by: isize) -> Option<usize> {
        let path = &self.context.as_ref()?.path;
        match self.zip_from.last()? {
            ZipFrom {
                shown: Shown::Zip { tree, .. },
                ..
            } => tree.media_step(path, by),
            _ => None,
        }
    }

    /// Goes back from a file opened from an archive to the archive's listing, as it was left.
    pub(super) fn zip_back(&mut self, cx: &mut Context<Self>) {
        let Some(from) = self.zip_from.pop() else {
            return;
        };
        self.asked += 1;
        self.holding = false;
        self.drop_pending(cx);
        self.free_picture(cx);
        self.colour_jobs.clear();
        self.sel = None;
        self.selecting = false;
        self.find.forget_hits();
        self.view_sub = None;
        self.zip_showing = None;
        self.lang = None;
        let z = &from.zip;
        self.showing = Some((from.key.clone(), z.path.clone(), z.size, z.mtime));
        self.last = Some((from.key, from.dev, from.zip));
        self.shown = from.shown;
        self.forced = from.forced;
        self.context = from.context;
        self.tree_scroll = from.scroll;
        cx.notify();
    }

    /// Tells where the file shown comes from (in a ZIP), or that it isn't from one.
    pub fn set_context(&mut self, context: Option<ZipContext>, cx: &mut Context<Self>) {
        // A file opened from the listing of the one shown keeps its own way back.
        if context.is_some() && !self.zip_from.is_empty() {
            return;
        }
        self.zip_from.clear();
        self.context = context;
        cx.notify();
    }

    /// Shows words in place of a file's preview, with the file's name.
    pub fn say(&mut self, name: String, words: String, cx: &mut Context<Self>) {
        self.showing = None;
        self.last = None;
        self.zip_from.clear();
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
            && ferry_core::preview::media::ffmpeg::available();
        let picture = zipped_picture(&name, f.size);
        if ext(&name) != "pdf" && !media && picture.is_none() {
            return false;
        }
        self.asked += 1;
        self.showing = None;
        self.free_picture(cx);
        self.zip_from.clear();
        self.zip_showing = Some((id, inner));
        self.zip_file = Some((key.clone(), dev.clone(), f.clone(), false));
        self.context = Some(ZipContext::of(&f.path, false));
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
                        this.view_sub = Some(cx.subscribe(&view, Self::pdf_event));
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
            .unwrap_or_else(|| ("pc".into(), dev.clone()));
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

/// An archive's listing a file was opened from, as it was left: what `Preview` had for it.
pub(super) struct ZipFrom {
    key: String,
    dev: Arc<Device>,
    pub zip: Entry,
    shown: Shown,
    forced: Option<As>,
    context: Option<ZipContext>,
    scroll: gpui::UniformListScrollHandle,
}

/// The archive whose password a read of `path` wants: the one it's in, unless it's an archive
/// that can lock its own list of names.
fn locked(path: &str) -> &str {
    if ferry_core::preview::archive::packed::only_read(path) {
        return path;
    }
    ferry_core::inside::split(path).map_or(path, |(archive, _)| archive)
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
