//! The PDFs whose contents or pages are edited in the preview: changes not saved are kept while other
//! files are shown, and what's shown stays when its file is the one just saved.

use super::*;

/// A PDF put away with changes not saved: its name, its reader and what it's followed by.
pub(super) struct KeptPdf {
    name: String,
    view: gpui::Entity<PdfView>,
    sub: Option<gpui::Subscription>,
}

impl Preview {
    /// Puts the PDF shown away, when it has changes not saved.
    pub(super) fn keep_pdf(&mut self, cx: &gpui::App) {
        if let Shown::Pdf(name, view) = &self.shown
            && view.read(cx).unsaved()
            && !self.kept_pdfs.iter().any(|k| k.view == *view)
        {
            self.kept_pdfs.push(KeptPdf {
                name: name.clone(),
                view: view.clone(),
                sub: self.view_sub.take(),
            });
        }
    }

    fn put_back(&mut self, at: usize, cx: &mut Context<Self>) {
        let k = self.kept_pdfs.remove(at);
        self.view_sub = k.sub;
        self.shown = Shown::Pdf(k.name, k.view);
        cx.notify();
    }

    /// Shows `e` as it was put away, if it was and isn't asked for another way.
    pub(super) fn pdf_back(&mut self, key: &str, e: &Entry, cx: &mut Context<Self>) -> bool {
        if self.forced.is_some() || self.context.is_some() {
            return false;
        }
        let Some(at) = (self.kept_pdfs.iter()).position(|k| k.view.read(cx).is_file(key, &e.path))
        else {
            return false;
        };
        self.put_back(at, cx);
        true
    }

    /// Whether `e` is the PDF shown, saved here or with changes not saved: the reader stays.
    pub(super) fn follow_pdf(
        &mut self,
        key: &str,
        dev: &Arc<Device>,
        e: &Entry,
        cx: &mut Context<Self>,
    ) -> bool {
        let Shown::Pdf(_, view) = &self.shown else {
            return false;
        };
        let v = view.read(cx);
        let same = v
            .edited_file()
            .is_some_and(|(_, _, now)| (now.size, now.mtime) == (e.size, e.mtime));
        if self.context.is_some() || !v.is_file(key, &e.path) || !(same || v.unsaved()) {
            return false;
        }
        self.showing = Some((key.into(), e.path.clone(), e.size, e.mtime));
        self.last = Some((key.into(), dev.clone(), e.clone()));
        cx.notify();
        true
    }

    /// The name of a PDF with changes not saved, shown or put away.
    pub fn unsaved_pdf(&self, cx: &gpui::App) -> Option<String> {
        if let Shown::Pdf(name, view) = &self.shown
            && view.read(cx).unsaved()
        {
            return Some(name.clone());
        }
        (self.kept_pdfs.iter())
            .find(|k| k.view.read(cx).unsaved())
            .map(|k| k.name.clone())
    }

    /// Whether the PDF at `path` on the device `key` has changes not saved here.
    pub fn unsaved_at(&self, key: &str, path: &str, cx: &gpui::App) -> bool {
        let shown = match &self.shown {
            Shown::Pdf(_, view) => Some(view),
            _ => None,
        };
        (shown
            .into_iter()
            .chain(self.kept_pdfs.iter().map(|k| &k.view)))
        .any(|v| v.read(cx).unsaved() && v.read(cx).is_file(key, path))
    }

    /// Shows the PDF `unsaved_pdf` names, also when its file is gone or in another folder.
    pub fn show_unsaved_pdf(&mut self, cx: &mut Context<Self>) {
        if matches!(&self.shown, Shown::Pdf(_, v) if v.read(cx).unsaved()) {
            return;
        }
        let Some(at) = (self.kept_pdfs.iter()).position(|k| k.view.read(cx).unsaved()) else {
            return;
        };
        let Some((key, dev, e)) = self.kept_pdfs[at].view.read(cx).edited_file() else {
            return;
        };
        self.show(key, dev, None, cx);
        self.showing = None;
        self.forced = None;
        self.put_back(at, cx);
        // As if picked: `last` is what the preview's title and buttons go by.
        if let Shown::Pdf(_, view) = &self.shown
            && let Some((key, dev, _)) = view.read(cx).edited_file()
        {
            self.showing = Some((key.clone(), e.path.clone(), e.size, e.mtime));
            self.last = Some((key, dev, e));
        }
    }

    /// What the PDF reader says, the one shown or one put away.
    pub(super) fn pdf_event(
        &mut self,
        view: gpui::Entity<PdfView>,
        ev: &PdfEvent,
        cx: &mut Context<Self>,
    ) {
        let on_show = matches!(&self.shown, Shown::Pdf(_, v) if *v == view);
        let file = view.read(cx).edited_file();
        match ev {
            PdfEvent::Prefs => cx.emit(PreviewEvent::Prefs),
            PdfEvent::Made => cx.emit(PreviewEvent::Changed),
            PdfEvent::Saved => {
                if let (true, Some((key, dev, e))) = (on_show, file) {
                    self.showing = Some((key.clone(), e.path.clone(), e.size, e.mtime));
                    self.last = Some((key, dev, e));
                }
                // One saved while put away has nothing left to keep.
                self.kept_pdfs.retain(|k| k.view != view);
                cx.emit(PreviewEvent::Changed);
            }
            PdfEvent::Dropped => {
                // Changed elsewhere meanwhile: read as it is now.
                if let (true, Some((_, _, e)), Some((_, _, now))) = (on_show, file, &self.last)
                    && (e.size, e.mtime) != (now.size, now.mtime)
                {
                    self.showing = None;
                    self.load(cx);
                }
            }
        }
    }
}
