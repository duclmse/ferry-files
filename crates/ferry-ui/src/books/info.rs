//! A book's info: title, authors and cover, read from the book and applied back to it.

use super::*;

/// Info draws the cover 180 px high at most: twice that on its longer side.
const INFO_COVER_PX: u32 = 360;

impl BookView {
    pub(super) fn open_meta(&mut self, cx: &mut Context<Self>) {
        let Some(book) = self.book.clone() else {
            return;
        };
        let m = match book.borrow().meta() {
            Ok(m) => m,
            Err(e) => {
                self.note = Some((format!("Couldn't read the book's info: {e}"), true));
                Default::default()
            }
        };
        let field = |text: &str, cx: &mut Context<Self>| {
            cx.new(|cx| TextField::new(text, text.len()..text.len(), cx))
        };
        self.meta = vec![
            ("Title *", field(&m.title, cx)),
            (
                "Authors (semicolon between)",
                field(&m.creators.join("; "), cx),
            ),
            ("Language * (such as en or vi)", field(&m.language, cx)),
            ("Publisher", field(&m.publisher, cx)),
            ("Date", field(&m.date, cx)),
            (
                "Identifier * (an ISBN, or urn:uuid:…)",
                field(&m.identifier, cx),
            ),
            (
                "Subjects (comma or semicolon between)",
                field(&m.subjects.join(", "), cx),
            ),
            ("Description", field(&m.description, cx)),
        ];
        self.read_cover(cx);
    }

    /// The cover picture and the counts, read from the book again. The picture is decoded and
    /// scaled down in the background; the one it replaces is freed.
    pub(super) fn read_cover(&mut self, cx: &mut Context<Self>) {
        let Some(book) = self.book.clone() else {
            return;
        };
        let b = book.borrow();
        self.has_cover = b.cover_named().is_some();
        let bytes = b.cover_path().and_then(|p| Some((b.file(&p)?.to_vec(), p)));
        self.stats = b.stats().ok();
        drop(b);
        self.cover_gen += 1;
        let cover_gen = self.cover_gen;
        let Some((bytes, path)) = bytes else {
            self.retired.extend(self.cover.take());
            return;
        };
        cx.spawn(async move |this, cx| {
            let pic = cx
                .background_executor()
                .spawn(async move { picture_of(&path, bytes, INFO_COVER_PX) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.cover_gen == cover_gen {
                    this.retired.extend(std::mem::replace(&mut this.cover, pic));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Replace cover…: an image picked on the computer becomes the cover.
    pub(super) fn pick_cover(&mut self, cx: &mut Context<Self>) {
        let picked = crate::browse::paths_of(
            cx,
            gpui::PathPromptOptions {
                files: true,
                directories: false,
                multiple: false,
                prompt: Some("Use as the cover".into()),
            },
            crate::browse::PICTURES,
        );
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
                    async move { read_cover_file(&file) }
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
                    Err(e) => Err(format!(
                        "Couldn't read {}: {e}",
                        ferry_core::platform::shown_native(&file)
                    )),
                };
                this.note = Some(match done {
                    Ok(()) => (
                        "Cover changed in the book. Save the book to write it.".into(),
                        false,
                    ),
                    Err(e) => (e, true),
                });
                this.read_cover(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Remove cover: the book has none any more, once it's saved.
    pub(super) fn remove_cover(&mut self, cx: &mut Context<Self>) {
        let Some(book) = self.book.clone() else {
            return;
        };
        let done = book.borrow_mut().remove_cover();
        self.note = Some(match done {
            Ok(None) => (
                "Cover removed from the book. Save the book to write it.".into(),
                false,
            ),
            Ok(Some(page)) => (
                format!(
                    "The book has no cover now, but {} still shows the picture, so it's kept in \
                     the book. Save the book to write it.",
                    ferry_core::device::basename(&page)
                ),
                false,
            ),
            Err(e) => (e.to_string(), true),
        });
        self.read_cover(cx);
        cx.notify();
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
        // An author's name may hold a comma ("Smith, Ann"), so authors are split at
        // semicolons; subjects at either.
        let list = |s: String, commas: bool| -> Vec<String> {
            s.split(|c| c == ';' || (commas && c == ','))
                .map(|x| x.trim().to_string())
                .filter(|x| !x.is_empty())
                .collect()
        };
        let m = Meta {
            title: get(0),
            creators: list(get(1), false),
            language: get(2),
            publisher: get(3),
            date: get(4),
            identifier: get(5),
            subjects: list(get(6), true),
            description: get(7),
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

/// The most of a cover picture that is read: a cover is a small picture, and it is held in
/// memory, decoded and stored in the book.
const COVER_MAX: u64 = 32 * 1024 * 1024;

/// A picked cover file's bytes; refuses one over `COVER_MAX` without reading it all.
fn read_cover_file(file: &std::path::Path) -> std::io::Result<Vec<u8>> {
    use std::io::Read;
    let f = std::fs::File::open(file)?;
    let mut data = Vec::new();
    f.take(COVER_MAX + 1).read_to_end(&mut data)?;
    if data.len() as u64 > COVER_MAX {
        return Err(std::io::Error::other(format!(
            "it is over {} MB, too big for a cover",
            COVER_MAX / 1024 / 1024
        )));
    }
    Ok(data)
}

#[cfg(test)]
mod cover_tests {
    use super::*;

    #[test]
    fn a_cover_over_the_cap_is_refused() {
        let dir = std::env::temp_dir().join(format!("ferry-cover-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let small = dir.join("a.png");
        std::fs::write(&small, b"abc").unwrap();
        assert_eq!(read_cover_file(&small).unwrap(), b"abc");
        let big = dir.join("b.png");
        let f = std::fs::File::create(&big).unwrap();
        f.set_len(COVER_MAX + 1).unwrap();
        let e = read_cover_file(&big).unwrap_err();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(e.to_string().contains("too big for a cover"));
    }
}
