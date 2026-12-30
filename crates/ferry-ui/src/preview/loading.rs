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
        self.showing = Some(id.clone());
        self.asked += 1;
        // Another file was picked meanwhile.
        self.look = self.look.take().filter(|(path, _)| *path == e.path);
        if let Some(stop) = self.dir_stop.take() {
            stop.store(true, std::sync::atomic::Ordering::Relaxed);
            // Stopped part way, it's counted again when asked.
            if matches!(
                self.dir_size,
                Some((_, None | Some(Counted { more: true, .. })))
            ) {
                self.dir_size = None;
            }
        }
        self.colour_jobs.clear();
        self.turning = None;
        self.sel = None;
        self.selecting = false;
        self.find.forget_hits();
        self.drop_pending(cx);
        self.sharp = Sharp::No;
        let asked = self.asked;
        // A picture stays on show while the next one is read and decoded.
        let picture_next = !e.dir && (is_picture(&e.name) || self.forced == Some(As::Picture));
        self.holding = self.hold_ok && picture_next && matches!(self.shown, Shown::Picture(..));
        if !self.holding {
            self.free_picture(cx);
        }
        if e.dir {
            self.shown = Shown::About(e.clone());
            self.list_folder(&key, &e, cx);
            self.load_thumb(e, cx);
            cx.notify();
            return;
        }
        if picture_next
            && self.forced.is_none()
            && let Some((image, dims)) = self.ahead.get(&id)
        {
            self.picture_ready(Shown::Picture(e.name.clone(), image, dims), cx);
            return;
        }
        if self.pdf_back(&key, &e, cx) {
            self.look_now(cx);
            return;
        }
        if !self.holding {
            self.shown = Shown::Loading(e.name.clone());
        }
        cx.notify();
        let colour = crate::settings::prefs(cx).colour;
        let forced = self.forced;
        cx.spawn(async move |this, cx| {
            let shown = cx
                .background_executor()
                .spawn(async move { read(&key, dev, e, colour, forced) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.asked != asked {
                    return;
                }
                if let Shown::Picture(_, image, dims) = &shown {
                    if let Some(id) = this.showing.clone() {
                        this.keep_ahead(id, (image.clone(), *dims), cx);
                    }
                    this.picture_ready(shown, cx);
                    return;
                }
                // Not a picture after all (or it failed): the one kept on show goes.
                if std::mem::take(&mut this.holding) {
                    this.free_picture(cx);
                }
                if matches!(shown, Shown::Zip { .. } | Shown::Index { .. }) {
                    this.tree_scroll = Default::default();
                }
                this.shown = match shown {
                    Shown::Opened(name, opened) => {
                        let (o, sizes, outline) = *opened;
                        let view = cx.new(|cx| PdfView::with(o, sizes, outline, cx));
                        this.view_sub = Some(cx.subscribe(&view, Self::pdf_event));
                        // Not a copy of one packed in an archive.
                        if this.edits_pdf
                            && this.context.is_none()
                            && let Some((key, dev, e)) = this.last.clone()
                        {
                            view.update(cx, |v, _| v.allow_edits(key, dev, e));
                        }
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
                                    EpubPeekEvent::Prefs => cx.emit(PreviewEvent::Prefs),
                                },
                            ));
                            Shown::Epub(e.name.clone(), view)
                        }
                        None => Shown::Nothing,
                    },
                    Shown::ToOffice(name, parsed) => office::built(name, *parsed, cx),
                    Shown::ToPatch(name, d) => this.built_diff(name, *d, cx),
                    Shown::ToPlayer(e) => this.open_player(e, cx),
                    Shown::FontBytes(e, bytes) => this.load_font(e, bytes, cx),
                    other => other,
                };
                this.index_rest(cx);
                this.look_now(cx);
                if let Shown::Text { lines, .. } = &this.shown {
                    this.wrapped.reset(lines.len() + 1);
                    this.text_shown(cx);
                    this.find_again(cx);
                    let me = cx.entity().downgrade();
                    this.wrapped.set_scroll_handler(move |ev, _, cx| {
                        if ev.visible_range.end + 40 >= ev.count
                            && let Some(me) = me.upgrade()
                        {
                            me.update(cx, |p, cx| p.more(cx));
                        }
                    });
                }
                if let Shown::About(e) = &this.shown {
                    let e = e.clone();
                    this.load_thumb(e, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// A picture is read: shown at once, or (while another is on show) when it's decoded.
    pub(super) fn picture_ready(&mut self, shown: Shown, cx: &mut Context<Self>) {
        if self.holding {
            self.next_pic = Some(Pending {
                shown,
                keep_view: false,
                sharp: false,
            });
        } else {
            // Not after the last one's view: that was kept through the loading, clamped to it.
            self.fresh_view(cx);
            self.free_picture(cx);
            self.shown = shown;
            self.read_ahead(cx);
        }
        cx.notify();
    }

    /// Forgets a picture waiting to be decoded, freeing it.
    pub(super) fn drop_pending(&mut self, cx: &mut gpui::App) {
        if let Some(Pending {
            shown: Shown::Picture(_, pic, _),
            ..
        }) = self.next_pic.take()
        {
            pic.forget(cx);
            // Pushed out of `ahead` while it waited (`keep_ahead` left it): freed now, unless
            // it's the one on show.
            if let Pic::Pixels(r) = &pic {
                let shown = matches!(&self.shown, Shown::Picture(_, p, _) if p.is_pixels(r));
                if !shown && !self.ahead.holds(|(p, _)| p.is_pixels(r)) {
                    self.doomed.push(r.clone());
                }
            }
        }
    }

    /// Reads the pictures next to this one ahead, one after the other, and keeps the last three.
    pub(super) fn read_ahead(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.shown, Shown::Picture(..)) || self.holding || self.reading_ahead {
            return;
        }
        let Some((key, dev, _)) = self.last.clone() else {
            return;
        };
        let wanted: Vec<Entry> = self
            .near
            .iter()
            .filter(|e| {
                !e.dir
                    && (e.size <= thumbs::MAX_SOURCE || is_raw(&e.name))
                    && is_picture(&e.name)
                    && !self
                        .ahead
                        .has(&(key.clone(), e.path.clone(), e.size, e.mtime))
            })
            .cloned()
            .collect();
        if wanted.is_empty() {
            return;
        }
        self.reading_ahead = true;
        let asked = self.asked;
        cx.spawn(async move |this, cx| {
            for e in wanted {
                let (k, d, e2) = (key.clone(), dev.clone(), e.clone());
                let got = cx
                    .background_executor()
                    .spawn(async move {
                        let format = picture_format(&e2.name).unwrap_or(ImageFormat::Jpeg);
                        if is_heif(&e2.name) {
                            heif(&k, &d, e2)
                        } else {
                            picture(&k, &d, e2, format)
                        }
                    })
                    .await;
                let id = (key.clone(), e.path.clone(), e.size, e.mtime);
                let go = this
                    .update(cx, |this, cx| {
                        // Another picture came up meanwhile: what's next to it is wanted now.
                        let same = this.asked == asked;
                        if let Shown::Picture(_, image, dims) = got {
                            this.keep_ahead(id, (image, dims), cx);
                        }
                        same
                    })
                    .unwrap_or(false);
                if !go {
                    break;
                }
            }
            let _ = this.update(cx, |this, cx| {
                this.reading_ahead = false;
                this.read_ahead(cx);
            });
        })
        .detach();
    }

    /// The picture at its own size (not the shrunk copy), for zooming in past that; it replaces
    /// the one shown once decoded.
    pub(super) fn want_original(&mut self, cx: &mut Context<Self>) {
        let Some((_, dev, e)) = self.last.clone() else {
            return;
        };
        let Shown::Picture(_, _, dims) = &self.shown else {
            return;
        };
        let dims = *dims;
        let big = dims.is_some_and(|(w, h)| w as u64 * h as u64 > MAX_PIXELS);
        if big
            || (e.size > thumbs::PREVIEW_MAX && !is_raw(&e.name))
            || matches!(
                picture_format(&e.name),
                Some(ImageFormat::Svg | ImageFormat::Gif | ImageFormat::Tiff)
            )
        {
            self.sharp = Sharp::Yes;
            return;
        }
        self.sharp = Sharp::Loading;
        let asked = self.asked;
        cx.spawn(async move |this, cx| {
            let name = e.name.clone();
            let got = cx
                .background_executor()
                .spawn(async move { read_original(&dev, &e) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.asked != asked {
                    return;
                }
                match got {
                    Ok(pic) => {
                        this.next_pic = Some(Pending {
                            shown: Shown::Picture(name, pic, dims),
                            keep_view: true,
                            sharp: true,
                        });
                    }
                    // It stays as it is.
                    Err(_) => this.sharp = Sharp::Yes,
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The thumbnail for the card of a folder or a file not shown, when there's one (made as the
    /// pane's tiles are).
    /// Lists what folder `e` holds itself, for its card: on this computer, not in an archive.
    fn list_folder(&mut self, key: &str, e: &Entry, cx: &mut Context<Self>) {
        if key != "pc" || ferry_core::inside::is_inside(&e.path) {
            self.dir_kids = None;
            return;
        }
        let (asked, path, dir) = (
            self.asked,
            e.path.clone(),
            ferry_core::platform::native(&e.path),
        );
        cx.spawn(async move |this, cx| {
            let kids = cx
                .background_executor()
                .spawn(async move { ferry_core::settings::folder_children(&dir) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.asked == asked {
                    this.dir_kids = kids.map(|k| (path, k));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Counts the files in the folder shown, at any depth, and their bytes, when its card's
    /// button asks: a large folder takes every core for a while. Stopped when something else
    /// is shown; one counted stays counted while it's the last.
    pub(super) fn count_size(&mut self, cx: &mut Context<Self>) {
        let Some((key, _, e)) = self.last.clone() else {
            return;
        };
        if !e.dir
            || key != "pc"
            || ferry_core::inside::is_inside(&e.path)
            || self.dir_size.as_ref().is_some_and(|(p, _)| *p == e.path)
        {
            return;
        }
        self.dir_size = Some((e.path.clone(), None));
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        self.dir_stop = Some(stop.clone());
        let (path, dir) = (e.path.clone(), ferry_core::platform::native(&e.path));
        let (tx, mut rx) = futures::channel::mpsc::unbounded::<Counted>();
        let counting = cx.background_executor().spawn(async move {
            let first = |(files, bytes)| {
                let _ = tx.unbounded_send(Counted {
                    files,
                    bytes,
                    more: true,
                });
            };
            let size = ferry_core::settings::folder_size_indexed_or_stop(&dir, &stop, first);
            if let Some((files, bytes)) = size {
                let _ = tx.unbounded_send(Counted {
                    files,
                    bytes,
                    more: false,
                });
            }
        });
        cx.spawn(async move |this, cx| {
            use futures::StreamExt;
            while let Some(c) = rx.next().await {
                let _ = this.update(cx, |this, cx| {
                    if let Some((p, counted)) = this.dir_size.as_mut()
                        && *p == path
                    {
                        *counted = Some(c);
                        cx.notify();
                    }
                });
            }
            counting.await;
        })
        .detach();
        cx.notify();
    }

    pub(super) fn load_thumb(&mut self, e: Entry, cx: &mut Context<Self>) {
        let Some((key, dev, _)) = self.last.clone() else {
            return;
        };
        let system = key == "pc"
            && !ferry_core::inside::is_inside(&e.path)
            && ferry_core::platform::SYSTEM_THUMBS;
        let wanted = system || (!e.dir && thumbs::wanted(&e.path, e.size));
        let allowed = key == "pc" || crate::settings::prefs_ref(cx).phone_thumbs;
        if !wanted || !allowed || self.about_thumb.as_ref().is_some_and(|t| t.0 == e.path) {
            return;
        }
        let (asked, svg) = (self.asked, cx.svg_renderer());
        cx.spawn(async move |this, cx| {
            let path = e.path.clone();
            let made = cx
                .background_executor()
                .spawn(async move {
                    thumb_image(&key, &dev, &e).and_then(|i| i.to_image_data(svg).ok())
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.asked == asked
                    && let Some(r) = made
                {
                    this.about_thumb = Some((path, r));
                    cx.notify();
                }
            });
        })
        .detach();
    }
}

/// A file's thumbnail, from the cache or made (as the pane's tiles are), for GPUI to decode
/// (`to_image_data`).
pub(super) fn thumb_image(key: &str, dev: &Device, e: &Entry) -> Option<Image> {
    let t = match thumbs::cached(key, &e.path, e.size, e.mtime) {
        Some(t) => t,
        None => thumbs::make(key, dev, &e.path, e.size, e.mtime).unwrap_or(thumbs::Thumb::None),
    };
    match t {
        thumbs::Thumb::Image(bytes, mime) => {
            let format = if mime == "image/png" {
                ImageFormat::Png
            } else {
                ImageFormat::Jpeg
            };
            Some(Image::from_bytes(format, bytes))
        }
        thumbs::Thumb::None => None,
    }
}

/// The most pixels a picture is loaded at its own size with (about 400 MB decoded).
pub(super) const MAX_PIXELS: u64 = 100_000_000;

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
        Some(As::Text) => return text(&dev, e, colour, true),
        Some(As::Picture) => return by_content(key, &dev, e),
        Some(As::Table) => return office::table(&dev, &e),
        Some(As::Video) if ferry_core::preview::media::ffmpeg::available() => {
            return Shown::ToPlayer(e);
        }
        Some(As::Video) => return Shown::NoFfmpeg(e),
        Some(As::Patch) => {
            return match diffs::read_patch(&dev, &e, true) {
                Some(shown) => shown,
                None => text(&dev, e, colour, true),
            };
        }
        None => {}
    }
    if crate::db::is_index(&e.name) {
        return tree::index(key, &dev, e);
    }
    if is_zip(&e.name) {
        return zip(&dev, e);
    }
    if is_epub(&e.name) {
        return Shown::ToEpub(e);
    }
    if let Some(shown) = office::read(&dev, &e) {
        return shown;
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
    if crate::player::plays(&e.name)
        && (ext(&e.name) != "ts" || media_view::is_transport_stream(&dev, &e))
    {
        return if ferry_core::preview::media::ffmpeg::available() {
            Shown::ToPlayer(e)
        } else {
            Shown::NoFfmpeg(e)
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
    if is_heif(&e.name) {
        return heif(key, &dev, e);
    }
    if let Some(shown) = diffs::read_patch(&dev, &e, false) {
        return shown;
    }
    if let Some(format) = picture_format(&e.name) {
        return picture(key, &dev, e, format);
    }
    if is_raw(&e.name) {
        return picture(key, &dev, e, ImageFormat::Jpeg);
    }
    text(&dev, e, colour, false)
}

/// A picture file as `format`: shrunk when big (cached), with its size from the header.
pub(super) fn picture(key: &str, dev: &Device, e: Entry, format: ImageFormat) -> Shown {
    // A RAW file's embedded JPEG is read alone, whatever the file's size.
    if e.size > thumbs::PREVIEW_MAX && !is_raw(&e.name) {
        return Shown::About(e);
    }
    // Big photos come shrunk (and cached); all come decoded here, off the UI thread, but those GPUI
    // draws itself. The file is read once: its width and height come from the same bytes (a shrunk
    // copy's would be smaller).
    let got = if matches!(format, ImageFormat::Svg | ImageFormat::Tiff) {
        dev.read_range(&e.path, 0, e.size)
            .map(|b| {
                let dims = media::picture(&b[..b.len().min(media::HEAD as usize)]);
                (Pic::file(format, b), dims)
            })
            .map_err(|e| e.to_string())
    } else {
        thumbs::fitted(key, dev, &e.path, e.size, e.mtime)
            .map(|(f, dims)| (pic_of_fit(format, f), dims))
    };
    match got {
        Ok((pic, dims)) => Shown::Picture(e.name, pic, dims),
        Err(why) => Shown::Failed(why),
    }
}

/// A picture as `fitted` (or `fit_bytes`) gives it, ready for GPUI.
fn pic_of_fit(format: ImageFormat, f: thumbs::Fit) -> Pic {
    match f {
        thumbs::Fit::Pixels(px) => Pic::pixels(px),
        thumbs::Fit::File(b) => match format {
            // A GIF too big to hold all its frames decoded stays a still.
            ImageFormat::Gif => match pictures::still_if_big(&b, pictures::GIF_BUDGET) {
                Some(png) => Pic::decoded(ImageFormat::Png, png),
                None => Pic::file(format, b),
            },
            _ => Pic::decoded(format, b),
        },
    }
}

/// The picture `name` from its bytes `data` (one read from inside a ZIP), as `picture` shows a
/// file: shrunk when big, with its size from the header.
pub(super) fn picture_bytes(name: String, format: ImageFormat, data: Vec<u8>) -> Shown {
    let head = &data[..(media::HEAD as usize).min(data.len())];
    let dims = media::picture(head);
    let pic = if matches!(format, ImageFormat::Svg | ImageFormat::Tiff) {
        Pic::file(format, data)
    } else {
        pic_of_fit(format, thumbs::fit_bytes(data))
    };
    Shown::Picture(name, pic, dims)
}

/// The picture type a file's first bytes say it is.
pub(super) fn content_format(head: &[u8]) -> Option<ImageFormat> {
    use image::ImageFormat as F;
    if let Ok(f) = image::guess_format(head) {
        return match f {
            F::Png => Some(ImageFormat::Png),
            F::Jpeg => Some(ImageFormat::Jpeg),
            F::Gif => Some(ImageFormat::Gif),
            F::WebP => Some(ImageFormat::Webp),
            F::Bmp => Some(ImageFormat::Bmp),
            F::Tiff => Some(ImageFormat::Tiff),
            _ => None,
        };
    }
    let start = &head[..head.len().min(2048)];
    let text = String::from_utf8_lossy(start);
    text.contains("<svg").then_some(ImageFormat::Svg)
}

/// A file shown as a picture whatever its name, by what's in it.
fn by_content(key: &str, dev: &Device, e: Entry) -> Shown {
    if e.size > thumbs::PREVIEW_MAX {
        return Shown::Failed("Too big to show as a picture.".into());
    }
    let head = match dev.read_range(&e.path, 0, media::HEAD.min(e.size)) {
        Ok(h) => h,
        Err(why) => return Shown::Failed(why.to_string()),
    };
    match content_format(&head) {
        Some(f) => picture(key, dev, e, f),
        None if head.get(4..8) == Some(b"ftyp") => heif(key, dev, e),
        None => Shown::Failed("This file isn't a picture Ferry can show.".into()),
    }
}

/// A HEIC, HEIF or AVIF photo, decoded by ffmpeg when there's one (else the card), shrunk by
/// it to fit. The computer's is read by ffmpeg where it is; only its head is read here, for its
/// size.
pub(super) fn heif(key: &str, dev: &Device, e: Entry) -> Shown {
    if e.size > thumbs::PREVIEW_MAX || !ferry_core::preview::media::ffmpeg::available() {
        return Shown::About(e);
    }
    let local = key == "pc" && !ferry_core::inside::is_inside(&e.path);
    let data = match dev.read_range(
        &e.path,
        0,
        if local {
            media::HEAD.min(e.size)
        } else {
            e.size
        },
    ) {
        Ok(d) => d,
        Err(why) => return Shown::Failed(why.to_string()),
    };
    let dims = media::picture(&data[..data.len().min(media::HEAD as usize)]);
    let native = ferry_core::platform::native(&e.path);
    let photo = if local {
        thumbs::Photo::File(&native)
    } else {
        thumbs::Photo::Bytes(&data)
    };
    match thumbs::heif_still(photo, Some(thumbs::FIT)) {
        Some(bmp) => Shown::Picture(e.name, Pic::decoded(ImageFormat::Bmp, bmp), dims),
        None => Shown::About(e),
    }
}

/// The picture at its own size, upright, and its type.
fn read_original(dev: &Device, e: &Entry) -> Result<Pic, String> {
    if is_heif(&e.name) {
        let data;
        let native = ferry_core::platform::native(&e.path);
        let photo = if dev.kind() == "pc" && !ferry_core::inside::is_inside(&e.path) {
            thumbs::Photo::File(&native)
        } else {
            data = dev
                .read_range(&e.path, 0, e.size)
                .map_err(|e| e.to_string())?;
            thumbs::Photo::Bytes(&data)
        };
        let bmp = thumbs::heif_still(photo, Some(thumbs::SIDE_MAX)).ok_or("Couldn't decode it.")?;
        return Ok(Pic::file(ImageFormat::Bmp, bmp));
    }
    let kind = |b: &[u8]| {
        content_format(&b[..b.len().min(media::HEAD as usize)])
            .or_else(|| picture_format(&e.name))
            .ok_or_else(|| "Not a picture.".to_string())
    };
    // No bigger than a GPU draws: a panorama 40000 pixels wide would vanish.
    match thumbs::original(dev, &e.path, e.size, thumbs::SIDE_MAX)? {
        thumbs::Fit::Pixels(px) => Ok(Pic::pixels(px)),
        thumbs::Fit::File(b) => {
            let f = kind(&b)?;
            Ok(Pic::file(f, b))
        }
    }
}

/// A ZIP's contents, from its directory at the end; a RAR's, 7z's or tar's (`packed`) too.
pub(super) fn zip(dev: &Device, e: Entry) -> Shown {
    match ferry_core::preview::archive::zipped::list(dev, &e.path, e.size) {
        Ok(l) => Shown::Zip {
            name: e.name,
            tree: ZipTree::new(&l.items, l.total, e.size),
        },
        Err(why) => Shown::Failed(why),
    }
}

/// What's known about a file the preview doesn't show, or a folder.
/// `dir` is a folder's own items, said, and its size or the button that counts it; either may
/// not be known yet.
pub(super) fn about(
    e: &Entry,
    thumb: Option<Arc<gpui::RenderImage>>,
    dir: (Option<String>, Option<gpui::AnyElement>),
    t: Theme,
) -> gpui::Div {
    let (dir_kids, dir_size) = dir;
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
                .overflow_hidden()
                .map(|d| match thumb {
                    Some(r) => d.child(img(r).size_full().object_fit(ObjectFit::Contain)),
                    None => d.child(crate::widgets::sized_icon(
                        if e.dir { Icon::Folder } else { Icon::File },
                        32.,
                        if e.dir { t.accent } else { t.subtle },
                    )),
                }),
        )
        .child(div().pb_2().child(crate::widgets::panel_label("Info", t)))
        .child(row("Kind", folder::kind(e)))
        .when(!e.dir, |d| {
            d.child(row(
                "Size",
                format!("{} ({} bytes)", folder::human_size(e.size), e.size),
            ))
        })
        .when_some(dir_kids, |d, kids| d.child(row("Contains", kids)))
        .when_some(dir_size, |d, size| {
            d.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_3()
                    .py_1p5()
                    .border_t_1()
                    .border_color(t.line)
                    .child(
                        div()
                            .w(px(80.))
                            .flex_none()
                            .text_color(t.muted)
                            .child("Size"),
                    )
                    .child(div().flex_1().min_w_0().child(size)),
            )
        })
        .child(row("Modified", folder::date(e.mtime)))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A camera's RAW file shows as the picture inside it, read where it is, with its size,
    /// however big the file is.
    #[test]
    fn a_raw_file_shows_its_embedded_jpeg() {
        let mut jpeg = std::io::Cursor::new(Vec::new());
        image::RgbImage::from_fn(400, 300, |x, y| {
            image::Rgb([x as u8, y as u8, (x ^ y) as u8])
        })
        .write_to(&mut jpeg, image::ImageFormat::Jpeg)
        .unwrap();
        let jpeg = jpeg.into_inner();
        // A little-endian TIFF: one directory, upright (so nothing is cached: ferry-core's tests
        // turn one) and the JPEG's place.
        let at = 8 + 2 + 3 * 12 + 4u32;
        let mut f = b"II*\0\x08\0\0\0\x03\0".to_vec();
        for (tag, kind, v) in [
            (0x0112u16, 3u16, 1u32),
            (0x0201, 4, at),
            (0x0202, 4, jpeg.len() as u32),
        ] {
            f.extend(tag.to_le_bytes());
            f.extend(kind.to_le_bytes());
            f.extend(1u32.to_le_bytes());
            f.extend(v.to_le_bytes());
        }
        f.extend([0; 4]);
        f.extend(&jpeg);
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("DSC_1.NEF");
        std::fs::write(&file, &f).unwrap();
        let dev = Arc::new(Device::new(Box::new(ferry_core::local::Local)));
        let e = Entry {
            name: "DSC_1.NEF".into(),
            path: ferry_core::platform::app_path(&file),
            dir: false,
            size: thumbs::PREVIEW_MAX + 1,
            mtime: 1,
            hidden: false,
        };
        assert!(is_picture(&e.name) && picture_format(&e.name).is_none());
        let key = format!("test-raw-{}", std::process::id());
        match read(&key, dev, e, false, None) {
            Shown::Picture(name, _, dims) => {
                assert_eq!((name.as_str(), dims), ("DSC_1.NEF", Some((400, 300))))
            }
            _ => panic!("not shown as a picture"),
        }
    }

    #[test]
    fn a_picture_from_its_bytes_is_shrunk_when_big_and_keeps_its_size() {
        let png = |w, h| {
            let mut out = std::io::Cursor::new(Vec::new());
            image::RgbaImage::new(w, h)
                .write_to(&mut out, image::ImageFormat::Png)
                .unwrap();
            out.into_inner()
        };
        let Shown::Picture(name, pic, dims) =
            picture_bytes("big.png".into(), ImageFormat::Png, png(5000, 40))
        else {
            panic!("not a picture");
        };
        assert_eq!((name.as_str(), dims), ("big.png", Some((5000, 40))));
        let wide = |pic: &Pic| match pic {
            Pic::Pixels(r) => r.size(0).width.0,
            Pic::File(_) => panic!("not decoded"),
        };
        assert!(wide(&pic) < 5000, "a big one comes shrunk");
        let Shown::Picture(_, pic, dims) =
            picture_bytes("s.png".into(), ImageFormat::Png, png(20, 10))
        else {
            panic!("not a picture");
        };
        assert_eq!(dims, Some((20, 10)));
        assert_eq!(wide(&pic), 20, "a small one keeps its size");
    }
}
