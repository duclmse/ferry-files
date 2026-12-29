//! Saving a book: over itself (the old file is backed up) or as a copy.

use super::*;

impl BookView {
    /// Puts the chapter being edited into the book, saves the book, and closes it once saved.
    pub(super) fn save_and_close(&mut self, cx: &mut Context<Self>) {
        if !self.commit_chapter(cx) {
            // The chapter didn't go into the book (the note says why).
            self.leaving = false;
            cx.notify();
            return;
        }
        self.leaving = false;
        if self.book.as_ref().is_some_and(|b| b.borrow().dirty) {
            self.close_after_save = true;
            self.save(cx);
        } else {
            cx.emit(BookEvent::Close);
        }
    }

    /// Save a copy on the computer…: the book as it is now, edits and all, written where it's
    /// saved; the book itself isn't changed.
    pub(super) fn save_copy(&mut self, cx: &mut Context<Self>) {
        let Some(book) = self.book.clone() else {
            return;
        };
        if !self.commit_chapter(cx) {
            return;
        }
        let bytes = match book.borrow().to_bytes() {
            Ok(b) => b,
            Err(e) => {
                self.note = Some((e.to_string(), true));
                cx.notify();
                return;
            }
        };
        let home = dirs::download_dir()
            .or_else(dirs::home_dir)
            .unwrap_or_default();
        let to = crate::browse::new_path(cx, &home, Some(&self.name));
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(dest))) = to.await else {
                return;
            };
            let done = cx
                .background_executor()
                .spawn({
                    let dest = dest.clone();
                    async move { std::fs::write(&dest, bytes) }
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.note = Some(match done {
                    Ok(()) => (
                        format!(
                            "Copy saved to {}.",
                            ferry_core::platform::shown_native(&dest)
                        ),
                        false,
                    ),
                    Err(e) => (
                        format!(
                            "Couldn't write {}: {e}",
                            ferry_core::platform::shown_native(&dest)
                        ),
                        true,
                    ),
                });
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn save(&mut self, cx: &mut Context<Self>) {
        let Some(book) = self.book.clone() else {
            return;
        };
        if self.saving || !self.commit_chapter(cx) {
            return;
        }
        // Closed after only if the answer is yes.
        let (me, close) = (cx.entity().downgrade(), self.close_after_save);
        let places = [(self.dev.clone(), self.path.clone())];
        let go = move |cx: &mut gpui::App| {
            let _ = me.update(cx, |this, cx| {
                this.close_after_save = close;
                this.save(cx)
            });
        };
        if crate::ask::signed::first(&places, cx, go) {
            self.close_after_save = false;
            return;
        }
        let (bytes, version, rev) = {
            let b = book.borrow();
            (b.to_bytes(), b.version.clone(), b.rev)
        };
        let bytes = match bytes {
            Ok(b) => b,
            Err(e) => {
                self.note = Some((e.to_string(), true));
                cx.notify();
                return;
            }
        };
        self.saving = true;
        self.note = Some(("Saving…".into(), false));
        cx.notify();
        let (dev, path) = (self.dev.clone(), self.path.clone());
        cx.spawn(async move |this, cx| {
            let done = cx
                .background_executor()
                .spawn(async move { dev.write(&path, &bytes, Some(&version), false) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.saving = false;
                match done {
                    Ok(w) => {
                        if let Some(b) = &this.book {
                            let mut b = b.borrow_mut();
                            b.version = w.version;
                            // Edits made while saving stay unsaved.
                            b.dirty = b.rev != rev;
                        }
                        let changed = this.book.as_ref().is_some_and(|b| b.borrow().dirty);
                        this.note = Some((
                            if changed {
                                "Saved, but you changed the book while it saved. Save again.".into()
                            } else {
                                format!(
                                    "Saved. The old one is backed up on {}.",
                                    ferry_core::platform::COMPUTER
                                )
                            },
                            false,
                        ));
                        cx.emit(BookEvent::Saved);
                        if this.close_after_save && !changed {
                            cx.emit(BookEvent::Close);
                        }
                        this.close_after_save = false;
                    }
                    Err(e) => {
                        this.close_after_save = false;
                        this.note = Some((e.to_string(), true));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}
