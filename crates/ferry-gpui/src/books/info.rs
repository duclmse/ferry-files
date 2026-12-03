//! A book's info: title, authors and cover, read from the book and applied back to it.

use super::*;

impl BookView {
    pub(super) fn open_meta(&mut self, cx: &mut Context<Self>) {
        let Some(book) = self.book.clone() else {
            return;
        };
        let m = book.borrow().meta().unwrap_or_default();
        let field = |text: &str, cx: &mut Context<Self>| {
            cx.new(|cx| TextField::new(text, text.len()..text.len(), cx))
        };
        self.meta = vec![
            ("Title", field(&m.title, cx)),
            (
                "Authors (semicolon between)",
                field(&m.creators.join("; "), cx),
            ),
            ("Language", field(&m.language, cx)),
            ("Publisher", field(&m.publisher, cx)),
            ("Date", field(&m.date, cx)),
            (
                "Subjects (comma or semicolon between)",
                field(&m.subjects.join(", "), cx),
            ),
            ("Description", field(&m.description, cx)),
        ];
        self.read_cover();
    }

    /// The cover picture and the counts, read from the book again.
    pub(super) fn read_cover(&mut self) {
        let Some(book) = self.book.clone() else {
            return;
        };
        let b = book.borrow();
        self.cover = b.cover_path().and_then(|p| {
            let f = crate::epub_peek::picture_format(media_guess(&p))?;
            Some(Arc::new(gpui::Image::from_bytes(f, b.file(&p)?.to_vec())))
        });
        self.stats = b.stats().ok();
    }

    /// Replace cover…: an image picked on the computer becomes the cover.
    pub(super) fn pick_cover(&mut self, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Use as the cover".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(files))) = picked.await else {
                return;
            };
            let Some(file) = files.into_iter().next() else {
                return;
            };
            let read = cx
                .background_executor()
                .spawn({
                    let file = file.clone();
                    async move { std::fs::read(&file) }
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                let Some(book) = this.book.clone() else {
                    return;
                };
                let ext = file
                    .extension()
                    .map(|x| x.to_string_lossy().to_lowercase())
                    .unwrap_or_default();
                let done = match read {
                    Ok(data) => book
                        .borrow_mut()
                        .set_cover(data, &ext)
                        .map_err(|e| e.to_string()),
                    Err(e) => Err(format!("Couldn't read {}: {e}", file.display())),
                };
                this.note = Some(match done {
                    Ok(()) => (
                        "Cover changed in the book. Save the book to write it.".into(),
                        false,
                    ),
                    Err(e) => (e, true),
                });
                this.read_cover();
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn apply_meta(&mut self, cx: &mut Context<Self>) {
        let Some(book) = self.book.clone() else {
            return;
        };
        let get = |i: usize| {
            self.meta
                .get(i)
                .map_or(String::new(), |f| f.1.read(cx).text().trim().to_string())
        };
        // As in Library and the Tauri app: an author's name may hold a comma ("Smith, Ann"), so
        // authors are split at semicolons; subjects at either.
        let list = |s: String, commas: bool| -> Vec<String> {
            s.split(|c| c == ';' || (commas && c == ','))
                .map(|x| x.trim().to_string())
                .filter(|x| !x.is_empty())
                .collect()
        };
        let old = book.borrow().meta().unwrap_or_default();
        let m = Meta {
            title: get(0),
            creators: list(get(1), false),
            language: get(2),
            publisher: get(3),
            date: get(4),
            subjects: list(get(5), true),
            description: get(6),
            ..old
        };
        let r = book.borrow_mut().set_meta(&m);
        self.note = Some(match r {
            Ok(()) => (
                "Changed in the book. Save the book to write it.".into(),
                false,
            ),
            Err(e) => (e.to_string(), true),
        });
        cx.notify();
    }
}
