//! Saving and closing.

use super::*;

impl Editor {
    /// Writes the text back through `Device::write`, which refuses when the file changed on the
    /// device since it was opened (or saved), and backs up what it replaces.
    pub(super) fn save(&mut self, _: &Save, _: &mut Window, cx: &mut Context<Self>) {
        if self.saving {
            return;
        }
        if let Some(f) = &self.save_to {
            match f(&self.saved_text()) {
                Ok(()) => {
                    self.dirty = false;
                    self.note =
                        Some(("Kept in the book. Save the book to write it.".into(), false));
                    cx.emit(EditorEvent::Saved);
                }
                Err(e) => self.note = Some((e, true)),
            }
            cx.notify();
            return;
        }
        self.saving = true;
        self.note = Some(("Saving…".into(), false));
        cx.notify();
        let (dev, path, text, version) = (
            self.dev.clone(),
            self.path.clone(),
            self.saved_text(),
            self.version.clone(),
        );
        let edits = self.edits;
        cx.spawn(async move |this, cx| {
            let done = cx
                .background_executor()
                .spawn(async move { dev.write(&path, text.as_bytes(), Some(&version), false) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.saving = false;
                match done {
                    Ok(w) => {
                        this.version = w.version;
                        this.dirty = this.edits != edits;
                        this.note = Some((
                            match w.backup {
                                Some(_) => format!(
                                    "Saved. The old one is backed up on {}.",
                                    ferry_core::platform::COMPUTER
                                ),
                                None => "Saved.".into(),
                            },
                            false,
                        ));
                        cx.emit(EditorEvent::Saved);
                    }
                    Err(DevError::Conflict(m)) => {
                        this.note = Some((
                            format!("{m} Close it and open it again to see the change."),
                            true,
                        ))
                    }
                    Err(e) => this.note = Some((e.to_string(), true)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn close(&mut self, _: &Close, window: &mut Window, cx: &mut Context<Self>) {
        if self.find.is_some() {
            self.find = None;
            self.hits.clear();
            // A search going on is dropped.
            self.find_gen += 1;
            self.find_stale = false;
            self.searching = false;
            self.want_hit = None;
            self.focus(window);
            cx.notify();
            return;
        }
        self.leave(cx);
    }

    /// Back to the folder; with changes not saved, only when asked a second time.
    pub fn leave(&mut self, cx: &mut Context<Self>) {
        if self.dirty && !self.leaving {
            self.leaving = true;
            self.note = Some((
                "Not saved. Save, or close again to leave without saving.".into(),
                true,
            ));
            cx.notify();
            return;
        }
        cx.emit(EditorEvent::Closed);
    }
}
